use std::io::{self, Read, Write};

use crate::sync_pack::{
    PackObjectKind, PackPreflight, PackPreflightLimits, clamp_network_limits, invalid_pack,
    pack_size_limit,
    preflight::{PackSink, scan_ordinary_pack},
};

const END: u8 = 0;
const COMMIT: u8 = 1;
const TREE: u8 = 2;
const BLOB: u8 = 3;
const LIMIT: u8 = 4;
const INVALID: u8 = 5;

fn read<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            invalid_pack("Truncated pack worker stream")
        } else {
            error
        }
    })?;
    Ok(bytes)
}

pub(super) fn send(
    mut pack: impl Read,
    limits: PackPreflightLimits,
    mut pipe: impl Write,
) -> io::Result<()> {
    pipe.write_all(&limits.pack_bytes.to_be_bytes())?;
    pipe.write_all(&limits.objects.to_be_bytes())?;
    pipe.write_all(&limits.object_bytes.to_be_bytes())?;
    pipe.write_all(&limits.inflated_bytes.to_be_bytes())?;
    if io::copy(&mut pack, &mut pipe)? != limits.pack_bytes {
        return Err(invalid_pack("Pack changed during transfer"));
    }
    Ok(())
}

pub(super) fn scan(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let limits = clamp_network_limits(PackPreflightLimits {
        pack_bytes: u64::from_be_bytes(read(&mut input)?),
        objects: u32::from_be_bytes(read(&mut input)?),
        object_bytes: u64::from_be_bytes(read(&mut input)?),
        inflated_bytes: u64::from_be_bytes(read(&mut input)?),
    });
    let mut pack = input.take(limits.pack_bytes + 1);
    let status = match scan_ordinary_pack(&mut pack, limits, &mut Frames(&mut output)) {
        Ok(_) if pack.limit() == 1 => END,
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => LIMIT,
        _ => INVALID,
    };
    output.write_all(&[status])?;
    output.flush()
}

struct Frames<W>(W);

impl<W: Write> PackSink for Frames<W> {
    fn begin_object(&mut self, kind: PackObjectKind, bytes: u64) -> io::Result<()> {
        self.0.write_all(&[match kind {
            PackObjectKind::Commit => COMMIT,
            PackObjectKind::Tree => TREE,
            PackObjectKind::Blob => BLOB,
        }])?;
        self.0.write_all(&bytes.to_be_bytes())
    }

    fn write_chunk(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }
}

// Treat the decoder as untrusted. Only the parent owns the stage, computes
// object IDs and decides how many bytes to read or reserve.
pub(super) fn receive(
    mut input: impl Read,
    limits: PackPreflightLimits,
    expected: u32,
    sink: &mut impl PackSink,
) -> io::Result<PackPreflight> {
    let mut summary = PackPreflight {
        objects: 0,
        inflated_bytes: 0,
    };
    if expected > limits.objects {
        return Err(pack_size_limit());
    }
    sink.begin_pack(expected)?;
    let mut buffer = [0; 32 * 1024];
    loop {
        let kind = match read::<1>(&mut input)?[0] {
            END if summary.objects == expected && input.read(&mut buffer[..1])? == 0 => {
                return Ok(summary);
            }
            COMMIT => PackObjectKind::Commit,
            TREE => PackObjectKind::Tree,
            BLOB => PackObjectKind::Blob,
            LIMIT => return Err(pack_size_limit()),
            _ => return Err(invalid_pack("Invalid pack worker response")),
        };
        let mut bytes = u64::from_be_bytes(read(&mut input)?);
        if summary.objects == expected
            || bytes > limits.object_bytes
            || bytes > limits.inflated_bytes - summary.inflated_bytes
        {
            return Err(invalid_pack("Pack worker exceeded the object budget"));
        }
        sink.begin_object(kind, bytes)?;
        summary.objects += 1;
        summary.inflated_bytes += bytes;
        while bytes > 0 {
            let count = (bytes as usize).min(buffer.len());
            input
                .read_exact(&mut buffer[..count])
                .map_err(|_| invalid_pack("Incomplete pack object"))?;
            sink.write_chunk(&buffer[..count])?;
            bytes -= count as u64;
        }
        sink.end_object()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_pack::NETWORK_PREFLIGHT_CAPS;

    #[test]
    fn rejects_missing_extra_or_oversized_objects_and_trailing_bytes() {
        let mut frame = vec![BLOB];
        frame.extend(1u64.to_be_bytes());
        frame.extend([b'x', END]);
        let receive_one = |input: &[u8]| receive(input, NETWORK_PREFLIGHT_CAPS, 1, &mut ());
        assert_eq!(receive_one(&frame).unwrap().inflated_bytes, 1);
        for length in 0..frame.len() {
            assert!(receive_one(&frame[..length]).is_err());
        }
        assert!(receive_one(&[END]).is_err());
        assert!(receive(&frame[..], NETWORK_PREFLIGHT_CAPS, 0, &mut ()).is_err());
        assert!(receive_one(&[frame.as_slice(), &[END]].concat()).is_err());
        frame[1..9].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(receive_one(&frame).is_err());
    }

    #[test]
    fn round_trip_requires_the_pack_trailer_and_exact_length() {
        use sha1collisiondetection::Sha1CD;
        let mut pack = b"PACK\0\0\0\x02\0\0\0\0".to_vec();
        let mut checksum = Sha1CD::default();
        checksum.update(&pack);
        pack.extend(checksum.finalize_cd().unwrap());
        let limits = PackPreflightLimits {
            pack_bytes: pack.len() as u64,
            ..NETWORK_PREFLIGHT_CAPS
        };
        let mut request = Vec::new();
        send(&pack[..], limits, &mut request).unwrap();
        let run = |input: &[u8]| {
            let mut response = Vec::new();
            scan(input, &mut response).unwrap();
            receive(&response[..], limits, 0, &mut ())
        };
        assert_eq!(run(&request).unwrap().objects, 0);
        *request.last_mut().unwrap() ^= 1;
        assert!(run(&request).is_err());
        assert!(run(&request[..request.len() - 1]).is_err());
    }
}
