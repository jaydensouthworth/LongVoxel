//! Placement lives in double precision up to the instance transform.
//! The oriented bound and committed transform share the same support plane.
use super::{Bounds, Palette, Preview};
use glam::{DMat3, DVec3, EulerRot, Quat};
use voxel_engine::{ray::VoxelHit, source::PrefabGrid};
use voxel_scene::{kinds::Rot, SelectionTransform};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::viewer::editor) enum Snap {
    Free,
    #[default]
    Voxel,
    Metre,
}

#[derive(Clone, Copy)]
pub(in crate::viewer::editor) struct Placement {
    pub angles: [f32; 3],
    pub scale: f32,
    pub lift: f64,
    pub snap: Snap,
    pub repeat: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            angles: [0.; 3],
            scale: 1.,
            lift: 0.,
            snap: Snap::default(),
            repeat: false,
        }
    }
}

pub(in crate::viewer::editor) fn rotation([yaw, pitch, roll]: [f32; 3]) -> Rot {
    if roll == 0. {
        if pitch == 0. {
            if yaw == 0. {
                Rot::None
            } else {
                Rot::Yaw(yaw)
            }
        } else {
            Rot::YawPitch(yaw, pitch)
        }
    } else {
        let q = Quat::from_euler(
            EulerRot::YZX,
            -yaw.to_radians(),
            pitch.to_radians(),
            roll.to_radians(),
        );
        Rot::Quat(q.x, q.y, q.z, q.w)
    }
}

impl Placement {
    pub(super) fn on_surface(
        self,
        grid: PrefabGrid,
        voxel: f64,
        position: DVec3,
        dir: DVec3,
        hit: VoxelHit<()>,
    ) -> Option<Preview> {
        let lo = -DVec3::from(grid.pivot) * voxel;
        let size = DVec3::from_array(grid.size.map(f64::from)) * voxel;
        self.on_box(
            Bounds {
                lo: lo.to_array(),
                hi: (lo + size).to_array(),
            },
            voxel,
            position,
            dir,
            hit,
        )
    }

    pub(super) fn on_box(
        self,
        bounds: Bounds,
        voxel: f64,
        position: DVec3,
        dir: DVec3,
        hit: VoxelHit<()>,
    ) -> Option<Preview> {
        let axis = super::super::brush::entry_face(hit.entry_normal, dir)?;
        let point = position / voxel;
        let low = DVec3::from(bounds.lo) / voxel;
        let size = DVec3::from(bounds.hi) / voxel - low;
        let q = rotation(self.angles).quat().as_dquat().normalize();
        let scale = f64::from(self.scale);
        let half = DMat3::from_quat(q).abs() * (size * (0.5 * scale));
        let spacing = match self.snap {
            Snap::Free => None,
            Snap::Voxel => Some(1.),
            Snap::Metre => Some(voxel.recip()),
        };
        let mut center = if let Some(step) = spacing {
            // Snap the low edge, not the pivot. Adjacent pieces then agree
            // even when their dimensions or pivot offsets differ.
            ((point - half) / step + DVec3::splat(0.5)).floor() * step + half
        } else {
            point
        };
        let sign = f64::from(hit.entry_normal[axis]);
        center[axis] =
            hit.voxel[axis] as f64 + sign.max(0.) + sign * (half[axis] + self.lift / voxel);
        let at = (center - q * ((size * 0.5 + low) * scale)) * voxel;
        Some(Preview {
            at,
            bounds: Bounds {
                lo: ((center - half) * voxel).into(),
                hi: ((center + half) * voxel).into(),
            },
        })
    }
}

