//! Shortlists for a dense collection of small lights. Cells wrap, so a
//! light a whole period away can appear on the list but is rejected by
//! the ordinary radius test. An overflowing cell uses the original BVH.
//! Each list fits one extra LightNode at the end of its frame's buffer.
use super::{GpuLightNode, LightTree, Node};

const CELLS: usize = 32 * 8 * 32;
const SIDE: f32 = 4.;
const LIMIT: usize = 15;
type List = [u16; LIMIT + 1];
const _: () = assert!(size_of::<List>() == size_of::<GpuLightNode>());

#[derive(Default)]
pub(crate) struct Bins {
    lists: Vec<List>,
}

impl Bins {
    pub fn extra(nodes: usize) -> usize {
        // For small trees, or clouds too dense for shortlists, use
        // the regular incremental uploads alone.
        if (31..=4095).contains(&nodes) {
            CELLS
        } else {
            0
        }
    }

    pub fn upload(&mut self, tree: &LightTree, origin: [f64; 3], dst: &mut [u8]) -> bool {
        if Self::extra(tree.len()) == 0 {
            return false;
        }
        self.lists.resize(CELLS, [0; LIMIT + 1]);
        self.lists.fill([0; LIMIT + 1]);
        let mut cost = 0usize;
        for (i, node) in tree.nodes.iter().enumerate() {
            let Node::Light(light) = node else { continue };
            // Match the shader's rebased floats. Include boundary cells
            // under rounding, even for tiny lights and negative coordinates.
            let center: [f32; 3] = std::array::from_fn(|k| (light.position[k] - origin[k]) as f32);
            let r = light.radius_m;
            if r > 32. || center.iter().any(|x| x.abs() > 1.0e7) {
                return false;
            }
            let guard = 8. * f32::EPSILON * r.max(1.);
            let at = |x: f32| (x / SIDE).floor() as i32;
            let [x0, y0, z0] = center.map(|c| at(c - (r + guard)));
            let [x1, y1, z1] = center.map(|c| at(c + (r + guard)));
            // When a light spans more than a whole vertical period,
            // each bin must account for its nearest periodic image.
            let all_heights = y1 - y0 >= 8;
            let y1 = y1.min(y0 + 7);
            let reach_sq = (r + guard).powi(2);
            let gap_sq = |c: f32, k: i32| {
                let d = c - k as f32 * SIDE;
                (-d).max(d - SIDE).max(0.).powi(2)
            };
            cost += ((x1 - x0 + 1) * (y1 - y0 + 1) * (z1 - z0 + 1)) as usize;
            if cost > CELLS * LIMIT {
                return false;
            }
            for z in z0..=z1 {
                let dz = gap_sq(center[2], z);
                for y in y0..=y1 {
                    let dy = if all_heights {
                        0.
                    } else {
                        gap_sq(center[1], y)
                    };
                    let row = ((z as usize & 31) * 8 + (y as usize & 7)) * 32;
                    for x in x0..=x1 {
                        if gap_sq(center[0], x) + dy + dz > reach_sq {
                            continue;
                        }
                        let list = &mut self.lists[row + (x as usize & 31)];
                        let next = list[0] as usize + 1;
                        if next <= LIMIT {
                            // Keep leaf order, including after a tree edit.
                            list[next] = i as u16;
                        }
                        list[0] = next as u16;
                    }
                }
            }
        }
        let start = tree.len() * size_of::<GpuLightNode>();
        let bytes = bytemuck::cast_slice(&self.lists);
        dst[start..start + bytes.len()].copy_from_slice(bytes);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_light::PointLight;

    fn light(p: [f64; 3]) -> PointLight {
        PointLight {
            position: p,
            radius_m: 5.,
            color: [1.; 3],
            intensity: 1.,
        }
    }

    fn lookup(p: [f32; 3], bytes: &[u8]) -> List {
        let [x, y, z] = p.map(|v| (v * 0.25).floor() as i32 as usize);
        let k = (x & 31) + 32 * ((y & 7) + 8 * (z & 31));
        bytemuck::pod_read_unaligned(&bytes[k * 32..][..32])
    }

    #[test]
    fn candidates_cover_the_exact_light_after_a_shift_or_an_edit() -> anyhow::Result<()> {
        for sign in [-1., 1.] {
            let base = 2f64.powi(45) * sign;
            let mut lights: Vec<_> = (0..64)
                .map(|i| {
                    light([
                        base + (i % 8) as f64 * 15.,
                        -2.,
                        -base + (i / 8) as f64 * 13.,
                    ])
                })
                .collect();
            let mut tree = LightTree::build(&lights)?;
            let mut bins = Bins::default();
            let mut storage = vec![0x3d; (tree.len() + Bins::extra(tree.len())) * 32];
            for n in 0..3 {
                lights[9].position[0] -= 3.;
                tree.apply(tree.prepare(&lights)?);
                let origin = [base + 127. + n as f64, -8., -base - 34.];
                assert!(bins.upload(&tree, origin, &mut storage));
                let (tree_bytes, data) = storage.split_at(tree.len() * 32);
                assert!(tree_bytes.iter().all(|&x| x == 0x3d));
                for (index, node) in tree.nodes.iter().enumerate() {
                    let Node::Light(l) = node else { continue };
                    let centre: [f32; 3] =
                        std::array::from_fn(|k| (l.position[k] - origin[k]) as f32);
                    for dim in 0..3 {
                        for offset in [-4.9999995, -2., 0., 3., 4.9999995] {
                            let mut p = centre;
                            p[dim] += offset;
                            let list = lookup(p, data);
                            let found = &list[1..=usize::from(list[0])];
                            assert!(found.windows(2).all(|v| v[0] < v[1]));
                            assert!(found.contains(&(index as u16)), "{p:?} lost lamp {index}");
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn dense_or_large_lights_fall_back_without_truncating_the_list() -> anyhow::Result<()> {
        let mut lights = vec![light([0.; 3]); 19];
        let mut tree = LightTree::build(&lights)?;
        let mut bins = Bins::default();
        let mut storage = vec![0; (tree.len() + Bins::extra(tree.len())) * 32];
        assert!(bins.upload(&tree, [0.; 3], &mut storage));
        let data = &storage[tree.len() * 32..];
        assert!(usize::from(lookup([0.; 3], data)[0]) > LIMIT);
        assert_eq!(lookup([16., 0., 0.], data)[0], 0);
        // All within the bounding box. Only a single face neighbour
        // touches a sphere of radius five, the diagonal is empty.
        assert_eq!(lookup([4., 0., 0.], data)[0], 19);
        assert_eq!(lookup([4., 0., 4.], data)[0], 0);
        lights[12].radius_m = 24.;
        tree.apply(tree.prepare(&lights)?);
        assert!(bins.upload(&tree, [0.; 3], &mut storage));
        let data = &storage[tree.len() * 32..];
        assert_eq!(lookup([20., 8., 0.], data)[0], 1);
        lights[12].radius_m = 500.;
        tree.apply(tree.prepare(&lights)?);
        assert!(!bins.upload(&tree, [0.; 3], &mut storage));
        Ok(())
    }
}
