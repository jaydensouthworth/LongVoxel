use super::{BodyInstance, MAX_BODIES, PREFAB_BASE};
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Quat, Vec3};

// Preorder node layout. A miss jumps to the first node after this subtree.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub(super) struct Node {
    pub(super) lo: [f32; 3],
    end: u32,
    pub(super) hi: [f32; 3],
    body: u32,
}

pub(super) const CAPACITY: usize = 2 * MAX_BODIES - 1;

#[derive(Clone, Copy)]
struct Leaf {
    lo: Vec3,
    hi: Vec3,
    center: Vec3,
    index: u32,
}

#[derive(Default)]
pub(super) struct Bounds {
    pub models: Vec<[u32; 3]>,
    pub prefabs: Vec<[u32; 3]>,
    leaves: Vec<Leaf>,
    nodes: Vec<Node>,
}

impl Bounds {
    /// Same traversal as the voxel instances. A mesh leaf refers to an
    /// actor's frame record rather than to a voxel model.
    pub fn build_actors(&mut self, boxes: impl Iterator<Item = (Vec3, Vec3, u32)>) -> &[Node] {
        self.nodes.clear();
        self.leaves.clear();
        self.leaves.extend(boxes.map(|(lo, hi, index)| Leaf {
            lo, hi, index, center: (lo + hi) * 0.5,
        }));
        if !self.leaves.is_empty() {
            emit(&mut self.leaves, &mut self.nodes);
        }
        &self.nodes
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    fn dimensions(&self, model: f32) -> Option<[u32; 3]> {
        let id = model as usize;
        if model != id as f32 {
            return None;
        }
        let dims = if id >= PREFAB_BASE as usize {
            self.prefabs.get(id - PREFAB_BASE as usize)
        } else {
            self.models.get(id)
        };
        dims.copied().filter(|d| d.iter().all(|&v| v != 0))
    }

    pub fn has_model(&self, model: f32) -> bool {
        self.dimensions(model).is_some()
    }

    /// Zero skips the shader query, a positive value identifies the only possible
    /// caster, and -1 selects the complete tree. Expanding the candidate boxes
    /// by the receiver's bounds tests the entire receiver in one sunlight ray.
    pub fn assign_sun_candidates(&self, instances: &mut [BodyInstance], sun: Option<Vec3>) {
        for body in instances.iter_mut() {
            body.spare[2] = 0.;
        }
        if self.leaves.len() <= 1 || sun.is_some_and(|dir| dir.y <= 0.) {
            return;
        }
        let Some(sun) = sun else {
            for leaf in &self.leaves {
                instances[leaf.index as usize].spare[2] = -1.;
            }
            return;
        };
        let inv = Vec3::from_array(
            sun.to_array()
                .map(|d| if d == 0. { f32::MAX } else { d.recip() }),
        );
        for leaf in &self.leaves {
            let mut i = 0;
            let mut candidate = 0.;
            while i < self.nodes.len() {
                let node = self.nodes[i];
                let a = (Vec3::from(node.lo) - leaf.hi) * inv;
                let b = (Vec3::from(node.hi) - leaf.lo) * inv;
                if a.max(b).min_element() < a.min(b).max_element().max(0.) {
                    i = node.end as usize;
                    continue;
                }
                i += 1;
                if node.body != u32::MAX && node.body != leaf.index {
                    if candidate != 0. {
                        candidate = -1.;
                        break;
                    }
                    candidate = (node.body + 1) as f32;
                }
            }
            instances[leaf.index as usize].spare[2] = candidate;
        }
    }

    pub fn build(&mut self, bodies: &[BodyInstance]) -> &[Node] {
        self.leaves.clear();
        self.nodes.clear();
        for (i, b) in bodies.iter().enumerate() {
            let Some(dims) = self.dimensions(b.model) else {
                continue;
            };
            let half = Vec3::from_array(dims.map(|n| n as f32 * (0.5 * crate::VOXEL_SIZE_M)));
            let rotation = Mat3::from_quat(Quat::from_array(b.rot));
            let center = Vec3::from(b.pos) + rotation * (half - Vec3::from(b.com));
            let extent = rotation.x_axis.abs() * half.x
                + rotation.y_axis.abs() * half.y
                + rotation.z_axis.abs() * half.z;
            // Enclose rounding on the rotation and on camera-relative placement.
            let room = (center.abs() + extent + Vec3::ONE) * (4.0 * f32::EPSILON);
            self.leaves.push(Leaf {
                lo: center - extent - room,
                hi: center + extent + room,
                center,
                index: i as u32,
            });
        }
        if !self.leaves.is_empty() {
            emit(&mut self.leaves, &mut self.nodes);
        }
        &self.nodes
    }
}

fn emit(leaves: &mut [Leaf], nodes: &mut Vec<Node>) {
    let at = nodes.len();
    let first = leaves[0];
    let (mut lo, mut hi) = (first.lo, first.hi);
    for leaf in &leaves[1..] {
        lo = lo.min(leaf.lo);
        hi = hi.max(leaf.hi);
    }
    nodes.push(Node {
        lo: lo.to_array(),
        hi: hi.to_array(),
        body: u32::MAX,
        end: 0,
    });
    if leaves.len() == 1 {
        nodes[at].body = first.index;
    } else {
        let ext = hi - lo;
        let axis = if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        };
        let mid = leaves.len() / 2;
        leaves.select_nth_unstable_by(mid, |a, b| a.center[axis].total_cmp(&b.center[axis]));
        let (left, right) = leaves.split_at_mut(mid);
        emit(left, nodes);
        emit(right, nodes);
    }
    nodes[at].end = nodes.len() as u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sunlight_sweep_finds_only_other_bodies_up_sun() {
        for x in [-204_800., 204_800.] {
            let mut tree = Bounds {
                models: vec![[8, 8, 8]],
                ..Default::default()
            };
            let receiver = BodyInstance {
                pos: [x, 0., 0.],
                rot: Quat::IDENTITY.into(),
                ..Default::default()
            };
            let mut bodies = [
                receiver,
                BodyInstance {
                    pos: [x, 2., 0.],
                    ..receiver
                },
                BodyInstance {
                    pos: [x + 2., 2., 0.],
                    ..receiver
                },
            ];
            tree.build(&bodies);
            tree.assign_sun_candidates(&mut bodies, Some(Vec3::Y));
            assert_eq!(bodies.map(|b| b.spare[2]), [2., 0., 0.]);
            tree.assign_sun_candidates(&mut bodies, Some(Vec3::new(1., 1., 0.).normalize()));
            assert_eq!(bodies[0].spare[2], 3.);
            bodies[2].pos = [x, 4., 0.];
            tree.build(&bodies);
            tree.assign_sun_candidates(&mut bodies, Some(Vec3::Y));
            assert_eq!(bodies.map(|b| b.spare[2]), [-1., 3., 0.]);
            tree.assign_sun_candidates(&mut bodies, Some(-Vec3::Y));
            assert_eq!(bodies.map(|b| b.spare[2]), [0.; 3]);
            tree.assign_sun_candidates(&mut bodies, None);
            assert_eq!(bodies.map(|b| b.spare[2]), [-1.; 3]);
        }
    }

