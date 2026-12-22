//! Zstandard size preflight for the fixed, dictionary-free VXM2 profile.
//! Bevy exposes a whole-image reader only. Count regenerated literals plus
//! match lengths BEFORE passing it a frame. No match copies or allocations
//! proportional to a declared length here. RFC 8878 sections 3.1.1 and 4.1.
const BLOCK: usize = 128 * 1024;
const LL: &[i16] = &[
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
const OF: &[i16] = &[
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];
const ML: &[i16] = &[
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];

fn word(data: &[u8], bit: usize, n: usize) -> Option<usize> {
    if bit + n > data.len() * 8 {
        return None;
    }
    let mut bytes = [0u8; 4];
    let tail = &data[bit / 8..];
    let len = tail.len().min(4);
    bytes[..len].copy_from_slice(&tail[..len]);
    Some(((u32::from_le_bytes(bytes) as usize) >> (bit & 7)) & ((1 << n) - 1))
}

#[derive(Default, Clone, Copy)]
struct Entry {
    symbol: usize,
    bits: usize,
    base: usize,
}
#[derive(Default)]
struct Table {
    log: usize,
    states: Vec<Entry>,
}

impl Table {
    fn load(&mut self, data: &mut &[u8], mode: u8, kind: usize) -> Option<()> {
        let max = [35, 31, 52][kind];
        let mut freq = [0i16; 53];
        match mode {
            3 => return (!self.states.is_empty()).then_some(()),
            1 => {
                let (&sym, rest) = data.split_first()?;
                if sym as usize > max {
                    return None;
                }
                *data = rest;
                self.log = 0;
                self.states.clear();
                self.states.push(Entry {
                    symbol: sym as usize,
                    ..Entry::default()
                });
                return Some(());
            }
            0 => {
                self.log = [6, 5, 6][kind];
                let fixed = [LL, OF, ML][kind];
                freq[..fixed.len()].copy_from_slice(fixed);
            }
            _ => {
                self.log = 5 + word(data, 0, 4)?;
                if self.log > [9, 8, 9][kind] {
                    return None;
                }
                let mut bit = 4;
                let mut left = 1usize << self.log;
                let mut sym = 0;
                while left > 0 {
                    if sym > max {
                        return None;
                    }
                    let n = (left + 1).ilog2() as usize;
                    let threshold = (2 << n) - 2 - left;
                    let mut value = word(data, bit, n)?;
                    bit += n;
                    if value >= threshold {
                        if word(data, bit, 1)? != 0 {
                            value += (1 << n) - threshold;
                        }
                        bit += 1;
                    }
                    freq[sym] = value as i16 - 1;
                    left = left.checked_sub(freq[sym].unsigned_abs() as usize)?;
                    sym += 1;
                    if value == 1 {
                        loop {
                            let run = word(data, bit, 2)?;
                            bit += 2;
                            sym += run;
                            if sym > max + 1 {
                                return None;
                            }
                            if run != 3 {
                                break;
                            }
                        }
                    }
                }
                *data = data.get(bit.div_ceil(8)..)?;
            }
        }
        let size = 1 << self.log;
        self.states.resize(size, Entry::default());
        let mut high = size;
        for (i, &f) in freq.iter().enumerate() {
            if f < 0 {
                high -= 1;
                self.states[high].symbol = i;
            }
        }
        let mut pos = 0;
        for (i, &f) in freq.iter().enumerate() {
            for _ in 0..f {
                self.states[pos].symbol = i;
                loop {
                    pos = (pos + size / 2 + size / 8 + 3) & (size - 1);
                    if pos < high {
                        break;
                    }
                }
            }
        }
        if pos != 0 {
            return None;
        }
        for state in &mut self.states {
            let f = &mut freq[state.symbol];
            let next = f.unsigned_abs() as usize;
            if next == 0 {
                return None;
            }
            state.bits = self.log - next.ilog2() as usize;
            state.base = (next << state.bits) - size;
            *f = next as i16 + 1;
        }
        Some(())
    }
}

fn compressed(data: &[u8], tables: &mut [Table; 3]) -> Option<usize> {
    let kind = data.first()? & 3;
    let format = (data[0] >> 2) & 3;
    let (literals, skip) = if kind < 2 {
        let (start, n) = match format {
            1 => (4, 12),
            3 => (4, 20),
            _ => (3, 5),
        };
        let count = word(data, start, n)?;
        (count, (start + n) / 8 + if kind == 1 { 1 } else { count })
    } else {
        let n = [10, 10, 14, 18][format as usize];
        (word(data, 4, n)?, (4 + 2 * n) / 8 + word(data, 4 + n, n)?)
    };
    let (&first, mut rest) = data.get(skip..)?.split_first()?;
    let count = match first {
        0 => return rest.is_empty().then_some(literals),
        1..=127 => first as usize,
        255 => {
            let v = word(rest, 0, 16)?;
            rest = &rest[2..];
            v + 0x7f00
        }
        _ => {
            let v = rest.first()?;
            rest = &rest[1..];
            ((first as usize - 128) << 8) + *v as usize
        }
    };
    if literals + 3 * count > BLOCK {
        return None;
    }
    let (&modes, mut stream) = rest.split_first()?;
    if modes & 3 != 0 {
        return None;
    }
    for (i, t) in tables.iter_mut().enumerate() {
        t.load(&mut stream, (modes >> (6 - 2 * i)) & 3, i)?;
    }
    let last = *stream.last()?;
    if last == 0 {
        return None;
    }
    let mut cursor = 8 * stream.len() - 1 - last.leading_zeros() as usize;
    let mut take = |n: usize| {
        cursor = cursor.checked_sub(n)?;
        word(stream, cursor, n)
    };
    let mut state = [0; 3];
    for i in 0..3 {
        state[i] = take(tables[i].log)?;
    }
    let mut output = literals;
    let mut used = 0;
    for seq in 0..count {
        let [ll, of, ml] = std::array::from_fn(|i| tables[i].states[state[i]]);
        take(of.symbol)?;
        let (base, bits) = match ml.symbol {
            k @ 0..=31 => (k + 3, 0),
            k @ 32..=42 => (
                [35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99][k - 32],
                [1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5][k - 32],
            ),
            k => ((1 << (k - 36)) + 3, k - 36),
        };
        output += base + take(bits)?;
        let (base, bits) = match ll.symbol {
            k @ 0..=15 => (k, 0),
            k @ 16..=24 => (
                [16, 18, 20, 22, 24, 28, 32, 40, 48][k - 16],
                [1, 1, 1, 1, 2, 2, 3, 3, 4][k - 16],
            ),
            k => (1 << (k - 19), k - 19),
        };
        used += base + take(bits)?;
        if used > literals || output > BLOCK {
            return None;
        }
        if seq + 1 < count {
            for (i, e) in [(0, ll), (2, ml), (1, of)] {
                state[i] = e.base + take(e.bits)?;
            }
        }
    }
    (cursor == 0).then_some(output)
}

#[cfg(test)]
pub(super) fn fits(blocks: &[u8], remaining: usize) -> bool {
    fits_with_trailer(blocks, remaining, 4)
}

pub(super) fn fits_with_trailer(mut blocks: &[u8], mut remaining: usize, trailer: usize) -> bool {
    let mut tables = Default::default();
    while blocks.len() >= 3 + trailer {
        let header =
            usize::from(blocks[0]) + (usize::from(blocks[1]) << 8) + (usize::from(blocks[2]) << 16);
        let len = header >> 3;
        let kind = (header >> 1) & 3;
        if len > BLOCK || kind == 3 {
            return false;
        }
        let end = 3 + if kind == 1 { 1 } else { len };
        let Some(data) = blocks.get(3..end) else {
            return false;
        };
        let bytes = if kind == 2 {
            let Some(n) = compressed(data, &mut tables) else {
                return false;
            };
            n
        } else {
            len
        };
        if bytes > remaining || bytes > BLOCK {
            return false;
        }
        remaining -= bytes;
        blocks = &blocks[end..];
        if header & 1 != 0 {
            return remaining == 0 && blocks.len() == trailer;
        }
    }
    false
}

#[test]
fn rejects_overrun_underflow_and_trailing_blocks() {
    let rle = [131, 0, 0, 128, 0, 0, 0, 0];
    assert!(fits(&rle, 16));
    assert!(!fits(&rle, 15));
    assert!(!fits(&rle, 17));
    assert!(!fits(&rle.repeat(2), 16));
    assert!(!fits(&[3, 0, 16, 0, 0, 0, 0, 0], 16));
}
