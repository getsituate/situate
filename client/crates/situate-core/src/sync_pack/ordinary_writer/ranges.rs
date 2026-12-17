use super::*;
use std::collections::HashSet;

// Keep routine ranges below the decoder's hard ceiling so slow devices
// have room for hashing and durable writes within the import deadline.
pub(super) const RANGE_OBJECTS: usize = 32_768;

// A pack may depend on earlier packs, never on a later one. Only the order
// between ranges matters: IDs within one ordinary pack remain sorted.
pub(crate) fn export_workspace_ranges(
    source: &Repository,
    objects: &[Oid],
    roots: &[[u8; 20]],
    staging: &Path,
    available: u64,
    prefix: Option<&MaterializedPack>,
) -> io::Result<Vec<LocalPack>> {
    if source.is_shallow() || source.object_format() != ObjectFormat::Sha1 || objects.is_empty() {
        return Err(invalid_pack("Expected a complete SHA-1 history"));
    }
    let base = prefix.map(MaterializedPack::verified_graph).transpose()?;
    let database = source.odb().map_err(io::Error::other)?;
    let mut writer = Writer {
        database: &database,
        staging,
        base,
        checked: VerifiedGraph::from_base(base),
        remaining: available,
        packs: Vec::new(),
        ids: Vec::new(),
        inflated: 0,
    };
    let mut pending = objects.iter().copied().collect::<HashSet<_>>();
    let mut stack = Vec::new();
    for &root in objects {
        stack.push((root, None));
        while let Some((id, expanded)) = stack.pop() {
            if let Some(size) = expanded {
                writer.push(id, size)?;
                continue;
            }
            if !pending.remove(&id) {
                continue;
            }
            let (size, kind) = database.read_header(id).map_err(io::Error::other)?;
            if size as u64 > NETWORK_PREFLIGHT_CAPS.object_bytes {
                return Err(pack_size_limit());
            }
            stack.push((id, Some(size as u64)));
            let mut visit = |child| {
                if pending.contains(&child) {
                    stack.push((child, None));
                }
            };
            match kind {
                ObjectType::Commit => {
                    let commit = source.find_commit(id).map_err(io::Error::other)?;
                    visit(commit.tree_id());
                    for parent in commit.parent_ids() {
                        visit(parent);
                    }
                }
                ObjectType::Tree => {
                    let tree = source.find_tree(id).map_err(io::Error::other)?;
                    for entry in &tree {
                        visit(entry.id());
                    }
                }
                ObjectType::Blob => (),
                _ => return Err(invalid_pack("Unsupported workspace object")),
            }
        }
    }
    writer.flush()?;
    writer.checked.finish_ranges(roots, base)?;
    Ok(writer.packs)
}

struct Writer<'a> {
    database: &'a Odb<'a>,
    staging: &'a Path,
    base: Option<&'a VerifiedGraph>,
    checked: VerifiedGraph,
    remaining: u64,
    packs: Vec<LocalPack>,
    ids: Vec<Oid>,
    inflated: u64,
}

impl Writer<'_> {
    fn push(&mut self, id: Oid, size: u64) -> io::Result<()> {
        let limits = NETWORK_PREFLIGHT_CAPS;
        if !self.ids.is_empty()
            && (self.ids.len() == RANGE_OBJECTS.min(limits.objects as usize)
                || self.inflated + size > limits.inflated_bytes)
        {
            self.flush()?;
        }
        self.ids.push(id);
        self.inflated += size;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut pending = vec![self.ids.as_slice()];
        while let Some(range) = pending.pop() {
            let mut sorted = range.to_vec();
            sorted.sort_unstable();
            let limits = PackPreflightLimits {
                pack_bytes: self.remaining.min(NETWORK_PREFLIGHT_CAPS.pack_bytes),
                ..NETWORK_PREFLIGHT_CAPS
            };
            let pack = match write_pack(self.database, &sorted, self.staging, limits) {
                Err(error) if error.kind() == io::ErrorKind::FileTooLarge && range.len() > 1 => {
                    let (left, right) = range.split_at(range.len() / 2);
                    pending.extend([right, left]);
                    continue;
                }
                result => result?,
            };
            let graph = read_graph(self.database, &sorted)?;
            self.checked.append_range(graph, self.base)?;
            self.remaining -= pack.0.metadata()?.len();
            self.packs.push(pack);
        }
        self.ids.clear();
        self.inflated = 0;
        Ok(())
    }
}