impl Palette {
    pub(in crate::viewer::editor) fn placing(&self) -> bool {
        self.import.is_none()
            && (self.chosen.is_some() || self.media.is_some() || self.rig.is_some())
    }
    pub(in crate::viewer::editor) fn model(&self) -> Option<(&str, PrefabGrid)> {
        if let Some(rig) = self.rig.as_ref() {
            return Some((rig.name(), rig.preview.grid()));
        }
        self.chosen
            .as_ref()
            .map(|(name, grid)| (name.as_str(), *grid))
    }
    pub(in crate::viewer::editor) fn linked(&self) -> bool {
        self.template
    }
    pub(in crate::viewer::editor) fn layer(&self) -> Option<&str> {
        self.layers.get(self.layer).map(String::as_str)
    }
    pub(in crate::viewer::editor) fn cycle_layer(&mut self, by: isize) {
        if let Some(media) = &mut self.media {
            media.cycle(by);
        } else if !self.layers.is_empty() {
            self.layer = (self.layer as isize + by).rem_euclid(self.layers.len() as isize) as usize;
        }
    }
    pub(in crate::viewer::editor) fn oriented_box(
        &self,
        voxel: f64,
    ) -> Option<(Bounds, SelectionTransform)> {
        let bounds = if let Some(media) = self.media.as_ref() {
            media.bounds
        } else {
            let (_, grid) = self.model()?;
            let lo = -DVec3::from(grid.pivot) * voxel;
            let size = DVec3::from_array(grid.size.map(f64::from)) * voxel;
            Bounds {
                lo: lo.into(),
                hi: (lo + size).into(),
            }
        };
        Some((
            bounds,
            SelectionTransform {
                rotation: rotation(self.placement.angles)
                    .quat()
                    .as_dquat()
                    .normalize(),
                scale: f64::from(self.placement.scale),
                translation: self.preview?.at,
                pivot: DVec3::ZERO,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn support_stays_on_the_hit_face_at_an_angle_with_an_offset_pivot() {
        let grid = PrefabGrid {
            size: [6, 15, 41],
            block: 16,
            pivot: [-3., 4.25, 16.5],
        };
        let voxel = 0.0625;
        for snap in [Snap::Free, Snap::Voxel, Snap::Metre] {
            let placement = Placement {
                angles: [17., 31.5, 7.],
                scale: 1.625,
                lift: 0.375,
                snap,
                repeat: true,
            };
            let q = rotation(placement.angles).quat().as_dquat().normalize();
            for axis in 0..3 {
                for sign in [-1_i8, 1] {
                    let cell = [32_000_007, -417, -32_000_005];
                    let mut normal = [0; 3];
                    normal[axis] = sign;
                    let n = DVec3::from(normal.map(f64::from));
                    let mut point = DVec3::from(cell.map(|c| c as f64)) + DVec3::splat(0.27);
                    point[axis] = cell[axis] as f64 + if sign > 0 { 1. } else { 0. };
                    point *= voxel;
                    let hit = VoxelHit {
                        voxel: cell,
                        entry_normal: normal,
                        distance_m: 1.,
                        exit_m: 2.,
                        value: (),
                    };
                    let p = placement.on_surface(grid, voxel, point, -n, hit).unwrap();
                    let mut distance = f64::INFINITY;
                    for i in 0..8 {
                        let v = DVec3::from_array([0, 1, 2].map(|a| {
                            if i & (1 << a) == 0 {
                                0.
                            } else {
                                f64::from(grid.size[a])
                            }
                        }));
                        let corner = p.at
                            + q * ((v - DVec3::from(grid.pivot))
                                * voxel
                                * f64::from(placement.scale));
                        distance = distance.min(n.dot(corner - point));
                    }
                    assert!((distance - placement.lift).abs() < 1e-8);
                    for a in 0..3 {
                        if a == axis {
                            continue;
                        }
                        let error = match snap {
                            Snap::Free => (p.bounds.lo[a] + p.bounds.hi[a]) * 0.5 - point[a],
                            Snap::Voxel => {
                                p.bounds.lo[a] / voxel - (p.bounds.lo[a] / voxel).round()
                            }
                            Snap::Metre => p.bounds.lo[a] - p.bounds.lo[a].round(),
                        };
                        assert!(error.abs() < 1e-8);
                    }
                }
            }
        }
    }
}

impl super::Editor {
    /// Bake only after the first surface hit. Very large or logic-only
    /// prefabs retain their oriented outline without reserving a volume.
    pub(in crate::viewer) fn placement_ghost(
        &mut self,
        scene: &super::Scene,
        eye: DVec3,
    ) -> Option<voxel_engine::ghost::Instance<'_>> {
        use voxel_engine::ghost::{Volume, PREVIEW_LIMIT};
        if let Some(b)=&self.brush{
            return b.region_ghost(scene,eye);
        }
        let p = self.palette.as_mut().filter(|p| p.placing())?;
        let at = p.preview?.at;
        let rev = scene.inspection_revision();
        if p.ghost.as_ref().is_none_or(|(r, _)| *r != rev) {
            let (name, grid) = p.model()?;
            let len = grid
                .size
                .into_iter()
                .try_fold(1usize, |a, n| a.checked_mul(n as usize))?;
            let volume = if let Some(rig) = p.rig.as_ref() {
                Volume::new(&rig.preview, |id| scene.materials().albedo(id))
            } else if len <= PREVIEW_LIMIT && grid.size.into_iter().all(|n| n <= 2048) {
                let model = if p.linked() {
                    scene.bake_template(name, PREVIEW_LIMIT).ok().flatten()
                } else {
                    scene.bake_model(name).ok()
                };
                model.and_then(|model| Volume::new(&model, |id| scene.materials().albedo(id)))
            } else {
                None
            };
            p.ghost = Some((rev, volume));
        }
        let q = rotation(p.placement.angles).quat().as_dquat();
        let unit = scene.frame().voxel_m * f64::from(p.placement.scale);
        p.ghost.as_ref()?.1.as_ref()?.at(eye, at, q, unit)
    }
}
