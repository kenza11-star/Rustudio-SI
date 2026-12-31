//! Cutting a selected part onto its own layer, and painting over the hole it
//! leaves so the part can move without showing a gap.

use super::doc::{Drawing, IRect};

/// Moves the selected pixels of layer `from` to a new layer above it. With
/// `patch`, the hole is filled from the colors around it (good for flat color
/// and soft shading; lines under the part are not invented). `grow` widens the
/// hole by that many pixels so no rim of the part stays behind.
pub fn cut_to_layer(d: &mut Drawing, from: usize, name: &str, patch: bool, grow: usize) -> Result<usize, String> {
    let (w, h) = (d.w, d.h);
    let mask = d.selection.as_ref().ok_or("Select the part first (lasso around it).")?.mask.clone();
    let before = d.layers.get(from).ok_or("No such layer.")?.px.clone();
    let mut part = vec![0u8; w * h * 4];
    let mut any = false;
    for i in 0..w * h {
        for c in 0..4 {
            part[i * 4 + c] = ((before[i * 4 + c] as u32 * mask[i] as u32 + 127) / 255) as u8;
        }
        any |= part[i * 4 + 3] != 0;
    }
    if !any {
        return Err("There is no paint inside the selection on that layer.".into());
    }
    let mut hole: Vec<bool> = mask.iter().map(|&m| m != 0).collect();
    for _ in 0..grow.min(12) {
        let old = hole.clone();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                hole[i] = old[i] || (x > 0 && old[i - 1]) || (x + 1 < w && old[i + 1]) || (y > 0 && old[i - w]) || (y + 1 < h && old[i + w]);
            }
        }
    }
    let mut after = before.clone();
    if patch {
        fill_hole(&mut after, &hole, w, h);
    } else {
        for i in 0..w * h {
            for c in 0..4 {
                after[i * 4 + c] = ((before[i * 4 + c] as u32 * (255 - mask[i] as u32) + 127) / 255) as u8;
            }
        }
    }
    d.begin_group();
    d.active = from;
    let made = d.add_layer(Some(name), None);
    let top = match made {
        Ok(i) => i,
        Err(e) => {
            d.end_group();
            return Err(e);
        }
    };
    let all = IRect::new(0, 0, w as i32, h as i32);
    let empty = std::mem::replace(&mut d.layers[top].px, part);
    d.commit_patch(top, all, &empty);
    d.layers[from].px = after;
    d.commit_patch(from, all, &before);
    d.end_group();
    Ok(top)
}

fn neighbors(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten()
}

/// Fills the hole ring by ring with the average of the pixels already known,
/// then smooths it.
fn fill_hole(px: &mut [u8], hole: &[bool], w: usize, h: usize) {
    let mut unknown = hole.to_vec();
    let mut ring: Vec<usize> = (0..w * h).filter(|&i| unknown[i] && neighbors(i, w, h).any(|n| !unknown[n])).collect();
    let average = |px: &[u8], unknown: &[bool], i: usize| {
        let (mut sum, mut n) = ([0u32; 4], 0);
        for j in neighbors(i, w, h).filter(|&j| !unknown[j]) {
            for c in 0..4 {
                sum[c] += px[j * 4 + c] as u32;
            }
            n += 1;
        }
        sum.map(|s| ((s + n / 2) / n.max(1)) as u8)
    };
    while !ring.is_empty() {
        let colors: Vec<[u8; 4]> = ring.iter().map(|&i| average(px, &unknown, i)).collect();
        for (&i, color) in ring.iter().zip(&colors) {
            px[i * 4..i * 4 + 4].copy_from_slice(color);
            unknown[i] = false;
        }
        let mut next: Vec<usize> = ring.iter().flat_map(|&i| neighbors(i, w, h)).filter(|&j| unknown[j]).collect();
        next.sort_unstable();
        next.dedup();
        ring = next;
    }
    // Nothing around it at all (everything selected): clear it.
    for i in (0..w * h).filter(|&i| unknown[i]) {
        px[i * 4..i * 4 + 4].fill(0);
    }
    let inside: Vec<usize> = (0..w * h).filter(|&i| hole[i]).collect();
    for _ in 0..8 {
        for &i in &inside {
            let color = average(px, &unknown, i);
            px[i * 4..i * 4 + 4].copy_from_slice(&color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::doc::Selection;
    use super::*;

    #[test]
    fn the_part_moves_up_the_hole_is_patched_and_one_undo_restores() {
        let mut d = Drawing::new(16, 16, None).unwrap();
        for p in d.layers[0].px.chunks_exact_mut(4) {
            p.copy_from_slice(&[200, 150, 100, 255]);
        }
        for y in 6..10 {
            for x in 6..10 {
                d.layers[0].px[(y * 16 + x) * 4..][..4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let original = d.layers[0].px.clone();
        let mut s = Selection::empty(16, 16);
        for y in 6..10 {
            for x in 6..10 {
                s.mask[y * 16 + x] = 255;
            }
        }
        d.selection = Some(s);
        let top = cut_to_layer(&mut d, 0, "eye", true, 1).unwrap();
        assert_eq!(top, 1);
        assert_eq!(&d.layers[1].px[(7 * 16 + 7) * 4..][..4], &[0, 0, 0, 255]);
        assert_eq!(d.layers[1].px[3], 0);
        assert!(d.layers[0].px.chunks_exact(4).all(|p| p == [200, 150, 100, 255]));
        d.undo();
        assert_eq!(d.layers.len(), 1);
        assert_eq!(d.layers[0].px, original);
    }

    #[test]
    fn nothing_selected_or_empty_is_refused() {
        let mut d = Drawing::new(8, 8, None).unwrap();
        assert!(cut_to_layer(&mut d, 0, "x", true, 0).is_err());
        d.selection = Some(Selection { mask: vec![255; 64] });
        assert!(cut_to_layer(&mut d, 0, "x", true, 0).is_err());
        assert_eq!(d.layers.len(), 1);
    }
}
