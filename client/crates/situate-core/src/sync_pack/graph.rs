use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
    time::Instant,
};

use crate::{
    content::{sync_name_key, validate_sync_name},
    sync_git_snapshot::{WORKSPACE_DIRS, WORKSPACE_MESSAGE},
    sync_pack::{NETWORK_PREFLIGHT_CAPS, PackObjectKind as Kind, invalid_pack},
};

#[cfg(test)]
mod tests;

type Id = [u8; 20];
const MAX_ROOTS: usize = 10_000;
const MAX_EXPANDED_ENTRIES: usize = 100_000;
const MAX_COMMIT_BYTES: u64 = 128 * 1024;
const MAX_TREE_BYTES: u64 = 1024 * 1024;
// A single flat chat directory may span several metadata windows. Only
// ordinary, short, directory-only entries qualify for this layout.
const MAX_DIRECTORY_BYTES: u64 = (64 + 27) * MAX_EXPANDED_ENTRIES as u64;
const MAX_PATH_DEPTH: usize = 64;
const MAX_PATH_BYTES: usize = 4096;

struct Node {
    kind: Kind,
    edges: Box<[Edge]>,
    shape: Shape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Ordinary,
    FileMarker,
    WorkspaceMarker,
    WorkspaceCommit,
}

#[derive(Clone, Copy)]
struct Edge {
    id: Id,
    kind: Kind,
    name_bytes: u8,
    marker: bool,
}

#[derive(Clone, Copy, Default)]
struct TreeExtent {
    depth: usize,
    path_bytes: usize,
    entries: usize,
    marker: Option<Shape>,
}

#[derive(Clone, Copy)]
enum Visit {
    New,
    Descending,
    Finished(TreeExtent),
}

/// The same object-graph rules apply before encryption and after bounded decoding.
pub(super) struct Graph {
    ids: HashMap<Id, usize>,
    nodes: Vec<Node>,
    remaining_bytes: u64,
    last_tree: Option<(usize, Vec<u8>)>,
    deadline: Instant,
}

impl Graph {
    pub(super) fn new(count: usize, deadline: Instant) -> Self {
        Self {
            ids: HashMap::with_capacity(count),
            nodes: Vec::with_capacity(count),
            remaining_bytes: NETWORK_PREFLIGHT_CAPS.inflated_bytes,
            last_tree: None,
            deadline,
        }
    }

