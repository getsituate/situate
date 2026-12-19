use git2::{ObjectType, Oid, Repository};
use std::{collections::BTreeMap, io};

pub(crate) fn write<'a>(
    repo: &Repository,
    records: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> io::Result<Oid> {
    let mut tree = repo.treebuilder(None).map_err(io::Error::other)?;
    for (name, bytes) in records {
        let id = repo.blob(bytes).map_err(io::Error::other)?;
        tree.insert(name, id, 0o100644).map_err(io::Error::other)?;
    }
    tree.write().map_err(io::Error::other)
}

pub(crate) fn read(
    repo: &Repository,
    id: Oid,
    count: usize,
    mut remaining: usize,
    limit: impl Fn(&str) -> Option<usize>,
) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid workspace record tree");
    let tree = repo.find_tree(id).map_err(io::Error::other)?;
    if tree.len() > count {
        return Err(invalid());
    }
    let db = repo.odb().map_err(io::Error::other)?;
    let mut records = BTreeMap::new();
    for entry in tree.iter() {
        let name = entry.name().map_err(|_| invalid())?;
        let max = limit(name).ok_or_else(invalid)?;
        if entry.filemode_raw() != 0o100644 || records.contains_key(name) {
            return Err(invalid());
        }
        let (size, kind) = db.read_header(entry.id()).map_err(io::Error::other)?;
        if kind != ObjectType::Blob || size > max {
            return Err(invalid());
        }
        remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
        let blob = repo.find_blob(entry.id()).map_err(io::Error::other)?;
        if blob.size() != size {
            return Err(invalid());
        }
        records.insert(name.to_owned(), blob.content().to_vec());
    }
    Ok(records)
}
