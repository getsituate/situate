use std::collections::{BTreeMap, BTreeSet};

use cap_fs_ext::DirExt;
use serde_json::value::RawValue;

use super::*;

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn has_aliases(root: &Dir) -> io::Result<bool> {
    match root.symlink_metadata(ALIASES) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn for_directory(root: &Dir) -> io::Result<Identities> {
    if !has_aliases(root)? {
        return Ok(Identities::default());
    }
    Identities::read(root, &stream::view_ids(Some(root))?.ok_or_else(invalid)?)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn localize(chat: &Dir, identities: &Identities) -> io::Result<()> {
    if !identities.is_mapped() {
        return Ok(());
    }
    let mut budget = MAX_METADATA;
    let mut metadata = text(super::read(
        chat,
        "metadata.json",
        MAX_METADATA,
        &mut budget,
    )?)?;
    let portable = metadata.clone();
    reidentify(&mut metadata, |id| identities.physical(id).to_owned())?;
    if metadata.len() > MAX_LOCAL_METADATA {
        return Err(invalid());
    }
    let mut exported = metadata.clone();
    reidentify(&mut exported, |id| identities.wire(id).to_owned())?;
    if exported != portable {
        return Err(invalid());
    }
    replace_metadata_bytes(chat, metadata.as_bytes()).map_err(io::Error::other)
}

pub(crate) const ALIASES: &str = ".sync-branches-v1";
pub(crate) const ALIAS: &str = "identity.json";
pub(crate) const PENDING: &str = "pending";

/// Moving `pending` into the conversation store activates the mapping. The
/// record remains even if either conversation is later deleted.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BranchAlias {
    pub(crate) previous: String,
    pub(crate) wire: String,
}

const MAX_ALIASES: usize = 16_384;

#[derive(Default)]
pub(crate) struct Identities {
    mapping: BTreeMap<String, String>,
    #[cfg(any(target_vendor = "apple", windows))]
    predecessors: BTreeMap<String, String>,
    count: usize,
}

#[cfg(any(target_vendor = "apple", windows))]
#[test]
fn alias_capacity_counts_retained_records_not_live_chats() {
    let mut identities = Identities {
        count: MAX_ALIASES - 1,
        ..Default::default()
    };
    identities.check_capacity().unwrap();
    identities.count += 1;
    assert!(identities.check_capacity().is_err());
}

impl Identities {
    pub(crate) fn read(root: &Dir, ids: &[String]) -> io::Result<Self> {
        let records = match root.open_dir_nofollow(ALIASES) {
            Ok(records) => records,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut aliases = BTreeMap::<String, BranchAlias>::new();
        let mut known = ids.iter().cloned().collect::<BTreeSet<_>>();
        for entry in records.entries()? {
            let entry = entry?;
            if crate::ignored_files::local_artifact(&entry)? {
                continue;
            }
            let name = entry.file_name();
            let id = name.to_str().ok_or_else(invalid)?;
            validate_portable_id(id)?;
            let record = records.open_dir_nofollow(id)?;
            match record.symlink_metadata(PENDING) {
                Ok(info) if info.is_dir() => {
                    if ids.binary_search_by(|name| name.as_str().cmp(id)).is_ok() {
                        return Err(invalid());
                    }
                    continue;
                }
                Ok(_) => return Err(invalid()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            let alias: BranchAlias =
                serde_json::from_slice(&super::read(&record, ALIAS, 512, &mut 512)?)
                    .map_err(|_| invalid())?;
            validate_portable_id(&alias.previous)?;
            validate_portable_id(&alias.wire)?;
            if alias.previous == id || alias.wire == id || aliases.len() >= MAX_ALIASES {
                return Err(invalid());
            }
            known.extend([id.to_owned(), alias.previous.clone()]);
            aliases.insert(id.to_owned(), alias);
        }
        if aliases.is_empty() {
            return Ok(Self::default());
        }
        let mut transfers = BTreeMap::new();
        for (id, alias) in &aliases {
            if !known.contains(&alias.wire)
                || transfers
                    .insert((alias.previous.as_str(), alias.wire.as_str()), id.as_str())
                    .is_some()
            {
                return Err(invalid());
            }
        }
        let mut placed = BTreeSet::new();
        let mut wires = BTreeSet::new();
        let mut current = BTreeMap::new();
        let mut unvisited = known
            .iter()
            .map(String::as_str)
            .filter(|id| !aliases.contains_key(*id))
            .collect::<Vec<_>>();
        while let Some(physical) = unvisited.pop() {
            if !placed.insert(physical) {
                return Err(invalid());
            }
            let mut wire = aliases
                .get(physical)
                .map_or(physical, |alias| alias.wire.as_str());
            while let Some(next) = transfers.remove(&(physical, wire)) {
                unvisited.push(next);
                wire = next;
            }
            if !wires.insert(wire) {
                return Err(invalid());
            }
            if wire != physical {
                current.insert(physical.to_owned(), wire.to_owned());
            }
        }
        if placed.len() != known.len() || !transfers.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            mapping: current,
            count: aliases.len(),
            #[cfg(any(target_vendor = "apple", windows))]
            predecessors: aliases
                .into_iter()
                .map(|(id, alias)| (id, alias.wire))
                .collect(),
        })
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn check_capacity(&self) -> io::Result<()> {
        if self.count >= MAX_ALIASES {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }

    pub(crate) fn is_mapped(&self) -> bool {
        self.count != 0
    }

    pub(crate) fn wire<'a>(&'a self, physical: &'a str) -> &'a str {
        self.mapping.get(physical).map_or(physical, String::as_str)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn predecessor(&self, wire: &str) -> Option<&str> {
        self.predecessors.get(wire).map(String::as_str)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn assigned(&self) -> impl Iterator<Item = &String> {
        self.mapping.values()
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn physical<'a>(&'a self, wire: &'a str) -> &'a str {
        self.mapping
            .iter()
            .find_map(|(key, value)| (value == wire).then_some(key.as_str()))
            .unwrap_or(wire)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataIdentity<'a> {
    #[serde(borrow)]
    id: &'a RawValue,
    #[serde(borrow)]
    development: Option<DevelopmentIdentity<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevelopmentIdentity<'a> {
    #[serde(borrow)]
    origin_conversation_id: Option<&'a RawValue>,
}

pub(crate) fn reidentify(
    metadata: &mut String,
    identity: impl Fn(&str) -> String,
) -> io::Result<()> {
    let parsed: MetadataIdentity<'_> = serde_json::from_str(metadata).map_err(|_| invalid())?;
    let fields = [
        parsed
            .development
            .and_then(|development| development.origin_conversation_id),
        Some(parsed.id),
    ];
    let mut changes = Vec::new();
    for raw in fields.into_iter().flatten() {
        let token = raw.get();
        let id: String = serde_json::from_str(token).map_err(|_| invalid())?;
        let mapped = identity(&id);
        if mapped == id {
            continue;
        }
        // Identity translation must round-trip without normalizing signed metadata.
        if token != format!("\"{id}\"") {
            return Err(invalid());
        }
        let start = token.as_ptr() as usize - metadata.as_ptr() as usize;
        changes.push((start, start + token.len(), format!("\"{mapped}\"")));
    }
    changes.sort_unstable_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    for (start, end, value) in changes {
        metadata.replace_range(start..end, &value);
    }
    Ok(())
}