    pub(super) fn add<T: AsRef<[u8]>>(
        &mut self,
        id: Id,
        kind: Kind,
        bytes: u64,
        read: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<()> {
        check_deadline(self.deadline)?;
        if self.nodes.len() >= NETWORK_PREFLIGHT_CAPS.objects as usize
            || bytes > NETWORK_PREFLIGHT_CAPS.object_bytes
        {
            return Err(metadata_limit());
        }
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(bytes)
            .ok_or_else(metadata_limit)?;
        if id == [0; 20] || self.ids.insert(id, self.nodes.len()).is_some() {
            return Err(invalid_pack("Invalid or duplicate Git object ID"));
        }
        let node = if kind == Kind::Blob {
            Node {
                kind,
                edges: Box::default(),
                shape: Shape::Ordinary,
            }
        } else {
            let limit = if kind == Kind::Commit {
                MAX_COMMIT_BYTES
            } else {
                MAX_DIRECTORY_BYTES
            };
            if bytes > limit {
                return Err(metadata_limit());
            }
            let body = read()?;
            let body = body.as_ref();
            if body.len() as u64 != bytes {
                return Err(malformed());
            }
            if kind == Kind::Commit {
                commit(body)?
            } else if let Some(node) = self
                .last_tree
                .as_ref()
                .and_then(|(index, previous)| same_layout(&self.nodes[*index], previous, body))
            {
                node
            } else {
                let mut remaining = MAX_EXPANDED_ENTRIES;
                let parsed = tree(body, &mut remaining)?;
                self.last_tree = Some((self.nodes.len(), body.to_vec()));
                parsed
            }
        };
        if kind == Kind::Tree
            && bytes > MAX_TREE_BYTES
            && node
                .edges
                .iter()
                .any(|e| e.kind != Kind::Tree || e.name_bytes > 64 || e.marker)
        {
            return Err(metadata_limit());
        }
        self.nodes.push(node);
        Ok(())
    }

    pub(super) fn verify(&self, roots: &[Id], prefix: &VerifiedGraph) -> io::Result<()> {
        self.check(roots, prefix).map(drop)
    }

    fn check(&self, roots: &[Id], prefix: &VerifiedGraph) -> io::Result<Vec<Visit>> {
        if roots.is_empty() || roots.len() > MAX_ROOTS {
            return Err(invalid_pack("Invalid Git commit root count"));
        }
        if self.nodes.len() + prefix.objects.len() > NETWORK_PREFLIGHT_CAPS.objects as usize
            || self.remaining_bytes < prefix.inflated
        {
            return Err(metadata_limit());
        }
        if self.ids.keys().any(|id| prefix.objects.contains_key(id)) {
            return Err(invalid_pack("Duplicate Git object ID"));
        }
        closure(&self.nodes, &self.ids, roots, self.deadline, prefix)
    }
}

#[derive(Clone, Copy)]
struct VerifiedObject {
    kind: Kind,
    shape: Shape,
    extent: TreeExtent,
}

impl Node {
    fn verified(&self, extent: TreeExtent) -> VerifiedObject {
        VerifiedObject {
            kind: self.kind,
            shape: self.shape,
            extent,
        }
    }
}

#[derive(Default)]
pub(super) struct VerifiedGraph {
    objects: HashMap<Id, VerifiedObject>,
    directories: HashMap<Id, Box<[Id]>>,
    roots: BTreeSet<Id>,
    inflated: u64,
}

impl VerifiedGraph {
    // Inside a segmented transfer the frontier can include trees and blobs.
    // Nothing may be installed until the signed commit roots cover it exactly.
    pub(super) fn append_range(
        &mut self,
        graph: Graph,
        base: Option<&VerifiedGraph>,
    ) -> io::Result<()> {
        let known = |id: &Id| {
            self.objects
                .get(id)
                .or_else(|| base?.objects.get(id))
                .copied()
        };
        if graph.ids.keys().any(|id| known(id).is_some()) {
            return Err(invalid_pack("Duplicate Git object ID"));
        }
        let mut frontier = graph.ids.keys().copied().collect::<BTreeSet<_>>();
        let mut consumed = BTreeSet::new();
        for edge in graph.nodes.iter().flat_map(|node| node.edges.iter()) {
            if !frontier.remove(&edge.id) && self.roots.contains(&edge.id) {
                consumed.insert(edge.id);
            }
        }
        let state = walk(
            &graph.nodes,
            &graph.ids,
            frontier
                .iter()
                .map(|id| (*id, graph.nodes[graph.ids[id]].kind)),
            graph.deadline,
            known,
            super::MAX_PACK_OBJECTS,
        )?;
        let directories = graph
            .ids
            .iter()
            .filter_map(|(id, &index)| {
                let node = &graph.nodes[index];
                if node.kind != Kind::Tree || !node.edges.iter().any(|e| e.kind == Kind::Tree) {
                    return None;
                }
                let children = node
                    .edges
                    .iter()
                    .filter(|e| e.kind == Kind::Tree)
                    .map(|e| e.id)
                    .collect::<Box<[_]>>();
                Some((*id, children))
            })
            .collect::<HashMap<_, _>>();
        // A wide, genuinely populated workspace may exceed one traversal
        // window. Still charge every path through a shared subtree, even
        // when its children were authenticated in a different pack.
        for (root, &index) in &graph.ids {
            if let Visit::Finished(extent) = state[index]
                && extent.entries > MAX_EXPANDED_ENTRIES
            {
                check_expansion(*root, graph.deadline, |id| {
                    let children = directories
                        .get(id)
                        .or_else(|| self.directories.get(id))
                        .or_else(|| base?.directories.get(id));
                    let extent = if let Some(&n) = graph.ids.get(id) {
                        let Visit::Finished(extent) = state[n] else {
                            return None;
                        };
                        extent
                    } else {
                        known(id)?.extent
                    };
                    Some((extent.entries, children.map_or(&[][..], AsRef::as_ref)))
                })?;
            }
        }
        self.directories.extend(directories);
        for id in consumed {
            self.roots.remove(&id);
        }
        self.roots.extend(frontier);
        self.remember(graph, &state);
        Ok(())
    }

