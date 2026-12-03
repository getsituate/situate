use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::Instant,
};

use crate::{
    content::validate_portable_path,
    ignored_files::is_ignored,
    sync_git_snapshot::ADDITION_MESSAGE,
    sync_pack::{PackObjectKind as Kind, invalid_pack},
};

#[cfg(test)]
mod tests;

type Id = [u8; 20];
const MAX_COMMITS: usize = 10_000;
const MAX_EDGES: usize = 100_000;
const MAX_EXPANDED_ENTRIES: usize = 100_000;
const MAX_METADATA: u64 = 16 * 1024 * 1024;
const MAX_COMMIT_BYTES: u64 = 128 * 1024;
const MAX_TREE_BYTES: u64 = 1024 * 1024;
const MAX_PATH_DEPTH: usize = 64;
const MAX_PATH_BYTES: usize = 4096;

struct Node {
    kind: Kind,
    edges: Vec<Edge>,
    marker_shape: bool,
}

struct Edge {
    id: Id,
    kind: Kind,
    name_bytes: usize,
    marker: bool,
}

#[derive(Clone, Copy, Default)]
struct TreeExtent {
    depth: usize,
    path_bytes: usize,
    entries: usize,
    has_marker: bool,
}

#[derive(Clone, Copy)]
enum Visit {
    New,
    Descending,
    Finished(TreeExtent),
}

/// The same object-graph rules apply before encryption and after bounded decoding.
pub(super) struct Graph {
    ids: BTreeMap<Id, usize>,
    nodes: Vec<Node>,
    remaining_metadata: u64,
    remaining_edges: usize,
    remaining_commits: usize,
    deadline: Instant,
}

