use std::{
    io::{self, BufWriter, Read, Write},
    path::Path,
    time::Instant,
};

use cap_std::{ambient_authority, fs::Dir};
use flate2::{Compression, CrcWriter, write::ZlibEncoder};
use ring::digest::{Context, SHA256};
use sha1collisiondetection::Sha1CD;

use super::{DecodedPack, DiskBudget, StagedFile, check_deadline, lowercase_hex, new_file};
use crate::{
    durable_storage::rename_noreplace,
    sync_pack::{PACK_V2, invalid_pack, ordinary_writer::write_entry_header},
};

type Id = [u8; 20];

struct Entry {
    id: Id,
    crc: u32,
    offset: u32,
}

/// Re-encode verified bodies locally. Git never indexes the incoming byte stream.
pub(super) fn write_range(
    directory: &Path,
    packs: &mut [DecodedPack],
    count: u32,
    remaining: &mut u64,
    deadline: Instant,
) -> io::Result<[StagedFile; 2]> {
    let mut entries = Vec::with_capacity(count as usize);
    let mut output = Output::new(directory, "incoming", remaining)?;
    output.write_all(PACK_V2)?;
    output.write_all(&count.to_be_bytes())?;
    let mut buffer = [0; 16 * 1024];
    for pack in packs {
        for ordinal in 0..pack.object_count() {
            check_deadline(deadline)?;
            let mut object = pack.object(ordinal)?.ok_or(io::ErrorKind::InvalidData)?;
            // Git index v2 reserves the high bit for a separate large-offset table.
            let offset = i32::try_from(output.bytes).map_err(|_| io::ErrorKind::FileTooLarge)?;
            let mut entry = CrcWriter::new(&mut output);
            write_entry_header(&mut entry, object.kind(), object.byte_length())?;
            let mut encoder = ZlibEncoder::new(&mut entry, Compression::fast());
            loop {
                check_deadline(deadline)?;
                let size = object.read(&mut buffer)?;
                if size == 0 {
                    break;
                }
                encoder.write_all(&buffer[..size])?;
            }
            encoder.finish()?;
            entries.push(Entry {
                id: object.id(),
                crc: entry.crc().sum(),
                offset: offset as u32,
            });
        }
    }
    let (mut pack, checksum) = output.finish()?;
    let stem = format!("pack-{}", lowercase_hex(checksum));
    let dir = Dir::open_ambient_dir(directory, ambient_authority())?;
    let name = format!("{stem}.pack");
    rename_noreplace(&dir, &pack.name, &dir, &name)?;
    pack.name = name;
    let mut index = Output::new(directory, &format!("{stem}.idx"), remaining)?;
    write_index(&mut index, &mut entries, checksum, deadline)?;
    Ok([pack, index.finish()?.0])
}

fn write_index(
    out: &mut impl Write,
    entries: &mut [Entry],
    checksum: Id,
    deadline: Instant,
) -> io::Result<()> {
    entries.sort_unstable_by_key(|entry| entry.id);
    out.write_all(b"\xfftOc\0\0\0\x02")?;
    let mut fanout = [0u32; 256];
    for entry in entries.iter() {
        fanout[entry.id[0] as usize] += 1;
    }
    let mut total = 0u32;
    for count in fanout {
        total += count;
        out.write_all(&total.to_be_bytes())?;
    }
    for entry in entries.iter() {
        check_deadline(deadline)?;
        out.write_all(&entry.id)?;
    }
    for entry in entries.iter() {
        out.write_all(&entry.crc.to_be_bytes())?;
    }
    for entry in entries.iter() {
        out.write_all(&entry.offset.to_be_bytes())?;
    }
    out.write_all(&checksum)
}

struct Output<'a> {
    name: String,
    file: BufWriter<DiskBudget<'a>>,
    checksum: Sha1CD,
    fingerprint: Context,
    bytes: u64,
}

impl<'a> Output<'a> {
    fn new(directory: &Path, name: &str, remaining: &'a mut u64) -> io::Result<Self> {
        Ok(Self {
            name: name.to_owned(),
            file: BufWriter::with_capacity(
                64 * 1024,
                DiskBudget {
                    file: new_file(&directory.join(name))?,
                    remaining,
                },
            ),
            checksum: Sha1CD::default(),
            fingerprint: Context::new(&SHA256),
            bytes: 0,
        })
    }

    fn finish(mut self) -> io::Result<(StagedFile, Id)> {
        let trailer = self
            .checksum
            .finalize_cd()
            .map_err(|_| invalid_pack("Git staging checksum has a SHA-1 collision"))?;
        self.file.write_all(&trailer)?;
        self.file.flush()?;
        self.fingerprint.update(&trailer);
        let file = StagedFile {
            name: self.name,
            bytes: self.bytes + trailer.len() as u64,
            digest: self.fingerprint.finish(),
        };
        Ok((file, trailer.into()))
    }
}

impl Write for Output<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.file.write(data)?;
        self.checksum.update(&data[..written]);
        self.fingerprint.update(&data[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