    pub(super) fn from_base(base: Option<&Self>) -> Self {
        Self {
            roots: base.map(|prior| prior.roots.clone()).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(super) fn finish_ranges(&self, roots: &[Id], base: Option<&Self>) -> io::Result<()> {
        if roots.is_empty() || roots.len() > MAX_ROOTS {
            return Err(invalid_pack("Invalid Git commit root count"));
        }
        let selected = roots.iter().copied().collect::<BTreeSet<_>>();
        if !self.roots.is_subset(&selected)
            || roots.iter().any(|id| {
                self.objects
                    .get(id)
                    .or_else(|| base?.objects.get(id))
                    .is_none_or(|o| o.kind != Kind::Commit)
            })
        {
            return Err(invalid_pack("Git ranges do not match the selected history"));
        }
        Ok(())
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(super) fn extend(&mut self, graph: Graph, roots: &[Id]) -> io::Result<()> {
        let state = graph.check(roots, self)?;
        self.remember(graph, &state);
        self.roots = roots.iter().copied().collect();
        Ok(())
    }

    fn remember(&mut self, graph: Graph, state: &[Visit]) {
        self.objects.reserve(graph.ids.len());
        for (id, index) in graph.ids {
            let Visit::Finished(extent) = state[index] else {
                unreachable!("exact closure visited every new object");
            };
            self.objects.insert(id, graph.nodes[index].verified(extent));
        }
        self.inflated += NETWORK_PREFLIGHT_CAPS.inflated_bytes - graph.remaining_bytes;
    }
}

pub(super) fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Git object graph validation timed out",
        ));
    }
    Ok(())
}

enum Dependency {
    New(usize),
    Prior(VerifiedObject),
}

fn closure(
    nodes: &[Node],
    ids: &HashMap<Id, usize>,
    roots: &[Id],
    deadline: Instant,
    prefix: &VerifiedGraph,
) -> io::Result<Vec<Visit>> {
    // All old objects remain reachable if the new closure reaches each old
    // root. An immutable old object cannot point into the new range.
    let mut missing = prefix.roots.clone();
    walk(
        nodes,
        ids,
        roots.iter().map(|id| (*id, Kind::Commit)),
        deadline,
        |id| {
            missing.remove(id);
            prefix.objects.get(id).copied()
        },
        MAX_EXPANDED_ENTRIES,
    )
    .and_then(|state| {
        if missing.is_empty() {
            Ok(state)
        } else {
            Err(invalid_pack("Git pack drops a previous root"))
        }
    })
}

fn check_expansion<'a>(
    root: Id,
    deadline: Instant,
    mut directory: impl FnMut(&Id) -> Option<(usize, &'a [Id])>,
) -> io::Result<()> {
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    let mut shared = HashSet::new();
    let mut remaining = MAX_EXPANDED_ENTRIES;
    while let Some(id) = pending.pop() {
        check_deadline(deadline)?;
        let (entries, children) = directory(&id).ok_or_else(malformed)?;
        if visited.insert(id) {
            pending.extend_from_slice(children);
        } else {
            // The first reuse makes both paths shared. A later one adds just
            // that path. Do not expand an already counted dependency again.
            let paths = if shared.insert(id) { 2 } else { 1 };
            remaining = remaining
                .checked_sub((entries + 1) * paths)
                .ok_or_else(metadata_limit)?;
        }
    }
    Ok(())
}

