//! The parts of an authored scene entity that live in the simulation.

use crate::{Class, Cost, Home, IdText, Part, RefTo, Registry};
use serde::{Deserialize, Serialize};
pub use voxel_sim::joints::JointKind as Link;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// Name of a body definition.
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Motion {
    /// Linear velocity in metres per second and angular velocity in radians per second.
    pub vel: [f32; 3],
    pub spin: [f32; 3],
    pub asleep: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Joint {
    pub kind: Link,
    pub a: IdText,
    #[serde(default)]
    pub b: Option<IdText>,
    /// Local to each rigid body's centre of mass, or world metres for an absent B.
    #[serde(default)]
    pub on_a: [f32; 3],
    #[serde(default)]
    pub on_b: [f64; 3],
    #[serde(default = "up")]
    pub axis: [f32; 3],
    #[serde(default)]
    pub breaks_at: f32,
    #[serde(default)]
    pub collide: bool,
    #[serde(default)]
    pub limits: Option<(f32, f32)>,
    #[serde(default)]
    pub motor: Option<(f32, f32)>,
}

fn up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Make {
    /// Tile counts along local X and Z. Held points are grid vertices.
    Cloth {
        tiles: [usize; 2],
        #[serde(default)]
        held: Vec<[usize; 2]>,
    },
    Lump {
        blocks: [usize; 3],
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Soft {
    pub kind: String,
    pub make: Make,
    /// Optional saved point positions in world metres, in solver order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spring {
    pub m3_s: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GasSource {
    pub gas: String,
    pub m3_s: f32,
    pub radius_m: f32,
    #[serde(default)]
    pub heat: f32,
}

macro_rules! part {
    ($t:ident) => {
        impl Part for $t {
            const NAME: &'static str = stringify!($t);
        }
    };
}
part!(Body);
impl Part for Motion {
    const NAME: &'static str = "Motion";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}
part!(Joint);
part!(Soft);
part!(Spring);
part!(GasSource);

pub fn register(reg: &mut Registry) {
    fn part<T: Part>(reg: &mut Registry) -> &mut crate::Kind {
        let kind = reg.part::<T>();
        kind.home = Home::Sim;
        kind.cost = Cost::Sim;
        kind
    }
    part::<Body>(reg).refs = Some(|f, say| {
        if let Ok(body) = f.to::<Body>() {
            say(RefTo::Def { kind: "body", name: &body.kind });
        }
    });
    part::<Motion>(reg).class = Class::Saved;
    part::<Soft>(reg).refs = Some(|f, say| {
        if let Ok(soft) = f.to::<Soft>() {
            say(RefTo::Def { kind: "soft", name: &soft.kind });
        }
    });
    let joint = part::<Joint>(reg);
    joint.refs = Some(|f, say| {
        if let Ok(joint) = f.to::<Joint>() {
            say(RefTo::Entity(&joint.a.0));
            if let Some(b) = &joint.b {
                say(RefTo::Entity(&b.0));
            }
        }
    });
    joint.remap_entities = Some(|fields, ids| {
        let joint = fields.to::<Joint>()?;
        if let Some(id) = ids.get(&joint.a) {
            fields.set("a", crate::file::raw_of(id)?);
        }
        if let Some(id) = joint.b.as_ref().and_then(|b| ids.get(b)) {
            fields.set("b", crate::file::raw_of(&Some(id))?);
        }
        Ok(())
    });
    part::<Spring>(reg);
    part::<GasSource>(reg).refs = Some(|f, say| {
        if let Ok(source) = f.to::<GasSource>() {
            say(RefTo::Def { kind: "gas", name: &source.gas });
        }
    });
}
