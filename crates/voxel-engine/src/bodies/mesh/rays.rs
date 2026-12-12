//! Camera-relative triangle queries for water rays and finite light segments.
//! A small CPU tree bounds the actors. The GPU skins and refits their
//! triangle trees before shading. No readback or hardware ray extension.
use super::*;
use crate::bodies::bounds::Bounds;
use glam::{Vec3, Vec4};

const GROUP: u32 = 128;
const LEAF: u32 = 8;
const RECORD: usize = 32;
const SCRATCH_BYTES: u64 = 64 << 20;

#[derive(Clone, Copy)]
struct Envelope {
    center: Vec3,
    half: Vec3,
    joint: usize,
}

pub(super) struct Shape {
    envelopes: Vec<Envelope>,
    source: u32,
    indices: u32,
    vertices: u32,
    triangles: u32,
    level: u32,
    stride: u32,
}

impl Shape {
    pub(super) fn new(mesh: &Geometry, bytes: u64, index_bytes: u64) -> Result<Self> {
        let source = u32::try_from(bytes / 4)?;
        let indices = u32::try_from(index_bytes / 4)?;
        let vertices = u32::try_from(mesh.vertices.len())?;
        let triangles = u32::try_from(mesh.indices.len() / 3)?;
        let leaves = triangles.div_ceil(LEAF).next_power_of_two();
        let level = leaves.ilog2();
        let stride = vertices
            .checked_add((2 * leaves - 1) * 2)
            .context("mesh tree too large")?;
        let mut boxes =
            vec![(Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)); mesh.joints];
        for v in &mesh.vertices {
            let p = Vec3::from(v.position);
            for (&j, &w) in v.joints.iter().zip(&v.weights) {
                if w > 0. {
                    let (lo, hi) = &mut boxes[j as usize];
                    *lo = lo.min(p);
                    *hi = hi.max(p);
                }
            }
        }
        let envelopes = boxes
            .into_iter()
            .enumerate()
            .filter_map(|(joint, (lo, hi))| {
                (lo.x <= hi.x).then_some(Envelope {
                    joint,
                    center: (lo + hi) * 0.5,
                    half: (hi - lo) * 0.5,
                })
            })
            .collect();
        Ok(Self {
            envelopes,
            source,
            indices,
            vertices,
            triangles,
            level,
            stride,
        })
    }

    /// A skinned point lies in the convex hull of its active joint boxes.
    fn bounds(&self, palette: &[Joint]) -> Result<(Vec3, Vec3)> {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for b in &self.envelopes {
            let rows = palette[b.joint].rows.map(Vec4::from);
            let c = Vec3::from(rows.map(|r| r.dot(b.center.extend(1.))));
            let h = Vec3::from(rows.map(|r| r.truncate().abs().dot(b.half)));
            lo = lo.min(c - h);
            hi = hi.max(c + h);
        }
        let pad = (lo.abs().max(hi.abs()) + Vec3::ONE) * 0.00002;
        ensure!(pad.is_finite(), "invalid mesh ray bounds");
        Ok((lo - pad, hi + pad))
    }

    /// Spatial median splits with the same per-leaf counts as the refit shader.
    pub(super) fn sorted(&self, mesh: &Geometry) -> Vec<[u32; 3]> {
        fn split(vertices: &[Vertex], tris: &mut [[u32; 3]], n: usize, per: usize, rem: usize) {
            if n == 1 {
                return;
            }
            let center = |t: &[u32; 3]| {
                let [a, b, c] = t.map(|i| Vec3::from(vertices[i as usize].position));
                a + b + c
            };
            let mut lo = Vec3::splat(f32::INFINITY);
            let mut hi = -lo;
            for t in tris.iter() {
                let x = center(t);
                lo = lo.min(x);
                hi = hi.max(x);
            }
            let dim = hi - lo;
            let axis = if dim.x >= dim.y && dim.x >= dim.z {
                0
            } else if dim.y >= dim.z {
                1
            } else {
                2
            };
            let mid = per * (n / 2) + rem.min(n / 2);
            tris.select_nth_unstable_by(mid, |a, b| center(a)[axis].total_cmp(&center(b)[axis]));
            let (a, b) = tris.split_at_mut(mid);
            split(vertices, a, n / 2, per, rem.min(n / 2));
            split(vertices, b, n / 2, per, rem.saturating_sub(n / 2));
        }
        let mut tris: Vec<[u32; 3]> = bytemuck::cast_slice(&mesh.indices).to_vec();
        let n = 1usize << self.level;
        let total = tris.len();
        split(&mesh.vertices, &mut tris, n, total / n, total % n);
        tris
    }
}

struct Job {
    push: [u32; 10],
    actors: u32,
}

#[derive(Default)]
struct Slot {
    jobs: Vec<Job>,
    count: u32,
    bounds: Option<([f32; 3], [f32; 3])>,
}

pub(in crate::bodies) struct Rays {
    pub(super) top: Buffer,
    pub(super) scratch: Buffer,
    refit: vk::Pipeline,
    pub(in crate::bodies) shade: LightingPipelines,
    capacity: usize,
    tree: Bounds,
    boxes: Vec<(Vec3, Vec3, u32)>,
    records: Vec<[u32; 8]>,
    slots: [Slot; 2],
}