    #[test]
    #[ignore = "CPU timing"]
    fn time_sun_candidate_selection() {
        use std::{hint::black_box, time::Instant};
        let sun = Vec3::new(-1., 1., 0.2).normalize();
        for count in [1, 128, MAX_BODIES] {
            let mut tree = Bounds {
                models: vec![[12, 12, 12]],
                ..Default::default()
            };
            let mut bodies: Vec<_> = (0..count)
                .map(|i| BodyInstance {
                    pos: [
                        2.0 * (i % 64) as f32,
                        (i % 7) as f32 * 0.5,
                        (i / 64) as f32 * 1.75,
                    ],
                    rot: Quat::from_rotation_y(i as f32 * 0.07).into(),
                    ..Default::default()
                })
                .collect();
            tree.build(&bodies);
            let mut us = Vec::new();
            for i in 0..220 {
                let start = Instant::now();
                tree.assign_sun_candidates(black_box(&mut bodies), Some(sun));
                if i >= 20 {
                    us.push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
            us.sort_by(f64::total_cmp);
            let queried = bodies.iter().filter(|b| b.spare[2] != 0.).count();
            eprintln!(
                "{count} bodies, {queried} potential receivers: CPU p50/p99 {:.2}/{:.2} us",
                us[100], us[197]
            );
        }
    }

    #[test]
    fn every_transformed_corner_and_body_survives_subtree_skips() {
        let mut tree = Bounds {
            models: vec![[8, 16, 24]],
            prefabs: vec![[32, 48, 16]],
            ..Default::default()
        };
        let bodies: Vec<_> = (0..MAX_BODIES)
            .map(|i| BodyInstance {
                model: if i % 2 == 0 { 0. } else { PREFAB_BASE as f32 },
                pos: [
                    147_000. + (i % 61) as f32,
                    3. * (i % 7) as f32,
                    (i / 61) as f32,
                ],
                rot: Quat::from_rotation_z(0.05 * (i % 17) as f32).to_array(),
                com: [0.17, 0.4, 0.65],
                ..Default::default()
            })
            .collect();
        let nodes = tree.build(&bodies);
        assert_eq!(nodes.len(), CAPACITY);
        let mut seen = vec![false; bodies.len()];
        for (i, node) in nodes.iter().enumerate() {
            if node.body == u32::MAX {
                let right = nodes[i + 1].end as usize;
                assert!((i + 1..node.end as usize).contains(&right));
                assert_eq!(nodes[right].end, node.end);
                for child in [nodes[i + 1], nodes[right]] {
                    assert!(Vec3::from(node.lo).cmple(Vec3::from(child.lo)).all());
                    assert!(Vec3::from(node.hi).cmpge(Vec3::from(child.hi)).all());
                }
            } else {
                assert_eq!(node.end as usize, i + 1);
                let index = node.body as usize;
                assert!(!seen[index]);
                seen[index] = true;
                let b = &bodies[index];
                let dims = if b.model == 0. {
                    [8., 16., 24.]
                } else {
                    [32., 48., 16.]
                };
                for bits in 0..8 {
                    let grid = Vec3::from_array([0, 1, 2].map(|k| {
                        if (bits >> k) & 1 != 0 {
                            dims[k]
                        } else {
                            0.
                        }
                    }));
                    let corner = Vec3::from(b.pos)
                        + Quat::from_array(b.rot)
                            * (grid * crate::VOXEL_SIZE_M - Vec3::from(b.com));
                    assert!(
                        corner.cmpge(Vec3::from(node.lo)).all()
                            && corner.cmple(Vec3::from(node.hi)).all()
                    );
                }
            }
        }
        assert!(seen.into_iter().all(|v| v));
        assert!(tree.build(&[]).is_empty());
    }
}
