//! Editable placement state retained by the scene's voxel source handles.
use crate::kinds::{LayerDef, LayerIs, ModelRef, Placed, PlacementBy};
use crate::registry::{Build, Part, Registry};
use crate::Stage;
use anyhow::{ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use voxel_ecs::id::Id;
use voxel_engine::place::{AxisRotation, Composed, ListLayer, Placement, VoxelBox, VoxelModel};
use voxel_engine::source::VoxelSource;

type Source = Arc<dyn VoxelSource + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHit {
    pub id: Id,
    pub layer: String,
    pub model: String,
    pub corner: [i64; 3],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Asset {
    name: Arc<str>,
    from: Arc<str>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Turn {
    Axis(AxisRotation),
    Free { quat: [u32; 4], phase: [u64; 3] },
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Variant {
    asset: Asset,
    turn: Turn,
    scale: u32,
}

#[derive(Clone, PartialEq, Eq)]
struct Instance {
    layer: usize,
    variant: Variant,
    corner: [i64; 3],
    bounds: VoxelBox,
}

#[derive(Default, Clone)]
struct Assets {
    original: HashMap<Asset, Arc<VoxelModel>>,
    turned: HashMap<Variant, Arc<VoxelModel>>,
}

pub(crate) struct Plan {
    assets: Assets,
    instances: BTreeMap<u64, Instance>,
}

/// A procedure-only stack can retain an empty Hand without adding a source
/// wrapper. On a mixed stack each list lies in the same order as its scene row.
pub(crate) struct Hand {
    pub layers: Vec<(String, Arc<ListLayer>)>,
    assets: Assets,
    slots: HashMap<(usize, Variant), u32>,
    instances: BTreeMap<u64, Instance>,
}

impl Hand {
    pub fn new(
        stage: &Stage,
        terrain: Source,
        procedural: Source,
        rules: Option<&Composed>,
        block: i64,
        seed: u64,
    ) -> Result<(Self, Source)> {
        let mut hand =
            Self { layers: vec![], assets: Default::default(), slots: Default::default(), instances: Default::default() };
        let rows = stage.defs_of::<LayerDef>()?;
        let Some(first) = rows.iter().position(|(_, l)| matches!(l.is, LayerIs::Placed { by: PlacementBy::List, .. })) else {
            return Ok((hand, procedural));
        };
        let interleaved = rows[first..].iter().any(|(_, l)| matches!(l.is, LayerIs::Placed { by: PlacementBy::Rule { .. }, .. }));
        let mut live = if interleaved { terrain } else { procedural };
        let mut rule = 0;
        for (name, layer) in rows {
            match layer.is {
                LayerIs::Placed { by: PlacementBy::Rule { .. }, .. } if interleaved => {
                    live = Arc::new(rules.context("missing procedural composition")?.layer_on(rule, live));
                    rule += 1;
                }
                LayerIs::Placed { by: PlacementBy::List, models } => {
                    ensure!(models.is_empty(), "list layer {name:?} gets its models from Placed entities");
                    let list = Arc::new(ListLayer::new(live, block, seed));
                    live = list.clone();
                    hand.layers.push((name.into(), list));
                }
                _ => {}
            }
        }
        Ok((hand, live))
    }

    pub fn boxes(&self) -> impl Iterator<Item = VoxelBox> + '_ {
        self.instances.values().map(|row| row.bounds)
    }

    pub fn populated(&self) -> bool {
        !self.instances.is_empty()
    }

    /// Resolve and validate the entire next state before touching any source.
    pub fn prepare(&self, stage: &Stage, reg: &Registry, build: &Build, voxel_m: f64) -> Result<Plan> {
        let mut assets = self.assets.clone();
        let mut instances = BTreeMap::new();
        let mut named = HashMap::new();
        for (row, entity) in stage.entities.iter().enumerate() {
            if !stage.in_use[row] {
                continue;
            }
            let Some(fields) = entity.parts.get(Placed::NAME) else { continue };
            let part: Placed = fields.to()?;
            let layer = self
                .layers
                .iter()
                .position(|(name, _)| *name == part.layer)
                .with_context(|| format!("Placed {:?} names missing list layer {:?}", entity.id.0, part.layer))?;
            let pose = stage.placed(row);
            let anchor = pose.at.map(|m| m / voxel_m);
            ensure!(
                anchor.iter().all(|v| v.is_finite())
                    && pose.rot.is_finite()
                    && pose.rot.length_squared() > 0.
                    && pose.scale.is_finite()
                    && pose.scale > 0.,
                "invalid transform on Placed {:?}",
                entity.id.0
            );
            let mut q = pose.rot.normalize();
            if q.w < 0. {
                q = -q;
            }
            let phase = anchor.map(|v| v.rem_euclid(1.) % 1.);
            let turn = AxisRotation::from_quat(q)
                .map(Turn::Axis)
                .unwrap_or_else(|| Turn::Free { quat: q.to_array().map(f32::to_bits), phase: phase.map(f64::to_bits) });
            let asset = match named.get(&part.model) {
                Some(key) => key,
                None => {
                    let (from, member) = model_member(stage, &part.model)?;
                    let key = Asset { name: Arc::from(part.model.as_str()), from: Arc::from(ron::to_string(&from)?) };
                    if !assets.original.contains_key(&key) {
                        let mut set = from.resolve(reg, build)?;
                        let index = match member {
                            Some(member) => set
                                .iter()
                                .position(|(n, _)| n == member)
                                .with_context(|| format!("model set does not contain {:?}", part.model))?,
                            None => {
                                ensure!(
                                    set.len() == 1,
                                    "Placed model {:?} is a set of {} models; name a member",
                                    part.model,
                                    set.len()
                                );
                                0
                            }
                        };
                        let base = VoxelModel::bake(set.swap_remove(index).1.as_ref(), build.block)?;
                        assets.original.insert(key.clone(), Arc::new(base));
                    }
                    named.entry(part.model).or_insert(key)
                }
            };
            let variant = Variant { asset: asset.clone(), turn, scale: pose.scale.to_bits() };
            let model = match assets.turned.get(&variant) {
                Some(model) => model,
                None => {
                    let base = &assets.original[asset];
                    let model = if variant.turn == Turn::Axis(AxisRotation::IDENTITY) && pose.scale == 1. {
                        base.clone()
                    } else {
                        Arc::new(base.transformed(q, pose.scale, phase)?)
                    };
                    assets.turned.entry(variant.clone()).or_insert(model)
                }
            };
            let grid = model.grid();
            let at = [0, 1, 2].map(|a| (anchor[a] - grid.pivot[a]).round());
            ensure!(
                at.iter().all(|v| *v >= i64::MIN as f64 && *v < -(i64::MIN as f64)),
                "Placed {:?} exceeds voxel coordinates",
                entity.id.0
            );
            let corner = at.map(|v| v as i64);
            let mut hi = corner;
            for (a, n) in hi.iter_mut().zip(grid.size) {
                *a = a.checked_add(i64::from(n)).context("placed model exceeds voxel coordinates")? - 1;
            }
            instances.insert(stage.id(row).0, Instance { layer, variant, corner, bounds: VoxelBox { lo: corner, hi } });
        }
        Ok(Plan { assets, instances })
    }

    /// The plan has already checked slots, coordinates, model blocks, and IDs.
    pub fn publish(&mut self, plan: Plan) -> Vec<VoxelBox> {
        let mut changed = vec![];
        for (&id, before) in &self.instances {
            if plan.instances.get(&id).is_none_or(|next| before.layer != next.layer) {
                changed.push(self.layers[before.layer].1.remove(id).expect("existing list entity"));
            }
        }
        for (&id, next) in &plan.instances {
            let before = self.instances.get(&id);
            if Some(next) == before {
                continue;
            }
            let list = &self.layers[next.layer].1;
            let key = (next.layer, next.variant.clone());
            let slot = *self
                .slots
                .entry(key)
                .or_insert_with(|| list.add_model(plan.assets.turned[&next.variant].clone()).expect("validated grid"));
            let placement = Placement { model: slot, origin: next.corner };
            if before.is_some_and(|old| old.layer == next.layer) {
                let (old, new) = list.move_to(id, placement).expect("validated placement");
                changed.extend([old, new]);
            } else {
                changed.push(list.insert(id, placement).expect("validated new placement"));
            }
        }
        self.assets = plan.assets;
        self.instances = plan.instances;
        changed
    }

    pub fn pick(&self, voxel: [i64; 3]) -> Option<PlacedHit> {
        self.layers.iter().rev().find_map(|(name, layer)| {
            let (id, _) = layer.entity_at(voxel)?;
            let item = self.instances.get(&id)?;
            Some(PlacedHit { id: Id(id), model: item.variant.asset.name.to_string(), layer: name.clone(), corner: item.corner })
        })
    }
}

/// Validate authored references on scene open, before any generator runs.
pub(crate) fn validate(stage: &Stage, registry: &Registry) -> Result<BTreeSet<Id>> {
    let layers: BTreeSet<_> = stage
        .defs_of::<LayerDef>()?
        .into_iter()
        .filter_map(|(name, row)| matches!(row.is, LayerIs::Placed { by: PlacementBy::List, .. }).then_some(name))
        .collect();
    let mut touched = BTreeSet::new();
    let mut checked_models = BTreeSet::new();
    for (row, entity) in stage.entities.iter().enumerate() {
        if !stage.in_use[row] {
            continue;
        }
        let Some(fields) = entity.parts.get(Placed::NAME) else { continue };
        let part: Placed = fields.to()?;
        ensure!(layers.contains(part.layer.as_str()), "Placed {:?} names missing list layer {:?}", entity.id.0, part.layer);
        let pose = stage.placed(row);
        ensure!(
            pose.at.iter().all(|v| v.is_finite())
                && pose.rot.is_finite()
                && pose.rot.length_squared() > 0.
                && pose.scale > 0.
                && pose.scale.is_finite(),
            "invalid transform on Placed {:?}",
            entity.id.0
        );
        if checked_models.insert(part.model.clone()) {
            let (from, _) = model_member(stage, &part.model)?;
            match from {
                ModelRef::Made { by, .. } => {
                    ensure!(registry.model_makers.contains_key(by.as_str()), "unregistered model maker {by:?}")
                }
                ModelRef::File(path) => ensure!(path.is_file(), "missing model file {}", path.display()),
            }
        }
        let mut node = Some(row);
        while let Some(row) = node {
            if !touched.insert(stage.id(row)) {
                break;
            }
            node = stage.parents[row];
        }
    }
    Ok(touched)
}

fn model_member<'a>(stage: &Stage, name: &'a str) -> Result<(ModelRef, Option<&'a str>)> {
    let table = stage.defs.get("model").context("scene has no models")?;
    if table.get(name).is_some() {
        return Ok((stage.model_ref(name)?, None));
    }
    for (split, _) in name.rmatch_indices('/') {
        if table.get(&name[..split]).is_some() {
            return Ok((stage.model_ref(&name[..split])?, Some(&name[split + 1..])));
        }
    }
    anyhow::bail!("missing Placed model {name:?}")
}
