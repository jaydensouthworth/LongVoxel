use super::*;
use voxel_sim::voxels::WorldVoxels;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    pub tick: u64,
    pub action: WorldAction,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum WorldAction {
    Dig {
        lo: [i64; 3],
        hi: [i64; 3],
    },
    Fill {
        lo: [i64; 3],
        hi: [i64; 3],
        material: String,
    },
    Travel {
        eye_m: [f64; 3],
    },
    Inspect {
        cell: [i64; 3],
    },
}

impl WorldAction {
    pub(super) fn validate(&self, scene: &Scene) -> Result<()> {
        match self {
            Self::Dig { lo, hi } | Self::Fill { lo, hi, .. } => {
                let mut n = 1i128;
                for i in 0..3 {
                    let width = i128::from(hi[i]) - i128::from(lo[i]);
                    ensure!(
                        lo[i] >= -(1i64 << 52)
                            && hi[i] <= (1i64 << 52)
                            && width > 0
                            && width <= 65536,
                        "invalid voxel action box"
                    );
                    n *= width;
                }
                ensure!(
                    n <= 65536,
                    "a walking voxel action covers at most 65536 cells"
                );
                if let Self::Fill { material, .. } = self {
                    ensure!(
                        scene.materials().id(material).is_some(),
                        "unknown fill material {material:?}"
                    );
                }
            }
            Self::Travel { eye_m } => ensure!(
                eye_m
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= (1u64 << 46) as f64),
                "invalid travel destination"
            ),
            Self::Inspect { cell } => ensure!(
                cell.iter().all(|v| v.unsigned_abs() <= (1u64 << 52)),
                "invalid inspection coordinate"
            ),
        }
        Ok(())
    }

    pub(super) fn apply(
        &self,
        scene: &Scene,
        player: &mut Character,
        collision: &mut WorldVoxels,
    ) -> Result<()> {
        self.validate(scene)?;
        match self {
            Self::Dig { lo, hi } | Self::Fill { lo, hi, .. } => {
                let material = match self {
                    Self::Fill { material, .. } => scene.materials().id(material).unwrap(),
                    _ => 0,
                };
                let source = scene.voxels()?;
                source.edit(|edits| {
                    for z in lo[2]..hi[2] {
                        for y in lo[1]..hi[1] {
                            for x in lo[0]..hi[0] {
                                edits.set([x, y, z], material);
                            }
                        }
                    }
                });
                scene.edit_storage_status()?;
                let last = hi.map(|c| c - 1);
                collision.forget(*lo, last);
                scene.voxels_changed(*lo, last);
            }
            Self::Travel { eye_m } => {
                let eye_offset = player.eye() - player.centre_m;
                player.centre_m = DVec3::from(*eye_m) - eye_offset;
                player.vertical_speed = 0.;
                player.grounded = false;
            }
            Self::Inspect { cell } => {
                let source = scene.voxels()?;
                let value = source.voxel(*cell);
                scene.edit_storage_status()?;
                let r = source.read(|l| l.residency());
                println!("Game voxel {cell:?} = {} ({value}), file {} bytes, read {} bytes, {} page loads", scene.materials().name(value), r.file_bytes, r.payload_read_bytes, r.page_loads);
            }
        }
        Ok(())
    }
}
