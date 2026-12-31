//! A small animated GIF writer: one shared palette of up to 256 colors
//! (median cut) and LZW compression.

use std::collections::HashMap;

/// Colors are grouped by their top 5 bits per channel.
fn key(p: &[u8]) -> u16 {
    ((p[0] as u16 >> 3) << 10) | ((p[1] as u16 >> 3) << 5) | (p[2] as u16 >> 3)
}

fn channel(k: u16, c: usize) -> u32 {
    let v = ((k >> (10 - 5 * c)) & 31) as u32;
    (v << 3) | (v >> 2)
}

fn palette(frames: &[Vec<u8>]) -> Vec<[u8; 3]> {
    let mut count: HashMap<u16, u64> = HashMap::new();
    for f in frames {
        for p in f.chunks_exact(4) {
            *count.entry(key(p)).or_default() += 1;
        }
    }
    let mut all: Vec<(u16, u64)> = count.into_iter().collect();
    all.sort_unstable();
    let mut boxes = vec![all];
    while boxes.len() < 256 {
        // Split the box with the widest spread of one channel.
        let spread = |b: &[(u16, u64)], c: usize| {
            let v = b.iter().map(|e| channel(e.0, c));
            v.clone().max().unwrap_or(0) - v.min().unwrap_or(0)
        };
        let best = boxes.iter().enumerate().filter(|(_, b)| b.len() > 1).flat_map(|(i, b)| (0..3).map(move |c| (spread(b, c), i, c))).max();
        let Some((_, i, c)) = best else { break };
        let mut b = std::mem::take(&mut boxes[i]);
        b.sort_unstable_by_key(|e| (channel(e.0, c), e.0));
        let half: u64 = b.iter().map(|e| e.1).sum::<u64>() / 2;
        let mut seen = 0;
        let mut cut = 1;
        for (n, e) in b.iter().enumerate() {
            seen += e.1;
            if seen >= half {
                cut = (n + 1).min(b.len() - 1);
                break;
            }
        }
        let rest = b.split_off(cut);
        boxes[i] = b;
        boxes.push(rest);
    }
    boxes
        .iter()
        .map(|b| {
            let n: u64 = b.iter().map(|e| e.1).sum::<u64>().max(1);
            [0, 1, 2].map(|c| (b.iter().map(|e| channel(e.0, c) as u64 * e.1).sum::<u64>() / n) as u8)
        })
        .collect()
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, code: u16, size: u32) {
        self.acc |= (code as u32) << self.n;
        self.n += size;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
}

fn lzw(data: &[u8]) -> Vec<u8> {
    const CLEAR: u16 = 256;
    const END: u16 = 257;
    let mut bits = Bits { out: Vec::new(), acc: 0, n: 0 };
    let mut table: HashMap<(u16, u8), u16> = HashMap::new();
    let (mut next, mut size) = (END + 1, 9u32);
    bits.put(CLEAR, size);
    let mut cur = data.first().copied().unwrap_or(0) as u16;
    for &b in data.iter().skip(1) {
        if let Some(&code) = table.get(&(cur, b)) {
            cur = code;
            continue;
        }
        bits.put(cur, size);
        if next < 4096 {
            table.insert((cur, b), next);
            // The reader adds its entry one code later than the writer.
            if next == (1 << size) && size < 12 {
                size += 1;
            }
            next += 1;
        } else {
            bits.put(CLEAR, size);
            table.clear();
            (next, size) = (END + 1, 9);
        }
        cur = b as u16;
    }
    bits.put(cur, size);
    bits.put(END, size);
    if bits.n > 0 {
        bits.out.push(bits.acc as u8);
    }
    bits.out
}

/// A looping GIF of `count` opaque RGBA frames of `w` by `h`. Frames are made
/// one at a time; the palette comes from a sample of them.
pub fn encode(w: usize, h: usize, count: u32, mut frame: impl FnMut(u32) -> Vec<u8>, fps: u32) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > 0xffff || h > 0xffff || count == 0 {
        return Err("The frames do not match the size.".into());
    }
    let sample: Vec<Vec<u8>> = (0..count.min(24)).map(|i| frame(i * count / count.min(24))).collect();
    let pal = palette(&sample);
    let mut out = b"GIF89a".to_vec();
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    out.extend_from_slice(&[0xf7, 0, 0]);
    for i in 0..256 {
        out.extend_from_slice(&pal.get(i).copied().unwrap_or([0; 3]));
    }
    out.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
    let mut nearest: HashMap<u16, u8> = HashMap::new();
    let delay = (100 / fps.clamp(1, 50)) as u16;
    for n in 0..count {
        let f = frame(n);
        if f.len() != w * h * 4 {
            return Err("The frames do not match the size.".into());
        }
        out.extend_from_slice(&[0x21, 0xf9, 4, 0x04]);
        out.extend_from_slice(&delay.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0x2c, 0, 0, 0, 0]);
        out.extend_from_slice(&(w as u16).to_le_bytes());
        out.extend_from_slice(&(h as u16).to_le_bytes());
        out.extend_from_slice(&[0, 8]);
        let indexed: Vec<u8> = f
            .chunks_exact(4)
            .map(|p| {
                let k = key(p);
                *nearest.entry(k).or_insert_with(|| {
                    let d = |c: &[u8; 3]| (0..3).map(|i| (c[i] as i32 - channel(k, i) as i32).pow(2)).sum::<i32>();
                    pal.iter().enumerate().min_by_key(|(_, c)| d(c)).map_or(0, |(i, _)| i as u8)
                })
            })
            .collect();
        for block in lzw(&indexed).chunks(255) {
            out.push(block.len() as u8);
            out.extend_from_slice(block);
        }
        out.push(0);
    }
    out.push(0x3b);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_looping_gif_with_every_frame() {
        let a = [255u8, 0, 0, 255].repeat(6 * 4);
        let b = [0u8, 0, 255, 255].repeat(6 * 4);
        let g = encode(6, 4, 2, |n| if n == 0 { a.clone() } else { b.clone() }, 10).unwrap();
        assert!(g.starts_with(b"GIF89a") && g.ends_with(&[0x3b]));
        assert_eq!(g.windows(3).filter(|w| *w == [0x21, 0xf9, 4]).count(), 2);
        assert!(encode(6, 4, 1, |_| vec![0; 3], 10).is_err());
    }
}