fn walk(
    nodes: &[Node],
    ids: &HashMap<Id, usize>,
    roots: impl Iterator<Item = (Id, Kind)>,
    deadline: Instant,
    mut prior: impl FnMut(&Id) -> Option<VerifiedObject>,
    entry_limit: usize,
) -> io::Result<Vec<Visit>> {
    let mut required = |id: &Id, kind| {
        if let Some(&index) = ids.get(id).filter(|&&index| nodes[index].kind == kind) {
            return Ok(Dependency::New(index));
        }
        if let Some(object) = prior(id).filter(|o| o.kind == kind) {
            return Ok(Dependency::Prior(object));
        }
        Err(invalid_pack("Missing or incorrectly typed Git dependency"))
    };
    let mut state = vec![Visit::New; nodes.len()];
    let mut work = Vec::new();
    let mut reached = 0;
    for (root, kind) in roots {
        let Dependency::New(root) = required(&root, kind)? else {
            continue;
        };
        if matches!(state[root], Visit::Finished(_)) {
            continue;
        }
        state[root] = Visit::Descending;
        work.push((root, 0, TreeExtent::default()));
        while let Some((index, next, extent)) = work.last_mut() {
            check_deadline(deadline)?;
            let node = &nodes[*index];
            let Some(edge) = node.edges.get(*next) else {
                state[*index] = Visit::Finished(*extent);
                reached += 1;
                work.pop();
                continue;
            };
            let child = match required(&edge.id, edge.kind)? {
                Dependency::Prior(child) => child,
                Dependency::New(child) => match state[child] {
                    Visit::Descending => {
                        return Err(invalid_pack("Cyclic Git object dependencies"));
                    }
                    Visit::New => {
                        state[child] = Visit::Descending;
                        work.push((child, 0, TreeExtent::default()));
                        continue;
                    }
                    Visit::Finished(extent) => nodes[child].verified(extent),
                },
            };
            if edge.kind == Kind::Commit {
                // The final workspace parent and both sides of a file merge
                // must be file commits, never another workspace.
                let extra = node.shape == Shape::WorkspaceCommit && *next + 1 < node.edges.len();
                if !extra && child.shape != Shape::Ordinary {
                    return Err(invalid_pack("Invalid Git parent"));
                }
            }
            let child_extent = child.extent;
            if node.kind == Kind::Commit
                && edge.kind == Kind::Tree
                && (node.shape == Shape::WorkspaceCommit)
                    != (child_extent.marker == Some(Shape::WorkspaceMarker))
            {
                return Err(invalid_pack("Git commit and workspace tree disagree"));
            }
            if node.kind == Kind::Tree {
                if child_extent.marker.is_some() {
                    return Err(invalid_pack("Nested Git workspace marker"));
                }
                if edge.marker {
                    let shape = child.shape;
                    if !matches!(shape, Shape::FileMarker | Shape::WorkspaceMarker) {
                        return Err(invalid_pack("Invalid Git workspace marker tree"));
                    }
                    extent.marker = Some(shape);
                }
                // A shared subtree expands once per directory entry, not once per commit.
                extent.entries = extent
                    .entries
                    .checked_add(1 + child_extent.entries)
                    .filter(|&count| count <= entry_limit)
                    .ok_or_else(metadata_limit)?;
                extent.depth = extent.depth.max(1 + child_extent.depth);
                extent.path_bytes = extent.path_bytes.max(
                    usize::from(edge.name_bytes)
                        + child_extent.path_bytes
                        + usize::from(child_extent.path_bytes != 0),
                );
                if extent.depth > MAX_PATH_DEPTH || extent.path_bytes > MAX_PATH_BYTES {
                    return Err(metadata_limit());
                }
            }
            *next += 1;
        }
    }
    if reached != nodes.len() {
        return Err(invalid_pack(
            "Git pack contains objects outside the selected history",
        ));
    }
    Ok(state)
}