impl Graph {
    pub(super) fn new(count: usize, deadline: Instant) -> Self {
        Self {
            ids: BTreeMap::new(),
            nodes: Vec::with_capacity(count),
            remaining_metadata: MAX_METADATA,
            remaining_edges: MAX_EDGES,
            remaining_commits: MAX_COMMITS,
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
        if id == [0; 20] || self.ids.insert(id, self.nodes.len()).is_some() {
            return Err(invalid_pack("Invalid or duplicate Git object ID"));
        }
        let node = if kind == Kind::Blob {
            Node {
                kind,
                edges: Vec::new(),
                marker_shape: false,
            }
        } else {
            let limit = if kind == Kind::Commit {
                MAX_COMMIT_BYTES
            } else {
                MAX_TREE_BYTES
            };
            if bytes > limit || bytes > self.remaining_metadata {
                return Err(metadata_limit());
            }
            self.remaining_metadata -= bytes;
            let body = read()?;
            let body = body.as_ref();
            if body.len() as u64 != bytes {
                return Err(malformed());
            }
            if kind == Kind::Commit {
                self.remaining_commits = self
                    .remaining_commits
                    .checked_sub(1)
                    .ok_or_else(metadata_limit)?;
                commit(body, &mut self.remaining_edges)?
            } else {
                tree(body, &mut self.remaining_edges)?
            }
        };
        self.nodes.push(node);
        Ok(())
    }

    pub(super) fn verify(self, roots: &[Id]) -> io::Result<()> {
        if roots.is_empty() || roots.len() > MAX_COMMITS {
            return Err(invalid_pack("Invalid Git commit root count"));
        }
        closure(&self.nodes, &self.ids, roots, self.deadline)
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

fn closure(
    nodes: &[Node],
    ids: &BTreeMap<Id, usize>,
    roots: &[Id],
    deadline: Instant,
) -> io::Result<()> {
    let required = |id: &Id, kind| {
        ids.get(id)
            .copied()
            .filter(|&index| nodes[index].kind == kind)
            .ok_or_else(|| invalid_pack("Missing or incorrectly typed Git dependency"))
    };
    let mut state = vec![Visit::New; nodes.len()];
    let mut work = Vec::new();
    let mut reached = 0;
    let mut commit_trees = BTreeSet::new();
    let mut remaining_entries = MAX_EXPANDED_ENTRIES;
    for root in roots {
        work.push((required(root, Kind::Commit)?, false));
        while let Some((index, leaving)) = work.pop() {
            check_deadline(deadline)?;
            let node = &nodes[index];
            if leaving {
                let mut extent = TreeExtent::default();
                if node.kind == Kind::Tree {
                    for entry in &node.edges {
                        let child = required(&entry.id, entry.kind)?;
                        let Visit::Finished(child_extent) = state[child] else {
                            return Err(malformed());
                        };
                        if child_extent.has_marker || (entry.marker && !nodes[child].marker_shape) {
                            return Err(invalid_pack("Invalid Git workspace marker tree"));
                        }
                        extent.entries += 1 + child_extent.entries;
                        if extent.entries > MAX_EXPANDED_ENTRIES {
                            return Err(metadata_limit());
                        }
                        extent.has_marker |= entry.marker;
                        extent.depth = extent.depth.max(1 + child_extent.depth);
                        extent.path_bytes = extent.path_bytes.max(
                            entry.name_bytes
                                + child_extent.path_bytes
                                + usize::from(child_extent.path_bytes != 0),
                        );
                    }
                    if extent.depth > MAX_PATH_DEPTH || extent.path_bytes > MAX_PATH_BYTES {
                        return Err(metadata_limit());
                    }
                } else if node.kind == Kind::Commit {
                    let root_tree = node.edges.first().ok_or_else(malformed)?;
                    let tree = required(&root_tree.id, Kind::Tree)?;
                    if commit_trees.insert(tree) {
                        let Visit::Finished(tree) = state[tree] else {
                            return Err(malformed());
                        };
                        remaining_entries = remaining_entries
                            .checked_sub(tree.entries)
                            .ok_or_else(metadata_limit)?;
                    }
                }
                state[index] = Visit::Finished(extent);
                reached += 1;
                continue;
            }
            match state[index] {
                Visit::Finished(_) => (),
                Visit::Descending => return Err(invalid_pack("Cyclic Git object dependencies")),
                Visit::New => {
                    state[index] = Visit::Descending;
                    work.push((index, true));
                    for edge in &node.edges {
                        let child = required(&edge.id, edge.kind)?;
                        if edge.kind == Kind::Commit && nodes[child].edges.len() == 3 {
                            return Err(invalid_pack("Resolution witness used as a Git parent"));
                        }
                        work.push((child, false));
                    }
                }
            }
        }
    }
    if reached != nodes.len() {
        return Err(invalid_pack(
            "Git pack contains objects outside the selected history",
        ));
    }
    Ok(())
}

fn commit(body: &[u8], budget: &mut usize) -> io::Result<Node> {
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
    let mut edges = Vec::new();
    add_edge(
        &mut edges,
        budget,
        Edge {
            id: parse_hex(tree)?,
            kind: Kind::Tree,
            name_bytes: 0,
            marker: false,
        },
    )?;
    let mut author = lines.next().ok_or_else(malformed)?;
    while let Some(parent) = author.strip_prefix("parent ") {
        if edges.len() == 3 || (edges.len() == 2 && !message.starts_with(ADDITION_MESSAGE)) {
            return Err(malformed());
        }
        add_edge(
            &mut edges,
            budget,
            Edge {
                id: parse_hex(parent)?,
                kind: Kind::Commit,
                name_bytes: 0,
                marker: false,
            },
        )?;
        author = lines.next().ok_or_else(malformed)?;
    }
    signature(author.strip_prefix("author ").ok_or_else(malformed)?)?;
    signature(
        lines
            .next()
            .and_then(|line| line.strip_prefix("committer "))
            .ok_or_else(malformed)?,
    )?;
    if lines.next().is_some() {
        return Err(malformed());
    }
    Ok(Node {
        kind: Kind::Commit,
        edges,
        marker_shape: false,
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

fn tree(mut body: &[u8], budget: &mut usize) -> io::Result<Node> {
    let mut edges = Vec::new();
    let mut names = BTreeSet::new();
    let mut previous = None;
    // The content writer can retain an empty marker tree before the first working method.
    let mut marker_shape = body.is_empty();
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
        if !marker {
            portable_name(name)?;
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(invalid_pack("Duplicate portable Git tree name"));
        }
        if let Some((prior, prior_dir)) = previous
            && !git_key(prior, prior_dir).lt(git_key(name, kind == Kind::Tree))
        {
            return Err(invalid_pack("Git tree entries are out of order"));
        }
        previous = Some((name, kind == Kind::Tree));
        marker_shape = edges.is_empty() && name == b"working-method.md" && mode == b"100644";
        add_edge(
            &mut edges,
            budget,
            Edge {
                id: *id,
                kind,
                name_bytes: name.len(),
                marker,
            },
        )?;
    }
    Ok(Node {
        kind: Kind::Tree,
        edges,
        marker_shape,
    })
}

fn portable_name(name: &[u8]) -> io::Result<()> {
    if !name.is_ascii() || name.len() > 255 {
        return Err(malformed());
    }
    let name = std::str::from_utf8(name).map_err(invalid_pack)?;
    if name.contains(['<', '>', '"', '|', '?', '*', '~', '/'])
        || is_ignored(name)
        || validate_portable_path(name).is_err()
    {
        return Err(malformed());
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    if matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|tail| tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
        })
    {
        return Err(malformed());
    }
    Ok(())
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
