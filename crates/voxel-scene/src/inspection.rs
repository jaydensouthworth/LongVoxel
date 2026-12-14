//! Optional hints for inspecting a game's components. They never determine
//! whether a scene can load. The normal component reader still checks edits.
mod options;
use crate::{Fields, Id, Kind, Registry, Scene};

/// An add-component action can have a required asset. A game may set this
/// on its Kind alongside the ordinary Part reader and field hints.
#[derive(Clone, Copy)]
pub struct ComponentAsset {
    pub kind: &'static str,
    pub build: fn(&Scene, Id, &str) -> anyhow::Result<Fields>,
}

/// Read-only context for a dynamic property menu. Only instantiate the
/// choices after the user opens a menu. A tool without a live renderer
/// can pass None for meshes.
#[derive(Clone, Copy)]
pub struct Inspection<'a> {
    pub scene: &'a Scene,
    pub entity: Id,
    pub meshes: Option<&'a crate::mesh::Meshes>,
}

#[derive(Clone, Copy, Debug)]
pub enum FieldHint {
    /// Linear RGB, optionally with an explicit absence (e.g. sky).
    Color,
    OptionalColor,
    /// A numeric field, with an increment and inclusive limits for
    /// dragging and nudging. Choose integral intervals for integer fields.
    Number {
        unit: &'static str,
        step: f64,
        min: f64,
        max: f64,
    },
    /// A string containing the name of a definition of this kind.
    Definition(&'static str),
    /// RON literals, for example the unit variants of an enum.
    Choices(&'static [&'static str]),
    /// Legal RON values derived from this component or its neighbors.
    Options(fn(Inspection<'_>) -> anyhow::Result<Vec<String>>),
    /// A fixed tuple or array of two to four numeric components.
    Vector {
        axes: &'static [&'static str],
        unit: &'static str,
        step: f64,
        min: f64,
        max: f64,
    },
}

impl Kind {
    /// Unlisted fields remain editable using the ordinary field reader.
    pub fn control(&self, field: &str) -> Option<FieldHint> {
        self.controls
            .iter()
            .find(|(key, _)| *key == field)
            .map(|(_, hint)| *hint)
    }
}

const fn number(unit: &'static str, step: f64, min: f64, max: f64) -> FieldHint {
    FieldHint::Number {
        unit,
        step,
        min,
        max,
    }
}
const MAX: f64 = f32::MAX as f64;
const GAIN: FieldHint = number("", 0.1, 0., MAX);
const DISTANCE: FieldHint = number("m", 0.25, 0., MAX);
const TIME: FieldHint = number("s", 0.01, -MAX, MAX);
const SPEED: FieldHint = number("x", 0.05, -MAX, MAX);

pub(crate) fn register(reg: &mut Registry) {
    use FieldHint::*;
    options::register(reg);
    reg.part_kind_mut("Wind").unwrap().controls = const {
        &[
            (
                "direction",
                Vector {
                    axes: &["X", "Z"],
                    unit: "",
                    step: 0.05,
                    min: -MAX,
                    max: MAX,
                },
            ),
            ("strength", GAIN),
            ("gust_m", DISTANCE),
            ("speed_m_s", number("m/s", 0.1, -MAX, MAX)),
            ("reach_m", DISTANCE),
        ]
    };
    reg.part_kind_mut("Cloud").unwrap().controls = const {
        &[
            ("radius_m", DISTANCE),
            ("height_m", DISTANCE),
            ("color", Color),
            ("cell_m", number("m", 0.0625, 0.001, MAX)),
            ("sun_through", number("", 0.01, 0., 1.)),
            ("veil_per_m", number("/m", 0.001, 0., MAX)),
            ("seed", number("", 1., 0., u32::MAX as f64)),
        ]
    };
    reg.part_kind_mut("Light").unwrap().controls = const {
        &[
            ("color", Color),
            ("intensity", GAIN),
            ("radius_m", number("m", 0.25, 0.001, MAX)),
        ]
    };
    reg.part_kind_mut("View").unwrap().controls = const {
        &[
            ("fov_deg", number("deg", 1., 0.1, 179.9)),
            ("exposure", GAIN),
        ]
    };
    reg.part_kind_mut("Sun").unwrap().controls = const {
        &[
            ("azimuth_deg", number("deg", 1., -MAX, MAX)),
            ("elevation_deg", number("deg", 1., -90., 90.)),
            ("radius", number("rad", 0.001, 0., MAX)),
            ("intensity", GAIN),
        ]
    };
    reg.part_kind_mut("Air").unwrap().controls = const {
        &[
            ("haze", number("/m", 0.000001, 0., MAX)),
            ("haze_height_m", number("m", 10., 0.01, MAX)),
            ("cirrus", number("", 0.05, 0., 1.)),
            ("ground_albedo", Color),
            ("sky_tint", Vector { axes: &["R","G","B"], unit: "", step: 0.025, min: 0., max: MAX }),
            ("ambient_gain", Vector { axes: &["R","G","B"], unit: "", step: 0.025, min: 0., max: MAX }),
            ("ambient", Color),
            ("backdrop", OptionalColor),
            ("stars", GAIN),
            ("star_seed", number("", 1., 0., u32::MAX as f64)),
        ]
    };
    reg.part_kind_mut("Placed").unwrap().controls = &[("model", Definition("model"))];
    reg.part_kind_mut("Emitter").unwrap().controls = const {
        &[
            ("effect", Definition("effect")),
            ("scale", GAIN),
            ("follow_m", DISTANCE),
            ("ride_m", number("m", 0.25, -MAX, MAX)),
        ]
    };
    reg.part_kind_mut("AudioEmitter").unwrap().controls = const {
        &[
            ("sound", Definition("sound")),
            ("gain", GAIN),
            ("range_m", DISTANCE),
            ("playback", Options(options::playback)),
        ]
    };
    reg.part_kind_mut("MeshActor").unwrap().controls = const {
        &[
            ("mesh", Definition("mesh")),
            ("clip", Options(options::mesh_clips)),
            ("phase_s", TIME),
            ("speed", SPEED),
        ]
    };
    reg.part_kind_mut("Animated").unwrap().controls = const {
        &[
            ("rig", Definition("rig")),
            ("clip", Options(options::voxel_clips)),
            ("phase_s", TIME),
            ("speed", SPEED),
        ]
    };
    reg.part_kind_mut("Formation").unwrap().controls = const {
        &[
            ("rig", Definition("rig")),
            ("clip", Options(options::formation_clips)),
            (
                "size",
                Vector {
                    axes: &["X", "Z"],
                    unit: "",
                    step: 1.,
                    min: 1.,
                    max: u32::MAX as f64,
                },
            ),
            (
                "spacing_m",
                Vector {
                    axes: &["X", "Z"],
                    unit: "m",
                    step: 0.125,
                    min: 0.01,
                    max: MAX,
                },
            ),
            ("team", number("", 1., 0., u32::MAX as f64)),
            ("speed_mps", number("m/s", 0.1, 0., MAX)),
            ("stride_m", number("m", 0.01, 0.01, MAX)),
            ("roam_m", number("m", 4., 0., MAX)),
        ]
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn core_hints_are_attached_to_real_fields_and_kinds() {
        let reg = Registry::core();
        for kind in reg.part_kinds() {
            if let Some(b) = kind.from_asset {
                assert!(reg.def_kind(b.kind).is_some());
            }
            for &(field, control) in kind.controls {
                assert!(kind.fields().contains(&field), "{}.{}", kind.name, field);
                match control {
                    FieldHint::Number { min, max, step, .. } => assert!(max > min && step > 0.),
                    FieldHint::Vector {
                        axes,
                        step,
                        min,
                        max,
                        ..
                    } => assert!((2..=4).contains(&axes.len()) && step > 0. && max > min),
                    FieldHint::Definition(def) => assert!(reg.def_kind(def).is_some()),
                    _ => {}
                }
            }
        }
    }
}
