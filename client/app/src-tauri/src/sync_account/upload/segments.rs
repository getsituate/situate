use std::io::{self, BufRead};

use situate_sync_protocol::manifest::MAX_SEGMENT_BYTES;

const MIN_SEGMENT_BYTES: usize = 512 * 1024;
const CUT_BITS: u32 = 21;

const GEAR: [u64; 256] = {
    let mut table = [0; 256];
    let mut seed = 0x58abdc2873f11f61_u64;
    let mut i = 0;
    while i < table.len() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        table[i] = seed;
        i += 1;
    }
    table
};

/// Recent bytes determine the cut, so an insertion need not move every later boundary.
pub(super) fn read_segment(input: &mut impl BufRead, output: &mut Vec<u8>) -> io::Result<()> {
    let mut hash = 0_u64;
    loop {
        let available = input.fill_buf()?;
        let limit = available.len().min(MAX_SEGMENT_BYTES - output.len());
        if limit == 0 {
            return Ok(());
        }
        let cut = available[..limit]
            .iter()
            .enumerate()
            .find_map(|(i, &byte)| {
                hash = (hash << 1).wrapping_add(GEAR[usize::from(byte)]);
                let end = i + 1;
                (output.len() + end >= MIN_SEGMENT_BYTES && hash >> (u64::BITS - CUT_BITS) == 0)
                    .then_some(end)
            });
        let count = cut.unwrap_or(limit);
        output.extend_from_slice(&available[..count]);
        input.consume(count);
        if cut.is_some() {
            return Ok(());
        }
    }
}
