use std::{
    fs::File,
    io::{self, BufWriter, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};

use flate2::{Compression, write::ZlibEncoder};
use git2::{ObjectFormat, ObjectType, Odb, Oid, Repository};
use sha1collisiondetection::Sha1CD;

use super::{
    LocalPack, MaterializedPack, NETWORK_PREFLIGHT_CAPS, PACK_V2, PackObjectKind,
    PackPreflightLimits, graph::Graph, graph::VerifiedGraph, invalid_pack, pack_object_limit,
    pack_size_limit, staging_file, write_loose_header,
};

mod ranges;
pub(crate) use ranges::export_workspace_ranges;
#[cfg(test)]
mod tests;

/// Encodes exactly the verified closure, in ascending, unique SHA-1 ID order.
/// The content owner must keep the source stable and validate its dependencies
/// and staging directory before supplying them. This uses the trusted local ODB,
/// not a received pack.
/// Keep the returned plaintext in private local staging until encryption.
pub(crate) fn export_verified_ordinary_objects(
    source: &Repository,
    objects: &[Oid],
    roots: &[[u8; 20]],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<LocalPack> {
    export_verified_range(
        source,
        objects,
        roots,
        private_staging,
        max_pack_bytes,
        None,
    )
}

pub(crate) fn export_verified_range(
    source: &Repository,
    objects: &[Oid],
    roots: &[[u8; 20]],
    private_staging: &Path,
    max_pack_bytes: u64,
    prefix: Option<&MaterializedPack>,
) -> io::Result<LocalPack> {
    if source.is_shallow() || source.object_format() != ObjectFormat::Sha1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Ordinary pack export requires a non-shallow SHA-1 repository",
        ));
    }
    let limits = PackPreflightLimits {
        pack_bytes: max_pack_bytes.min(NETWORK_PREFLIGHT_CAPS.pack_bytes),
        ..NETWORK_PREFLIGHT_CAPS
    };
    let database = source.odb().map_err(io::Error::other)?;
    if objects.len() > limits.objects as usize {
        return Err(pack_object_limit());
    }
    let graph = read_graph(&database, objects)?;
    let empty = VerifiedGraph::default();
    let prefix = prefix
        .map(MaterializedPack::verified_graph)
        .transpose()?
        .unwrap_or(&empty);
    graph.verify(roots, prefix)?;
    write_pack(&database, objects, private_staging, limits)
}

fn read_graph(database: &Odb<'_>, objects: &[Oid]) -> io::Result<Graph> {
    let mut graph = Graph::new(objects.len(), Instant::now() + Duration::from_secs(30));
    for &id in objects {
        let (size, object_type) = database.read_header(id).map_err(io::Error::other)?;
        let id_bytes = id.as_bytes().try_into().map_err(invalid_pack)?;
        graph.add(id_bytes, object_kind(object_type)?, size as u64, || {
            let object = database.read(id).map_err(io::Error::other)?;
            if object.kind() != object_type || object.data().len() != size {
                return Err(invalid_pack("Git object does not match its header"));
            }
            Ok(object.data().to_vec())
        })?;
    }
    Ok(graph)
}

