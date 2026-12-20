use std::io::{self, BufRead, BufReader, Read, Take};

use flate2::{Decompress, FlushDecompress, Status};
use sha1collisiondetection::Sha1CD;

use super::{PACK_V2, invalid_pack, pack_object_limit, pack_size_limit};

const SCRATCH_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct PackPreflightLimits {
    pub pack_bytes: u64,
    pub objects: u32,
    pub object_bytes: u64,
    pub inflated_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackPreflight {
    pub objects: u32,
    pub inflated_bytes: u64,
}

/// Type encoded in an ordinary Git pack entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackObjectKind {
    Commit,
    Tree,
    Blob,
}

/// Scans one Git v2 SHA-1 pack containing only non-delta commits, trees and blobs.
/// Checks framing, the checksum and actual inflation against the byte and object
/// budgets. Does not verify object contents or dependencies, resolve deltas,
/// bound CPU time, or qualify the pack for import from the network.
pub fn preflight_ordinary_pack(
    pack: impl Read,
    limits: PackPreflightLimits,
) -> io::Result<PackPreflight> {
    scan_ordinary_pack(pack, limits, &mut ())
}

pub(super) trait PackSink {
    fn begin_pack(&mut self, _objects: u32) -> io::Result<()> {
        Ok(())
    }

    fn begin_object(&mut self, _kind: PackObjectKind, _bytes: u64) -> io::Result<()> {
        Ok(())
    }

    fn write_chunk(&mut self, _bytes: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn end_object(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PackSink for () {}

pub(super) fn scan_ordinary_pack(
    pack: impl Read,
    limits: PackPreflightLimits,
    sink: &mut impl PackSink,
) -> io::Result<PackPreflight> {
    let mut input = PackInput::new(pack, limits.pack_bytes);
    let header = input.read_array::<12>(true)?;
    if &header[..8] != PACK_V2 {
        return Err(invalid_pack("Unsupported Git pack header"));
    }
    let declared_objects = u32::from_be_bytes(header[8..].try_into().unwrap());
    if declared_objects > limits.objects {
        return Err(pack_object_limit());
    }

    sink.begin_pack(declared_objects)?;
    let mut scratch = [0; SCRATCH_BYTES];
    let mut decoder = Decompress::new(true);
    let mut inflated_bytes = 0;
    for _ in 0..declared_objects {
        let (kind, declared_size) = read_entry_header(&mut input)?;
        if declared_size > limits.object_bytes
            || declared_size > limits.inflated_bytes - inflated_bytes
        {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Git pack exceeds the inflation budget",
            ));
        }
        sink.begin_object(kind, declared_size)?;
        inflated_bytes +=
            inflate_entry(&mut input, &mut decoder, &mut scratch, declared_size, sink)?;
        sink.end_object()?;
    }

    let checksum = std::mem::take(&mut input.hash)
        .finalize_cd()
        .map_err(|_| invalid_pack("Git pack checksum has a SHA-1 collision"))?;
    if input.read_array::<20>(false)?.as_slice() != checksum.as_slice()
        || !input.available()?.is_empty()
    {
        return Err(invalid_pack("Invalid Git pack checksum or trailing data"));
    }
    Ok(PackPreflight {
        objects: declared_objects,
        inflated_bytes,
    })
}

fn read_entry_header(input: &mut PackInput<impl Read>) -> io::Result<(PackObjectKind, u64)> {
    let [mut byte] = input.read_array::<1>(true)?;
    let kind = match (byte >> 4) & 7 {
        1 => PackObjectKind::Commit,
        2 => PackObjectKind::Tree,
        3 => PackObjectKind::Blob,
        _ => return Err(invalid_pack("Unsupported Git pack entry type")),
    };
    let mut size = u64::from(byte & 0x0f);
    let mut shift = 4;
    while byte & 0x80 != 0 {
        if shift >= u64::BITS {
            return Err(invalid_pack("Git pack entry size overflow"));
        }
        [byte] = input.read_array::<1>(true)?;
        let group = u64::from(byte & 0x7f);
        if group > u64::MAX >> shift || byte == 0 {
            return Err(invalid_pack("Invalid Git pack entry size encoding"));
        }
        size |= group << shift;
        shift += 7;
    }
    Ok((kind, size))
}

fn inflate_entry(
    input: &mut PackInput<impl Read>,
    decoder: &mut Decompress,
    scratch: &mut [u8; SCRATCH_BYTES],
    declared_size: u64,
    sink: &mut impl PackSink,
) -> io::Result<u64> {
    decoder.reset(true);
    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        // Request one extra byte to detect understated lengths without inflating the rest.
        let limit = (declared_size - before_out)
            .saturating_add(1)
            .min(SCRATCH_BYTES as u64) as usize;
        let status = decoder
            .decompress(
                input.available()?,
                &mut scratch[..limit],
                FlushDecompress::None,
            )
            .map_err(invalid_pack)?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let inflated = decoder.total_out();
        input.consume(consumed, true);
        if inflated > declared_size {
            return Err(invalid_pack("Git pack entry exceeds its declared size"));
        }
        sink.write_chunk(&scratch[..(inflated - before_out) as usize])?;
        if status == Status::StreamEnd {
            return if inflated == declared_size {
                Ok(inflated)
            } else {
                Err(invalid_pack(
                    "Git pack entry does not match its declared size",
                ))
            };
        }
        if consumed == 0 && inflated == before_out {
            return Err(invalid_pack("Incomplete Git pack entry"));
        }
    }
}

