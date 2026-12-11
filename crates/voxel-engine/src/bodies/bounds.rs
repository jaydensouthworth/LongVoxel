use super::{BodyInstance, MAX_BODIES, PREFAB_BASE};
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Quat, Vec3};

// Preorder node layout. A miss jumps to the first node after this subtree.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub(super) struct Node {
    lo: [f32; 3],
    end: u32,
    hi: [f32; 3],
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
    pub fn build(&mut self, bodies: &[BodyInstance]) -> &[Node] {
        self.leaves.clear();
        self.nodes.clear();
        for (i, b) in bodies.iter().enumerate() {
            let id = b.model as usize;
            let dims = if id >= PREFAB_BASE as usize {
                self.prefabs.get(id - PREFAB_BASE as usize)
            } else {
                self.models.get(id)
            };
            let Some(dims) = dims.filter(|d| d.iter().all(|&v| v != 0)) else {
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