fn commit(body: &[u8]) -> io::Result<Node> {
    let body = std::str::from_utf8(body).map_err(invalid_pack)?;
    let (header, message) = body.split_once("\n\n").ok_or_else(malformed)?;
    if message.contains('\0') {
        return Err(malformed());
    }
    let mut lines = header.split('\n');
    let tree = lines
        .next()
        .and_then(|line| line.strip_prefix("tree "))
        .ok_or_else(malformed)?;
    let mut edges = vec![Edge {
        id: parse_hex(tree)?,
        kind: Kind::Tree,
        name_bytes: 0,
        marker: false,
    }];
    let workspace = message == WORKSPACE_MESSAGE;
    let mut author = lines.next().ok_or_else(malformed)?;
    while let Some(parent) = author.strip_prefix("parent ") {
        if !workspace
            && (edges.len() >= 3
                || (edges.len() == 2
                    && !message.starts_with("native.history.externalChanges\n\nSituate-History: ")))
        {
            return Err(malformed());
        }
        edges.push(Edge {
            id: parse_hex(parent)?,
            kind: Kind::Commit,
            name_bytes: 0,
            marker: false,
        });
        author = lines.next().ok_or_else(malformed)?;
    }
    signature(author.strip_prefix("author ").ok_or_else(malformed)?)?;
    signature(
        lines
            .next()
            .and_then(|line| line.strip_prefix("committer "))
            .ok_or_else(malformed)?,
    )?;
    if let Some(header) = lines.next() {
        let path = header
            .strip_prefix("situate-write ")
            .ok_or_else(malformed)?;
        let decoded: String = serde_json::from_str(path).map_err(invalid_pack)?;
        if workspace
            || edges.len() != 2
            || lines.next().is_some()
            || decoded.is_empty()
            || decoded.len() > MAX_PATH_BYTES
            || decoded.split('/').count() > MAX_PATH_DEPTH
            || serde_json::to_string(&decoded).map_err(invalid_pack)? != path
        {
            return Err(malformed());
        }
    }
    if workspace && edges.len() == 1 {
        return Err(malformed());
    }
    Ok(Node {
        kind: Kind::Commit,
        edges: edges.into_boxed_slice(),
        shape: if workspace {
            Shape::WorkspaceCommit
        } else {
            Shape::Ordinary
        },
    })
}

fn signature(text: &str) -> io::Result<()> {
    let (name, rest) = text.split_once(" <").ok_or_else(malformed)?;
    let (email, date) = rest.split_once("> ").ok_or_else(malformed)?;
    let (seconds, offset) = date.split_once(' ').ok_or_else(malformed)?;
    let timestamp = seconds.strip_prefix('-').unwrap_or(seconds);
    let zone = offset.as_bytes();
    if name.is_empty()
        || name.trim() != name
        || email.is_empty()
        || email.chars().any(char::is_whitespace)
        || name
            .chars()
            .chain(email.chars())
            .any(|c| c.is_control() || matches!(c, '<' | '>'))
        || timestamp.is_empty()
        || !timestamp.bytes().all(|c| c.is_ascii_digit())
        || seconds.parse::<i64>().is_err()
        || zone.len() != 5
        || !matches!(zone[0], b'+' | b'-')
        || !zone[1..].iter().all(u8::is_ascii_digit)
        || &zone[1..3] > b"23".as_slice()
        || &zone[3..5] > b"59".as_slice()
    {
        return Err(malformed());
    }
    Ok(())
}

// Reuse name, mode and ordering checks only when every byte outside the object
// IDs matches an already parsed tree. Closure validation still follows every ID.
fn same_layout(template: &Node, previous: &[u8], body: &[u8]) -> Option<Node> {
    if previous.len() != body.len() {
        return None;
    }
    let mut offset = 0;
    let mut edges = Vec::with_capacity(template.edges.len());
    for edge in &template.edges {
        let header = previous.get(offset..)?.iter().position(|&b| b == 0)? + 1;
        let end = offset + header;
        if previous.get(offset..end)? != body.get(offset..end)? {
            return None;
        }
        let id = body.get(end..)?.first_chunk::<20>()?;
        edges.push(Edge { id: *id, ..*edge });
        offset = end + id.len();
    }
    (offset == body.len()).then(|| Node {
        kind: Kind::Tree,
        edges: edges.into_boxed_slice(),
        shape: template.shape,
    })
}

