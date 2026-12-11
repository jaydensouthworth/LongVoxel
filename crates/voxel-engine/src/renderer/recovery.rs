//! A sparse frame stores its regular samples in the top left of the
//! G-buffer. Its recovery rays are indexed by queue position, including
//! positions skipped because the current pattern already covers them.
use super::HOLE_CAP;

#[derive(Clone, Copy, Debug)]
pub(super) struct Storage {
    pub width: u32,
    pub height: u32,
    half: [u32; 4],
    sparse: [u32; 4],
}

impl Storage {
    pub fn new(w: u32, h: u32) -> Self {
        // No pixel can enter the next frame's queue more than once. At
        // most HOLE_CAP entries survive. The same queue can be consumed
        // at a different rate from the frame that filled it.
        let capacity = HOLE_CAP.min(w * h);
        let mut out = Self {
            width: w,
            height: h,
            half: [w.div_ceil(2), 0, w / 2, 0],
            sparse: [0, h.div_ceil(2), w, 0],
        };
        let half_short = (w / 2) * h < capacity;
        let sparse_short = (h / 2) * w < capacity;
        if half_short || sparse_short {
            // Pad the shorter axis. Even a 1 by 16384 target only grows
            // to 2 by 16384. Normal desktop images require no padding.
            let extra = if w >= h {
                out.height += capacity.div_ceil(w);
                [0, h, w, 0]
            } else {
                let stride = capacity.div_ceil(h);
                out.width += stride;
                [w, 0, stride, 0]
            };
            if half_short {
                out.half = extra;
            }
            if sparse_short {
                out.sparse = extra;
            }
        }
        out
    }

    /// The full rate rejects every recovery ray in holes.comp.
    pub fn rect(&self, mode: u32) -> [u32; 4] {
        if mode == 1 {
            self.half
        } else {
            self.sparse
        }
    }
}

#[test]
fn every_index_fits_and_stays_clear_of_all_sampling_patterns() {
    let dims = [
        1, 2, 3, 4, 5, 31, 32, 33, 137, 289, 512, 513, 719, 724, 725, 768, 863, 1024, 1279, 1440,
        2560, 4225, 8192, 16384,
    ];
    for w in dims {
        for h in dims {
            let storage = Storage::new(w, h);
            assert!(storage.width >= w && storage.height >= h);
            assert!(storage.width <= 16384 && storage.height <= 16384);
            if w >= 1024 && h >= 512 {
                assert_eq!((storage.width, storage.height), (w, h));
            }
            let n = (w * h).min(HOLE_CAP);
            for mode in 1..=4 {
                let [x, y, stride, _] = storage.rect(mode);
                let pw = w.div_ceil(if mode >= 3 { 4 } else { 2 });
                let ph = h.div_ceil(match mode {
                    1 => 1,
                    4 => 4,
                    _ => 2,
                });
                assert!(x >= pw || y >= ph);
                assert!(stride > 0 && x + stride <= storage.width);
                assert!(y + (n - 1) / stride < storage.height);
            }
        }
    }
}