pub(crate) fn export_selected_objects(
    source: &Repository,
    objects: &[Oid],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<LocalPack> {
    let limits = PackPreflightLimits {
        pack_bytes: max_pack_bytes.min(NETWORK_PREFLIGHT_CAPS.pack_bytes),
        ..NETWORK_PREFLIGHT_CAPS
    };
    write_pack(
        &source.odb().map_err(io::Error::other)?,
        objects,
        private_staging,
        limits,
    )
}

/// Build an independent, private review repository. Each input can lack
/// objects selected from the other branch. Validate the union at projection.
pub(crate) fn copy_local_objects(
    database: &Odb<'_>,
    target: &Repository,
    mut selected: Vec<Oid>,
    space: &mut u64,
) -> io::Result<()> {
    selected.sort_unstable();
    for batch in selected.chunks(ranges::RANGE_OBJECTS) {
        let mut pending = vec![batch];
        while let Some(ids) = pending.pop() {
            let limits = PackPreflightLimits {
                pack_bytes: NETWORK_PREFLIGHT_CAPS.pack_bytes.min(*space),
                inflated_bytes: 64 << 20,
                ..NETWORK_PREFLIGHT_CAPS
            };
            match write_pack(database, ids, target.path(), limits) {
                Ok(pack) => {
                    *space -= pack.0.metadata()?.len();
                    super::index_local_pack(target, pack)?;
                }
                Err(error) if error.kind() == io::ErrorKind::FileTooLarge && ids.len() > 1 => {
                    let (left, right) = ids.split_at(ids.len() / 2);
                    pending.extend([right, left]);
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

fn write_pack(
    database: &Odb<'_>,
    objects: &[Oid],
    staging: &Path,
    limits: PackPreflightLimits,
) -> io::Result<LocalPack> {
    if objects.len() > limits.objects as usize {
        return Err(pack_object_limit());
    }
    if objects.is_empty()
        || objects
            .iter()
            .any(|id| id.object_format() != ObjectFormat::Sha1 || id.is_zero())
        || objects
            .windows(2)
            .any(|pair| pair[0].as_bytes() >= pair[1].as_bytes())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Ordinary pack export requires sorted unique SHA-1 object IDs",
        ));
    }
    let mut remaining = limits.inflated_bytes;
    let mut output = PackOutput {
        remaining: limits
            .pack_bytes
            .checked_sub(20)
            .ok_or_else(pack_size_limit)?,
        file: BufWriter::with_capacity(16 * 1024, staging_file(staging)?),
        hash: Sha1CD::default(),
    };
    output.write_all(PACK_V2)?;
    output.write_all(&(objects.len() as u32).to_be_bytes())?;
    for &id in objects {
        let (size, object_type) = database.read_header(id).map_err(io::Error::other)?;
        let kind = object_kind(object_type)?;
        if size as u64 > limits.object_bytes || size as u64 > remaining {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Git pack exceeds the inflation budget",
            ));
        }
        remaining -= size as u64;
        let object = database.read(id).map_err(io::Error::other)?;
        if object.kind() != object_type || object.data().len() != size {
            return Err(invalid_pack("Git object does not match its header"));
        }
        write_entry(&mut output, id, kind, object.data())?;
    }
    let checksum = output
        .hash
        .finalize_cd()
        .map_err(|_| invalid_pack("Git pack checksum has a SHA-1 collision"))?;
    output.file.write_all(&checksum)?;
    let mut file = output
        .file
        .into_inner()
        .map_err(|error| error.into_error())?;
    file.rewind()?;
    Ok(LocalPack(file))
}

fn object_kind(object_type: ObjectType) -> io::Result<PackObjectKind> {
    match object_type {
        ObjectType::Commit => Ok(PackObjectKind::Commit),
        ObjectType::Tree => Ok(PackObjectKind::Tree),
        ObjectType::Blob => Ok(PackObjectKind::Blob),
        _ => Err(invalid_pack("Unsupported ordinary Git object type")),
    }
}

fn write_entry(
    output: &mut impl Write,
    id: Oid,
    kind: PackObjectKind,
    body: &[u8],
) -> io::Result<()> {
    let mut hash = Sha1CD::default();
    write_loose_header(&mut hash, kind, body.len() as u64)?;
    hash.update(body);
    let actual = hash
        .finalize_cd()
        .map_err(|_| invalid_pack("Git object has a SHA-1 collision"))?;
    if actual.as_slice() != id.as_bytes() {
        return Err(invalid_pack("Git object does not match its ID"));
    }
    write_entry_header(output, kind, body.len() as u64)?;
    let mut compressed = ZlibEncoder::new(output, Compression::fast());
    compressed.write_all(body)?;
    compressed.try_finish()
}

pub(super) fn write_entry_header(
    output: &mut impl Write,
    kind: PackObjectKind,
    mut size: u64,
) -> io::Result<()> {
    let entry_type = match kind {
        PackObjectKind::Commit => 1,
        PackObjectKind::Tree => 2,
        PackObjectKind::Blob => 3,
    };
    let mut byte = (entry_type << 4) | (size & 15) as u8;
    size >>= 4;
    while size != 0 {
        output.write_all(&[byte | 128])?;
        byte = (size & 127) as u8;
        size >>= 7;
    }
    output.write_all(&[byte])
}

struct PackOutput {
    remaining: u64,
    file: BufWriter<File>,
    hash: Sha1CD,
}

impl Write for PackOutput {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.len() as u64 > self.remaining {
            return Err(pack_size_limit());
        }
        let written = self.file.write(input)?;
        self.hash.update(&input[..written]);
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
