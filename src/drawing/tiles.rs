//! Sparse RGBA8 pixel storage in 256 px tiles: an empty (all zero) tile costs nothing,
//! and clones share tiles until one is written. Not yet used by `Layer`.

use std::sync::Arc;

pub const TILE: usize = 256;

#[derive(Clone, Debug)]
pub struct Tiles {
    w: usize,
    h: usize,
    tiles: Vec<Option<Arc<Vec<u8>>>>,
}

impl Tiles {
    pub fn new(w: usize, h: usize) -> Tiles {
        Tiles { w, h, tiles: vec![None; w.div_ceil(TILE) * h.div_ceil(TILE)] }
    }

    pub fn from_dense(px: &[u8], w: usize, h: usize) -> Tiles {
        let mut t = Tiles::new(w, h);
        t.write(0, 0, w, h, px);
        t
    }

    /// Writes a `rw` x `rh` block at (x, y). The block must lie inside the picture.
    pub fn write(&mut self, x: usize, y: usize, rw: usize, rh: usize, src: &[u8]) {
        assert!(x + rw <= self.w && y + rh <= self.h && src.len() == rw * rh * 4);
        let across = self.w.div_ceil(TILE);
        for ty in y / TILE..(y + rh).div_ceil(TILE) {
            for tx in x / TILE..(x + rw).div_ceil(TILE) {
                let (x0, x1) = (x.max(tx * TILE), (x + rw).min((tx + 1) * TILE));
                let (y0, y1) = (y.max(ty * TILE), (y + rh).min((ty + 1) * TILE));
                let row = |yy: usize| {
                    let s = ((yy - y) * rw + x0 - x) * 4;
                    &src[s..s + (x1 - x0) * 4]
                };
                let slot = &mut self.tiles[ty * across + tx];
                if slot.is_none() && (y0..y1).all(|yy| row(yy).iter().all(|b| *b == 0)) {
                    continue;
                }
                let tile = Arc::make_mut(slot.get_or_insert_with(|| Arc::new(vec![0; TILE * TILE * 4])));
                for yy in y0..y1 {
                    let d = ((yy - ty * TILE) * TILE + x0 - tx * TILE) * 4;
                    tile[d..d + (x1 - x0) * 4].copy_from_slice(row(yy));
                }
                if tile.iter().all(|b| *b == 0) {
                    *slot = None;
                }
            }
        }
    }

    pub fn to_dense(&self) -> Vec<u8> {
        let mut out = vec![0; self.w * self.h * 4];
        let across = self.w.div_ceil(TILE);
        for (i, tile) in self.tiles.iter().enumerate() {
            let Some(tile) = tile else { continue };
            let (x0, y0) = (i % across * TILE, i / across * TILE);
            let n = TILE.min(self.w - x0) * 4;
            for yy in y0..self.h.min(y0 + TILE) {
                let d = (yy * self.w + x0) * 4;
                let s = (yy - y0) * TILE * 4;
                out[d..d + n].copy_from_slice(&tile[s..s + n]);
            }
        }
        out
    }

    pub fn memory_bytes(&self) -> usize {
        self.tiles.iter().flatten().count() * TILE * TILE * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_exactly_and_empty_areas_cost_nothing() {
        let (w, h) = (600, 300);
        assert_eq!(Tiles::from_dense(&vec![0; w * h * 4], w, h).memory_bytes(), 0);
        let mut px = vec![0u8; w * h * 4];
        for i in [0, (299 * w + 599) * 4, (10 * w + 260) * 4] {
            px[i..i + 4].copy_from_slice(&[1, 2, 3, 4]);
        }
        let t = Tiles::from_dense(&px, w, h);
        assert_eq!(t.to_dense(), px);
        assert_eq!(t.memory_bytes(), 3 * TILE * TILE * 4);
    }

    #[test]
    fn writes_across_tile_edges_copy_on_write_and_free_cleared_tiles() {
        let mut a = Tiles::new(600, 300);
        a.write(250, 250, 12, 12, &[9; 12 * 12 * 4]);
        assert_eq!(a.memory_bytes(), 4 * TILE * TILE * 4);
        let kept = a.clone();
        a.write(250, 250, 12, 12, &[0; 12 * 12 * 4]);
        assert_eq!(a.memory_bytes(), 0);
        assert_eq!(kept.to_dense()[(255 * 600 + 255) * 4], 9);
    }
}