impl Rays {
    pub(super) fn new(
        gpu: &mut Gpu,
        layout: vk::PipelineLayout,
        ranges: &[Range],
        capacity: usize,
    ) -> Result<Self> {
        let limit = u64::from(gpu.props.limits.max_storage_buffer_range);
        let table_size = (capacity * 2 * 3 * RECORD) as u64;
        ensure!(
            table_size <= limit,
            "mesh actor table exceeds device storage buffer range"
        );
        let largest = ranges
            .iter()
            .map(|r| u64::from(r.ray.stride) * 16)
            .max()
            .unwrap();
        let worst = ranges
            .iter()
            .map(|r| (16 * u64::from(r.ray.stride)).div_ceil(u64::from(r.joints)))
            .max()
            .unwrap()
            * capacity as u64;
        let room = worst.min(SCRATCH_BYTES.max(largest)).min(limit);
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let top = gpu.create_buffer(
            "mesh-ray-actors",
            table_size,
            usage,
            MemoryLocation::CpuToGpu,
        )?;
        let scratch =
            match gpu.create_buffer("mesh-ray-refit", room, usage, MemoryLocation::GpuOnly) {
                Ok(s) => s,
                Err(e) => {
                    gpu.destroy_buffer(top);
                    return Err(e);
                }
            };
        let stages = (|| {
            let d = &gpu.device;
            let refit = BodyRenderer::compute(gpu, layout, crate::shaders::MESH_REFIT, None)?;
            match LightingPipelines::new(d, |spec| {
                BodyRenderer::compute(gpu, layout, crate::shaders::SHADE_MESHES, Some(spec))
            }) {
                Ok(shade) => Ok((refit, shade)),
                Err(e) => {
                    unsafe { d.destroy_pipeline(refit, None) };
                    Err(e)
                }
            }
        })();
        let (refit, shade) = match stages {
            Ok(pair) => pair,
            Err(e) => {
                gpu.destroy_buffer(scratch);
                gpu.destroy_buffer(top);
                return Err(e);
            }
        };
        Ok(Self {
            top,
            scratch,
            refit,
            shade,
            capacity,
            tree: Bounds::default(),
            boxes: vec![],
            records: vec![],
            slots: Default::default(),
        })
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        unsafe { gpu.device.destroy_pipeline(self.refit, None) };
        self.shade.destroy(&gpu.device);
        gpu.destroy_buffer(self.scratch);
        gpu.destroy_buffer(self.top);
    }

    pub(super) fn upload(&mut self, parity: usize, frame: &Frame, ranges: &[Range]) -> Result<()> {
        let base = (parity * 3 * self.capacity) as u32;
        let actors = base + 2 * self.capacity as u32;
        let slot = &mut self.slots[parity];
        slot.jobs.clear();
        slot.count = 0;
        slot.bounds = None;
        self.records.clear();
        self.boxes.clear();
        let mut pos = 0u32;
        for batch in &frame.batches {
            let range = &ranges[batch.mesh];
            let shape = &range.ray;
            ensure!(
                self.records.len() + batch.count as usize <= self.capacity,
                "too many mesh instances for ray table"
            );
            let first = batch.first_joint + (parity * self.capacity) as u32;
            // The remaining instances still participate when the temporary
            // tree buffer fills. They use their original triangles directly.
            let fitting = ((self.scratch.size / 16) as u32 - pos) / shape.stride;
            let posed = batch.count.min(fitting);
            let mut begin = 0u32;
            while begin < posed {
                let actors = (posed - begin).min(65535);
                let push = [
                    shape.source,
                    shape.indices,
                    shape.vertices,
                    shape.triangles,
                    first + begin * range.joints,
                    range.joints,
                    pos + begin * shape.stride,
                    shape.stride,
                    shape.level,
                    0,
                ];
                slot.jobs.push(Job { push, actors });
                begin += actors;
            }
            for i in 0..batch.count {
                let start = (batch.first_joint + range.joints * i) as usize;
                let (lo, hi) = shape.bounds(&frame.joints[start..])?;
                self.boxes
                    .push((lo, hi, actors + self.records.len() as u32));
                self.records.push([
                    shape.source,
                    shape.indices,
                    shape.triangles,
                    first + range.joints * i,
                    pos,
                    shape.vertices,
                    if i < posed {
                        (2u32 << shape.level) - 1
                    } else {
                        0
                    },
                    0,
                ]);
                if i < posed {
                    pos += shape.stride;
                }
            }
        }
        let nodes = self.tree.build_actors(self.boxes.iter().copied());
        if let Some(root) = nodes.first() {
            write(
                &mut self.top,
                base as usize * RECORD,
                bytemuck::cast_slice(nodes),
            )?;
            write(
                &mut self.top,
                actors as usize * RECORD,
                bytemuck::cast_slice(&self.records),
            )?;
            slot.bounds = Some((root.lo, root.hi));
            slot.count = nodes.len() as u32;
        }
        Ok(())
    }

