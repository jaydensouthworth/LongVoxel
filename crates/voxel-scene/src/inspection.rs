//! Optional hints for inspecting a game's components. They never determine
//! whether a scene can load. The normal component reader still checks edits.
use crate::{Kind, Registry};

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
            ("playback", Choices(&["Once", "Loop", "Manual"])),
        ]
    };
    reg.part_kind_mut("MeshActor").unwrap().controls = const {
        &[
            ("mesh", Definition("mesh")),
            ("phase_s", TIME),
            ("speed", SPEED),
        ]
    };
    reg.part_kind_mut("Animated").unwrap().controls = const {
        &[
            ("rig", Definition("rig")),
            ("phase_s", TIME),
            ("speed", SPEED),
        ]
    };
    reg.part_kind_mut("Formation").unwrap().controls = const {
        &[
            ("rig", Definition("rig")),
            ("speed_mps", number("m/s", 0.1, 0., MAX)),
            ("stride_m", number("m", 0.01, 0.01, MAX)),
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
            for &(field, control) in kind.controls {
                assert!(kind.fields().contains(&field), "{}.{}", kind.name, field);
                match control {
                    FieldHint::Number { min, max, step, .. } => assert!(max > min && step > 0.),
                    FieldHint::Definition(def) => assert!(reg.def_kind(def).is_some()),
                    _ => {}
                }
            }
        }
    }
}
