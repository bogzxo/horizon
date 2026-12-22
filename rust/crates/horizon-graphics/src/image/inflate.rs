//! Minimal zlib/deflate decoder used by the OpenEXR `ZIPS`/`ZIP` chunks.
//!
//! OpenEXR stores each chunk as a zlib stream. Supporting it here keeps the
//! reader portable (no C dependency, no extra crate) and independent of the
//! host. The decoder accepts stored, fixed-Huffman and dynamic-Huffman blocks
//! and verifies the Adler-32 checksum and exact output size.

use std::sync::OnceLock;

/// Inflate a zlib stream into exactly `output.len()` bytes.
pub(super) fn zlib_inflate(source: &[u8], output: &mut [u8]) -> Result<(), String> {
    if source.len() < 2 {
        return Err("zlib stream is truncated".into());
    }
    let cmf = source[0];
    let flg = source[1];
    if cmf & 0x0f != 8 || cmf >> 4 > 7 {
        return Err("zlib stream does not use deflate".into());
    }
    if (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 {
        return Err("zlib header check failed".into());
    }
    if flg & 0x20 != 0 {
        return Err("zlib preset dictionaries are not supported".into());
    }

    let mut bits = Bits::new(&source[2..]);
    inflate_blocks(&mut bits, output)?;

    let rest = bits.rest();
    if rest.len() != 4 {
        return Err("missing or trailing zlib checksum bytes".into());
    }
    {
        let expected = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
        if adler32(output) != expected {
            return Err("zlib checksum mismatch".into());
        }
    }
    Ok(())
}

fn inflate_blocks(bits: &mut Bits<'_>, output: &mut [u8]) -> Result<(), String> {
    let mut out = 0usize;
    loop {
        let last = bits.bits(1)?;
        let kind = bits.bits(2)?;
        match kind {
            0 => {
                bits.align_byte();
                let header = bits.take_bytes(4)?;
                let len = u16::from_le_bytes([header[0], header[1]]) as usize;
                let nlen = u16::from_le_bytes([header[2], header[3]]) as usize;
                if len != (!nlen & 0xffff) {
                    return Err("stored block length check failed".into());
                }
                let data = bits.take_bytes(len)?;
                let end = out
                    .checked_add(len)
                    .filter(|&end| end <= output.len())
                    .ok_or_else(|| "deflate output is larger than expected".to_string())?;
                output[out..end].copy_from_slice(data);
                out = end;
            }
            1 => {
                let (literals, distances) = fixed_tables();
                out = inflate_codes(bits, output, out, literals, distances)?;
            }
            2 => {
                let (literals, distances) = dynamic_tables(bits)?;
                out = inflate_codes(bits, output, out, &literals, &distances)?;
            }
            _ => return Err("invalid deflate block type".into()),
        }
        if last == 1 {
            break;
        }
    }
    if out != output.len() {
        return Err(format!(
            "deflate output is {out} bytes, expected {}",
            output.len()
        ));
    }
    Ok(())
}

fn inflate_codes(
    bits: &mut Bits<'_>,
    output: &mut [u8],
    mut out: usize,
    literals: &Huffman,
    distances: &Huffman,
) -> Result<usize, String> {
    loop {
        let symbol = literals.decode(bits)?;
        match symbol {
            0..=255 => {
                if out >= output.len() {
                    return Err("deflate output is larger than expected".into());
                }
                output[out] = symbol as u8;
                out += 1;
            }
            256 => return Ok(out),
            257..=285 => {
                let index = (symbol - 257) as usize;
                let length = usize::from(LENGTH_BASE[index])
                    + bits.bits(u32::from(LENGTH_EXTRA[index]))? as usize;
                let distance_symbol = distances.decode(bits)? as usize;
                if distance_symbol >= 30 {
                    return Err("invalid distance code".into());
                }
                let distance = usize::from(DISTANCE_BASE[distance_symbol])
                    + bits.bits(u32::from(DISTANCE_EXTRA[distance_symbol]))? as usize;
                if distance > out {
                    return Err("distance reaches before the start of the output".into());
                }
                let end = out
                    .checked_add(length)
                    .filter(|&end| end <= output.len())
                    .ok_or_else(|| "deflate output is larger than expected".to_string())?;
                while out < end {
                    output[out] = output[out - distance];
                    out += 1;
                }
            }
            _ => return Err("invalid literal/length code".into()),
        }
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn fixed_tables() -> &'static (Huffman, Huffman) {
    static FIXED: OnceLock<(Huffman, Huffman)> = OnceLock::new();
    FIXED.get_or_init(|| {
        let mut literals = vec![0u8; 288];
        for (symbol, length) in literals.iter_mut().enumerate() {
            *length = match symbol {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let distances = vec![5u8; 32];
        (
            Huffman::build(&literals).expect("fixed literal table"),
            Huffman::build(&distances).expect("fixed distance table"),
        )
    })
}

fn dynamic_tables(bits: &mut Bits<'_>) -> Result<(Huffman, Huffman), String> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let literal_count = bits.bits(5)? as usize + 257;
    if literal_count > 286 {
        return Err("invalid literal count".into());
    }
    let distance_count = bits.bits(5)? as usize + 1;
    let code_length_count = bits.bits(4)? as usize + 4;

    let mut code_lengths = [0u8; 19];
    for &symbol in ORDER.iter().take(code_length_count) {
        code_lengths[symbol] = bits.bits(3)? as u8;
    }
    let code_lengths = Huffman::build(&code_lengths)?;

    let total = literal_count + distance_count;
    let mut lengths = vec![0u8; total];
    let mut index = 0usize;
    while index < total {
        match code_lengths.decode(bits)? {
            symbol @ 0..=15 => {
                lengths[index] = symbol as u8;
                index += 1;
            }
            16 => {
                if index == 0 {
                    return Err("repeat code with no previous length".into());
                }
                let previous = lengths[index - 1];
                let repeat = 3 + bits.bits(2)? as usize;
                if index + repeat > total {
                    return Err("code length repeat overflows the table".into());
                }
                lengths[index..index + repeat].fill(previous);
                index += repeat;
            }
            17 => {
                let repeat = 3 + bits.bits(3)? as usize;
                if index + repeat > total {
                    return Err("code length repeat overflows the table".into());
                }
                index += repeat;
            }
            18 => {
                let repeat = 11 + bits.bits(7)? as usize;
                if index + repeat > total {
                    return Err("code length repeat overflows the table".into());
                }
                index += repeat;
            }
            _ => return Err("invalid code length symbol".into()),
        }
    }

    if lengths[256] == 0 {
        return Err("dynamic block has no end-of-block code".into());
    }
    Ok((
        Huffman::build(&lengths[..literal_count])?,
        Huffman::build(&lengths[literal_count..])?,
    ))
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            if length as usize >= counts.len() {
                return Err("Huffman code length exceeds 15".into());
            }
            counts[length as usize] += 1;
        }
        counts[0] = 0;

        let mut left = 1i32;
        for length in 1..16 {
            left <<= 1;
            left -= i32::from(counts[length]);
            if left < 0 {
                return Err("over-subscribed Huffman code".into());
            }
        }

        let mut offsets = [0u16; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + counts[length];
        }

        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let offset = offsets[length as usize] as usize;
                if offset >= symbols.len() {
                    return Err("Huffman symbol table overflows".into());
                }
                symbols[offset] = symbol as u16;
                offsets[length as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for length in 1..16 {
            code |= bits.bits(1)? as i32;
            let count = i32::from(self.counts[length]);
            if code - first < count {
                let symbol = index + (code - first);
                return self
                    .symbols
                    .get(symbol as usize)
                    .copied()
                    .ok_or_else(|| "invalid Huffman symbol".to_string());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code".into())
    }
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u32,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buffer: 0,
            count: 0,
        }
    }

    fn bits(&mut self, need: u32) -> Result<u32, String> {
        while self.count < need {
            let byte = *self
                .data
                .get(self.pos)
                .ok_or_else(|| "unexpected end of deflate stream".to_string())?;
            self.pos += 1;
            self.buffer |= u32::from(byte) << self.count;
            self.count += 8;
        }
        let value = self.buffer & ((1u32 << need) - 1);
        self.buffer >>= need;
        self.count -= need;
        Ok(value)
    }

    /// Drop the unused bits of the current byte and rewind whole buffered bytes.
    fn align_byte(&mut self) {
        let drop = self.count % 8;
        self.buffer >>= drop;
        self.count -= drop;
        let whole = (self.count / 8) as usize;
        self.pos -= whole;
        self.buffer = 0;
        self.count = 0;
    }

    fn take_bytes(&mut self, len: usize) -> Result<&'a [u8], String> {
        if self.count != 0 {
            return Err("stored block is not byte aligned".into());
        }
        let end = self
            .pos
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| "unexpected end of deflate stream".to_string())?;
        let value = &self.data[self.pos..end];
        self.pos = end;
        Ok(value)
    }

    fn rest(&mut self) -> &'a [u8] {
        self.align_byte();
        &self.data[self.pos..]
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_and_dynamic_blocks_have_exact_output_and_checksum() {
        // Python zlib.compress(b"stored", level=0) and zlib.compress(b"abcde"*1000).
        let stored = [
            120, 1, 1, 6, 0, 249, 255, 115, 116, 111, 114, 101, 100, 9, 60, 2, 146,
        ];
        let mut out = [0u8; 6];
        zlib_inflate(&stored, &mut out).unwrap();
        assert_eq!(&out, b"stored");
        let dynamic = [
            120, 156, 237, 196, 49, 1, 0, 0, 8, 3, 160, 172, 234, 236, 95, 193, 20, 126, 112, 80,
            61, 217, 146, 36, 73, 146, 36, 73, 146, 148, 199, 14, 198, 122, 142, 2,
        ];
        let mut bytes = [0u8; 5000];
        zlib_inflate(&dynamic, &mut bytes).unwrap();
        assert_eq!(&bytes[..], b"abcde".repeat(1000));
        for end in 0..dynamic.len() {
            assert!(zlib_inflate(&dynamic[..end], &mut bytes).is_err());
        }
        let mut bad = dynamic;
        *bad.last_mut().unwrap() ^= 1;
        assert!(zlib_inflate(&bad, &mut bytes).is_err());
    }

    #[test]
    fn adler32_matches_known_vectors() {
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn rejects_broken_headers_and_outputs() {
        let mut output = [0u8; 4];
        assert!(zlib_inflate(&[0x78], &mut output).is_err());
        assert!(zlib_inflate(&[0x00, 0x00, 0x00, 0x00, 0x00], &mut output).is_err());
        assert!(
            zlib_inflate(
                &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
                &mut [0u8; 4]
            )
            .is_err()
        );
    }
}