struct PackInput<R> {
    reader: BufReader<Take<R>>,
    remaining: u64,
    hash: Sha1CD,
}

impl<R: Read> PackInput<R> {
    fn new(pack: R, limit: u64) -> Self {
        Self {
            reader: BufReader::with_capacity(SCRATCH_BYTES, pack.take(limit.saturating_add(1))),
            remaining: limit,
            hash: Sha1CD::default(),
        }
    }

    fn available(&mut self) -> io::Result<&[u8]> {
        let bytes = self.reader.fill_buf()?;
        if self.remaining == 0 && !bytes.is_empty() {
            return Err(pack_size_limit());
        }
        Ok(&bytes[..self.remaining.min(bytes.len() as u64) as usize])
    }

    fn consume(&mut self, count: usize, hashed: bool) {
        if hashed {
            self.hash.update(&self.reader.buffer()[..count]);
        }
        self.reader.consume(count);
        self.remaining -= count as u64;
    }

    fn read_array<const N: usize>(&mut self, hashed: bool) -> io::Result<[u8; N]> {
        let mut output = [0; N];
        let mut written = 0;
        while written < N {
            let available = self.available()?;
            if available.is_empty() {
                return Err(invalid_pack("Incomplete Git pack"));
            }
            let take = available.len().min(N - written);
            output[written..written + take].copy_from_slice(&available[..take]);
            self.consume(take, hashed);
            written += take;
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{Compression, write::ZlibEncoder};

    use super::*;

    #[test]
    fn inflation_requires_exact_output_and_a_completed_stream() {
        let data = b"weekly planning notes\n".repeat(1024);
        let expected = data.len() as u64;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&data).unwrap();
        let compressed = encoder.finish().unwrap();
        let scan = |bytes: &[u8], declared_size| {
            let mut input = PackInput::new(bytes, bytes.len() as u64);
            inflate_entry(
                &mut input,
                &mut Decompress::new(true),
                &mut [0; SCRATCH_BYTES],
                declared_size,
                &mut (),
            )
        };
        assert_eq!(scan(&compressed, expected).unwrap(), expected);
        for (stream, size) in [
            (compressed.as_slice(), expected - 1),
            (compressed.as_slice(), expected + 1),
            (&compressed[..compressed.len() - 1], expected),
        ] {
            assert_eq!(
                scan(stream, size).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