fn tree(mut body: &[u8], budget: &mut usize) -> io::Result<Node> {
    let mut edges = Vec::new();
    let mut names = BTreeSet::new();
    let mut previous = None;
    // The content writer can retain an empty marker tree before the first working method.
    let mut file_marker = body.is_empty();
    let mut workspace_marker = true;
    while !body.is_empty() {
        let (mode, rest) = split_field(body, b' ')?;
        let (name, rest) = split_field(rest, 0)?;
        let (id, rest) = rest.split_first_chunk::<20>().ok_or_else(malformed)?;
        body = rest;
        let kind = match mode {
            b"40000" => Kind::Tree,
            b"100644" | b"100755" => Kind::Blob,
            _ => return Err(invalid_pack("Unsupported Git tree entry mode")),
        };
        let marker = name == b".situate" && kind == Kind::Tree;
        let text = std::str::from_utf8(name).map_err(invalid_pack)?;
        if !marker {
            validate_sync_name(text).map_err(|_| invalid_pack("Invalid Git tree entry name"))?;
        }
        if !names.insert(sync_name_key(text)) {
            return Err(invalid_pack("Duplicate portable Git tree name"));
        }
        if let Some((prior, prior_dir)) = previous
            && !git_key(prior, prior_dir).lt(git_key(name, kind == Kind::Tree))
        {
            return Err(invalid_pack("Git tree entries are out of order"));
        }
        previous = Some((name, kind == Kind::Tree));
        let method = name == b"working-method.md" && mode == b"100644";
        file_marker = edges.is_empty() && method;
        workspace_marker &= if let Some(expected) = WORKSPACE_DIRS.get(edges.len()) {
            text == *expected && kind == Kind::Tree
        } else {
            edges.len() == WORKSPACE_DIRS.len() && method
        };
        add_edge(
            &mut edges,
            budget,
            Edge {
                id: *id,
                kind,
                name_bytes: u8::try_from(name.len()).map_err(invalid_pack)?,
                marker,
            },
        )?;
    }
    Ok(Node {
        kind: Kind::Tree,
        shape: if file_marker {
            Shape::FileMarker
        } else if workspace_marker && edges.len() >= WORKSPACE_DIRS.len() {
            Shape::WorkspaceMarker
        } else {
            Shape::Ordinary
        },
        edges: edges.into_boxed_slice(),
    })
}

fn git_key(name: &[u8], directory: bool) -> impl Iterator<Item = u8> + '_ {
    name.iter()
        .copied()
        .chain(std::iter::once(if directory { b'/' } else { 0 }))
}

fn split_field(input: &[u8], delimiter: u8) -> io::Result<(&[u8], &[u8])> {
    let index = input
        .iter()
        .position(|&b| b == delimiter)
        .ok_or_else(malformed)?;
    Ok((&input[..index], &input[index + 1..]))
}

fn parse_hex(text: &str) -> io::Result<Id> {
    if text.len() != 40 {
        return Err(malformed());
    }
    let mut id = [0; 20];
    let nibble = |b| match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(malformed()),
    };
    for (out, &[high, low]) in id.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *out = nibble(high)? << 4 | nibble(low)?;
    }
    Ok(id)
}

fn add_edge(edges: &mut Vec<Edge>, budget: &mut usize, edge: Edge) -> io::Result<()> {
    *budget = budget.checked_sub(1).ok_or_else(metadata_limit)?;
    edges.push(edge);
    Ok(())
}

fn metadata_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "Git pack metadata exceeds its budget",
    )
}

fn malformed() -> io::Error {
    invalid_pack("Invalid ordinary Git commit or tree")
}