    pub(in crate::bodies) fn params(&self, parity: usize) -> [u32; 2] {
        [
            (parity * 3 * self.capacity) as u32,
            self.slots[parity].count,
        ]
    }

    pub(in crate::bodies) fn bounds(&self, parity: usize) -> Option<([f32; 3], [f32; 3])> {
        self.slots[parity].bounds
    }

    /// The scratch buffer never crosses queues. Finish the preceding
    /// frame's reads before the next skin dispatch writes into it.
    pub(in crate::bodies) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        parity: usize,
    ) {
        let jobs = &self.slots[parity].jobs;
        if jobs.is_empty() {
            return;
        }
        unsafe {
            let compute = vk::PipelineStageFlags2::COMPUTE_SHADER;
            let readers = compute | vk::PipelineStageFlags2::FRAGMENT_SHADER;
            let read = vk::AccessFlags2::SHADER_STORAGE_READ;
            let write = vk::AccessFlags2::SHADER_STORAGE_WRITE;
            let sync = |from, src, to, dst| {
                let barrier = vk::MemoryBarrier2::default()
                    .src_stage_mask(from)
                    .src_access_mask(src)
                    .dst_stage_mask(to)
                    .dst_access_mask(dst);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&barrier)),
                );
            };
            sync(readers, read | write, compute, write);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.refit);
            let last = jobs.iter().map(|j| j.push[8] / 8).max().unwrap();
            for pass in std::iter::once(0).chain((0..=last).map(|i| 1 + i * 8)) {
                if pass > 0 {
                    sync(compute, write, compute, read | write);
                }
                for job in jobs {
                    let mut push = job.push;
                    push[9] = pass;
                    let items = if pass == 0 {
                        push[2]
                    } else if pass <= push[8] + 1 {
                        1u32 << (push[8] + 1 - pass)
                    } else {
                        continue;
                    };
                    d.cmd_push_constants(cb, layout, STAGES, 0, bytemuck::bytes_of(&push));
                    d.cmd_dispatch(cb, items.div_ceil(GROUP), job.actors, 1);
                }
            }
            sync(compute, write, readers, read);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Affine3A, Quat};

    fn strip(n: u32) -> Geometry {
        let mut geometry = Geometry {
            joints: 3,
            ..Default::default()
        };
        for i in 0..n {
            for k in 0..3 {
                geometry.vertices.push(Vertex {
                    position: [i as f32, (k == 1) as u8 as f32, (k == 2) as u8 as f32],
                    albedo: [1.; 3],
                    weights: [0.25, 0.75, 0., 0.],
                    joints: [0, 2, 0, 0],
                });
                geometry.indices.push((n - 1 - i) * 3 + k);
            }
        }
        geometry
    }

    #[test]
    fn tree_keeps_every_winding_and_matches_gpu_leaf_ranges() {
        assert_eq!(size_of::<Vertex>(), 12 * 4);
        assert_eq!(size_of::<super::super::super::bounds::Node>(), RECORD);
        for n in [1, 2, 7, 8, 9, 16, 17, 23, 31, 65, 1024, 1025, 1540, 4097] {
            let mesh = strip(n);
            let shape = Shape::new(&mesh, 0, 0).unwrap();
            let sorted = shape.sorted(&mesh);
            let leaves = 1 << shape.level;
            let (per, rem) = (n / leaves, n % leaves);
            for i in 0..leaves {
                let start = i * per + i.min(rem);
                let count = per + u32::from(i < rem);
                assert!((1..=LEAF).contains(&count));
                let mut ids = sorted[start as usize..(start + count) as usize].to_vec();
                ids.sort_unstable();
                for (j, tri) in (start..start + count).zip(ids) {
                    assert_eq!(tri, [3 * j, 3 * j + 1, 3 * j + 2]);
                }
            }
            assert_eq!(shape.stride, n * 3 + 2 * (2 * leaves - 1));
        }
    }

    #[test]
    fn blended_vertices_stay_inside_actor_when_joint_axes_flip_and_scale() {
        let mesh = strip(81);
        let shape = Shape::new(&mesh, 0, 0).unwrap();
        assert_eq!(shape.envelopes.len(), 2);
        for i in 0..32 {
            let a = (i as f32) * 0.3;
            let t = Vec3::new(-2., 1., -17.3);
            let palette = [
                Affine3A::from_scale_rotation_translation(
                    Vec3::new(-2., 0.5, 3.),
                    Quat::from_rotation_z(a),
                    t,
                ),
                Affine3A::from_translation(Vec3::splat(-1e6)),
                Affine3A::from_scale_rotation_translation(
                    Vec3::splat(0.6),
                    Quat::from_rotation_y(a),
                    -t,
                ),
            ]
            .map(Joint::from);
            let (lo, hi) = shape.bounds(&palette).unwrap();
            assert!(lo.min_element() > -200. && hi.max_element() < 200.);
            for v in &mesh.vertices {
                let p = v.skinned(&palette);
                assert!(p.cmpge(lo).all() && p.cmple(hi).all());
            }
        }
    }
}
