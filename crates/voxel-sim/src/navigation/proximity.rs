//! Reusable horizontal broad phase for local queries. Positions may be
//! widely separated. Storage depends on the number of entries only.
use glam::{ivec2, Vec2};

const EMPTY: u32 = u32::MAX;

#[derive(Default)]
pub struct Proximity {
    heads: Vec<u32>,
    prev: Vec<u32>,
}
#[inline]
fn cell(x: i32, y: i32, mask: usize) -> usize {
    ((x as usize).wrapping_mul(0x9e37_79b1) ^ (y as usize).wrapping_mul(0x83d2_ea0b)) & mask
}
impl Proximity {
    /// Visit each pair of points within `radius` once, larger index
    /// first. The traversal order is stable for a given input. Supply
    /// `None` to skip an entry without renumbering the remaining indices.
    /// Use local coordinates and resolve heights and any other constraints
    /// in the callback. The point accessor must remain stable for this call.
    pub fn pairs<T>(
        &mut self,
        entries: &[T],
        radius: f32,
        point: impl Fn(&T) -> Option<Vec2>,
        mut see: impl FnMut(usize, usize),
    ) {
        assert!(radius.is_finite() && radius > 0. && entries.len() < EMPTY as usize);
        if entries.len() < 2 {
            return;
        }
        self.heads
            .resize((entries.len() * 4).next_power_of_two().max(16), EMPTY);
        self.heads.fill(EMPTY);
        self.prev.clear();
        let mask = self.heads.len() - 1;
        let scale = radius.recip();
        let rr = radius * radius;
        for (i, entry) in entries.iter().enumerate() {
            let Some(at) = point(entry) else {
                self.prev.push(EMPTY);
                continue;
            };
            let tile = (at * scale).floor().as_ivec2();
            let key = cell(tile.x, tile.y, mask);
            self.prev.push(self.heads[key]);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let x = tile.x.wrapping_add(dx);
                    let y = tile.y.wrapping_add(dy);
                    let mut j = self.heads[cell(x, y, mask)];
                    while j != EMPTY {
                        let other = point(&entries[j as usize]).unwrap();
                        // Distinct cells can address the same bucket,
                        // including neighbours of the requested cell.
                        if at.distance_squared(other) <= rr
                            && (other * scale).floor().as_ivec2() == ivec2(x, y)
                        {
                            see(i, j as usize);
                        }
                        j = self.prev[j as usize];
                    }
                }
            }
            self.heads[key] = i as u32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unordered_pairs_once_even_at_cell_borders() {
        let mut index = Proximity::default();
        let mut points: Vec<_> = (0..192)
            .map(|i| {
                Vec2::new(
                    ((i * 13) % 23) as f32 * 0.25 - 2.75,
                    ((i * 11) % 29) as f32 * 0.125 - 2.,
                )
            })
            .collect();
        points.extend([
            Vec2::ZERO,
            Vec2::ZERO,
            Vec2::X,
            Vec2::NEG_Y,
            Vec2::splat(-52919.),
            Vec2::splat(-52919.25),
        ]);
        for n in [points.len(), 1, 0, 17, 82, points.len()] {
            for r in [0.25f32, 1., 0.71, 6., 1.8] {
                let mut expected = vec![];
                let pick = |p: &Vec2| (p.x != 0.25).then_some(*p);
                for i in 0..n {
                    for j in 0..i {
                        if pick(&points[i]).is_some()
                            && pick(&points[j]).is_some()
                            && points[i].distance_squared(points[j]) <= r * r
                        {
                            expected.push((i, j));
                        }
                    }
                }
                let mut found = vec![];
                index.pairs(&points[..n], r, pick, |i, j| found.push((i, j)));
                let mut again = vec![];
                index.pairs(&points[..n], r, pick, |i, j| again.push((i, j)));
                assert_eq!(found, again);
                found.sort_unstable();
                assert_eq!(found, expected);
            }
        }
    }
}
