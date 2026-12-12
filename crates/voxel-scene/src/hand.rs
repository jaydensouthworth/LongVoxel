//! Editable placement state retained by the scene's voxel source handles.
use crate::kinds::{LayerDef, LayerIs, ModelRef, Placed, PlacementBy};
use crate::registry::{Build, Part, Registry};
use crate::{Record, Stage, WorldTransform};
use anyhow::{ensure, Context, Result};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use voxel_ecs::id::Id;
use voxel_engine::place::{AxisRotation, Composed, FarLayer, ListLayer, Placement, VoxelBox, VoxelModel};
use voxel_engine::source::VoxelSource;

mod pose;
mod targets;
pub(crate) use targets::{validate, visible, Targets};
pub use pose::{ModelPoseJob, PreparedModelPose};
pub(crate) use pose::PoseModels;

type Source = Arc<dyn VoxelSource + Send + Sync>;

/// Full composition reads the file. Incremental edits can borrow the component
/// they already decoded or the one in the live scene.
pub(crate) struct Candidate<'a> {
    pub id: Id,
    pub entity: &'a Record,
    pub pose: WorldTransform,
    pub part: Cow<'a, Placed>,
}

impl<'a> Candidate<'a> {
    fn read(stage: &'a Stage, row: usize) -> Option<Result<Self>> {
        if !stage.in_use[row] { return None; }
        let entity = &stage.entities[row];
        let fields = entity.parts.get(Placed::NAME)?;
        Some(fields.to().map(|part| Self {
            id: stage.id(row), entity, pose: stage.placed(row), part: Cow::Owned(part),
        }))
    }
}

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
    names: Option<Vec<String>>,
    assets: Assets,
    instances: BTreeMap<u64, Instance>,
    remove: Vec<u64>,
}

/// A structural transaction can be validated before the new rows exist.
/// Apply removals while their old parents are addressable and insertions
/// after the new rows have their final indices.
pub(crate) struct Delta {
    pub adding: bool,
    pub ids: Vec<Id>,
    pub plan: Option<Plan>,
}

/// List and procedural overlays in the order used to resolve ownership.
enum PickLayer {
    List(usize),
    Rule(Arc<Composed>),
}

pub(crate) struct Hand {
    pick_order: Vec<PickLayer>,
    pub layers: Vec<Arc<ListLayer>>,
    pub far_order: Vec<FarLayer>,
    names: Vec<String>,
    assets: Assets,
    // Count live variants so deleting the last instance can release its
    // source without scanning every slot in every list.
    variants: HashMap<Asset, usize>,
    prepared: PoseModels,
    slots: HashMap<(usize, Variant), u32>,
    unused_slots: Vec<Vec<u32>>,
    instances: BTreeMap<u64, Instance>,
}

/// A sole manual list over the procedural rules can bind the already-connected
/// source. Other changes to the voxel stack retain the full rebuild boundary.
pub(crate) fn toggles_first_list(old: &Stage, new: &Stage) -> bool {
    let (Some(was), Some(is)) = (old.defs.get(LayerDef::NAME), new.defs.get(LayerDef::NAME)) else { return false };
    let (small, large) = if was.len() < is.len() { (was, is) } else { (is, was) };
    if large.len() != small.len() + 1 { return false; }
    let mut found = None;
    for (name, fields) in large.iter() {
        let Ok(layer) = fields.to::<LayerDef>() else { return false };
        match layer.is {
            LayerIs::Placed { by: PlacementBy::List, models } => {
                if found.is_some() || !models.is_empty() { return false; }
                found = Some(name);
            }
            LayerIs::Placed { by: PlacementBy::Rule { .. }, .. } if found.is_some() => return false,
            _ => {}
        }
    }
    found.is_some_and(|list| small.iter().eq(large.iter().filter(|(name, _)| *name != list)))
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
        let mut hand = Self {
            pick_order: vec![],
            layers: vec![],
            far_order: vec![],
            names: vec![],
            assets: Default::default(),
            variants: Default::default(),
            prepared: Default::default(),
            slots: Default::default(),
            unused_slots: vec![],
            instances: Default::default(),
        };
        let rows = stage.defs_of::<LayerDef>()?;
        let first = rows.iter().position(|(_, l)| matches!(l.is, LayerIs::Placed { by: PlacementBy::List, .. }));
        let base_block = procedural.instance_block();
        let compatible = block >= 16 && block.count_ones() == 1 && block.trailing_zeros() % 2 == 0
            && (base_block == 0 || base_block == block);
        if first.is_none() && !compatible { return Ok((hand, procedural)); }
        ensure!(compatible, "list placement block {block} must match the base and be a power of four of at least 16 voxels");
        let Some(first) = first else {
            if let Some(rules) = rules {
                let count = rows.iter().filter(|(_, l)| matches!(l.is,
                    LayerIs::Placed { by: PlacementBy::Rule { .. }, .. })).count();
                for i in 0..count {
                    hand.far_order.extend(rules.far_layer(i)?);
                }
            }
            // Keep one live, initially unnamed list over the last procedural rule.
            // Streamers, physics readers and far projections can retain it before an editor opens.
            let list = Arc::new(ListLayer::new(procedural, block, seed));
            hand.far_order.push(FarLayer::list(list.clone()));
            hand.layers.push(list.clone());
            hand.unused_slots.push(Vec::new());
            hand.pick_order.push(PickLayer::List(0));
            return Ok((hand, list));
        };
        let interleaved = rows[first..].iter().any(|(_, l)| matches!(l.is, LayerIs::Placed { by: PlacementBy::Rule { .. }, .. }));
        let mut live = if interleaved { terrain } else { procedural };
        let mut rule = 0;
        for (name, layer) in rows {
            match layer.is {
                LayerIs::Placed { by: PlacementBy::Rule { .. }, .. } => {
                    let rules = rules.context("missing procedural composition")?;
                    hand.far_order.extend(rules.far_layer(rule)?);
                    if interleaved {
                        let placed = Arc::new(rules.layer_on(rule, live));
                        live = placed.clone();
                        hand.pick_order.push(PickLayer::Rule(placed));
                    }
                    rule += 1;
                }
                LayerIs::Placed { by: PlacementBy::List, models } => {
                    ensure!(models.is_empty(), "list layer {name:?} gets its models from Placed entities");
                    let list = Arc::new(ListLayer::new(live, block, seed));
                    hand.far_order.push(FarLayer::list(list.clone()));
                    live = list.clone();
                    hand.pick_order.push(PickLayer::List(hand.layers.len()));
                    hand.layers.push(list);
                    hand.unused_slots.push(Vec::new());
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
        self.prepare_rows(stage, reg, build, voxel_m, None)
    }

    pub fn prepare_rows(&self, stage: &Stage, reg: &Registry, build: &Build, voxel_m: f64, moved: Option<&[usize]>) -> Result<Plan> {
        let rows: Box<dyn Iterator<Item = usize> + '_> = match moved {
            Some(rows) => Box::new(rows.iter().copied()),
            None => Box::new(0..stage.entities.len()),
        };
        let names = if moved.is_none() {
            let rows = stage.defs_of::<LayerDef>()?;
            let names: Vec<_> = rows.into_iter().filter_map(|(name, l)| match l.is {
                LayerIs::Placed { by: PlacementBy::List, .. } => Some(name.to_owned()),
                _ => None,
            }).collect();
            ensure!(names.len() <= self.layers.len(), "no live source for the new placement layer");
            Some(names)
        } else { None };
        let visible = rows.filter_map(|row| Candidate::read(stage, row));
        self.prepare_instances(stage, reg, build, voxel_m, names, visible)
    }

    pub(crate) fn prepare_instances<'a>(
        &self, stage: &Stage, reg: &Registry, build: &Build, voxel_m: f64,
        names: Option<Vec<String>>, rows: impl Iterator<Item = Result<Candidate<'a>>>,
    ) -> Result<Plan> {
        let layers = names.as_deref().unwrap_or(&self.names);
        let mut assets = Assets::default();
        let mut instances = BTreeMap::new();
        let mut named = HashMap::new();
        for row in rows {
            let Candidate { id, entity, pose, part } = row?;
            if hidden_layer(stage, &part.layer) {
                continue;
            }
            let layer = layers.iter().position(|name| *name == part.layer)
                .with_context(|| format!("Placed {:?} names missing list layer {:?}", entity.id.0, part.layer))?;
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
            let asset = match named.get(&part.model) {
                Some(key) => key,
                None => {
                    let (from, member) = model_member(stage, &part.model)?;
                    let key = Asset { name: Arc::from(part.model.as_str()), from: Arc::from(ron::to_string(&from)?) };
                    if !self.assets.original.contains_key(&key) && !assets.original.contains_key(&key) {
                        let base = from.dense_member(&part.model, member, reg, build)?;
                        assets.original.insert(key.clone(), Arc::new(base));
                    }
                    named.entry(part.into_owned().model).or_insert(key)
                }
            };
            let (variant, q, phase) = Variant::at(asset, pose, anchor);
            let model = match self.assets.turned.get(&variant).or_else(|| assets.turned.get(&variant)) {
                Some(model) => model,
                None => {
                    let base = self.assets.original.get(asset).unwrap_or_else(|| &assets.original[asset]);
                    let model = if variant.turn == Turn::Axis(AxisRotation::IDENTITY) && pose.scale == 1. {
                        base.clone()
                    } else if let Some((_, model)) = self.prepared.0.get(&variant).filter(|(source, _)| Arc::ptr_eq(source, base)) {
                        model.clone()
                    } else {
                        Arc::new(base.transformed(q, pose.scale, phase)?)
                    };
                    assets.turned.entry(variant.clone()).or_insert(model)
                }
            };
            let grid = model.grid();
            let at = [0, 1, 2].map(|a| (anchor[a] - grid.pivot[a] + 0.5).floor());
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
            instances.insert(id.0, Instance { layer, variant, corner, bounds: VoxelBox { lo: corner, hi } });
        }
        Ok(Plan { names, assets, instances, remove: Vec::new() })
    }

    pub(crate) fn prepare_remove(&self, ids: &[Id]) -> Plan {
        let remove = ids.iter().map(|id| id.0).filter(|i| self.instances.contains_key(i)).collect();
        Plan { names: None, assets: Assets::default(), instances: BTreeMap::new(), remove }
    }

    /// The plan has already checked slots, coordinates, model blocks, and IDs.
    pub fn publish(&mut self, plan: Plan) -> Vec<VoxelBox> {
        let full = plan.names.is_some();
        if let Some(names) = plan.names { self.names = names; }
        let mut changed = Vec::new();
        self.assets.original.extend(plan.assets.original);
        for (variant, grid) in plan.assets.turned {
            *self.variants.entry(variant.asset.clone()).or_default() += 1;
            debug_assert!(!self.assets.turned.contains_key(&variant));
            self.assets.turned.insert(variant, grid);
        }
        let mut remove = plan.remove;
        if full {
            remove.extend(self.instances.keys().copied().filter(|id| !plan.instances.contains_key(id)));
        }
        for (&id, next) in &plan.instances {
            if self.instances.get(&id).is_some_and(|old| old.layer != next.layer) {
                remove.push(id);
            }
        }
        let mut released = HashSet::new();
        for id in remove {
            let before = self.instances.remove(&id).expect("existing list entity");
            changed.push(self.layers[before.layer].remove(id).expect("existing list entity"));
            self.release_slot(before.layer, before.variant, &mut released);
        }
        for (id, next) in plan.instances {
            let before = self.instances.get(&id);
            if Some(&next) == before { continue; }
            let list = &self.layers[next.layer];
            let key = (next.layer, next.variant.clone());
            let slot = *self.slots.entry(key).or_insert_with(|| {
                let model = self.assets.turned[&next.variant].clone();
                if let Some(free) = self.unused_slots[next.layer].pop() {
                    list.replace_unused_model(free, model).expect("unused validated model slot");
                    free
                } else {
                    list.add_model(model).expect("validated grid")
                }
            });
            let placement = Placement { model: slot, origin: next.corner };
            if let Some(before) = before {
                let (old, new) = list.move_to(id, placement).expect("validated placement");
                changed.extend([old, new]);
                if before.variant != next.variant {
                    self.release_slot(before.layer, before.variant.clone(), &mut released);
                }
            } else {
                changed.push(list.insert(id, placement).expect("validated new placement"));
            }
            self.instances.insert(id, next);
        }
        for v in released {
            if !(0..self.layers.len()).any(|i| self.slots.contains_key(&(i,v.clone()))) {
                self.assets.turned.remove(&v);
                let count = self.variants.get_mut(&v.asset).expect("published model");
                *count -= 1;
                if *count == 0 {
                    self.variants.remove(&v.asset);
                    self.assets.original.remove(&v.asset);
                }
            }
        }
        changed
    }

    fn release_slot(&mut self, layer: usize, variant: Variant, released: &mut HashSet<Variant>) {
        let key = (layer, variant);
        let slot = self.slots[&key];
        if !self.layers[layer].uses_model(slot) {
            let freed = self.layers[layer].release_unused_model(slot).expect("published slot");
            assert!(freed, "the placement owner releases a slot once");
            self.slots.remove(&key);
            self.unused_slots[layer].push(slot);
            released.insert(key.1);
        }
    }

    pub(crate) fn source_grid(&self, id: Id) -> Option<voxel_engine::source::PrefabGrid> {
        let item = self.instances.get(&id.0)?;
        self.assets.original.get(&item.variant.asset).map(|model| model.grid())
    }

    pub(crate) fn selected_bounds(&self, id: Id) -> Option<VoxelBox> {
        self.instances.get(&id.0).map(|item| item.bounds)
    }

    pub fn pick(&self, voxel: [i64; 3]) -> Option<PlacedHit> {
        for pick in self.pick_order.iter().rev() {
            match pick {
                PickLayer::Rule(rule) if rule.placement_at(voxel).is_some() => return None,
                PickLayer::Rule(_) => {}
                PickLayer::List(i) => {
                    let layer = &self.layers[*i];
                    if let Some((id, _)) = layer.entity_at(voxel) {
                        let item = &self.instances[&id];
                        return Some(PlacedHit {
                            id: Id(id),
                            model: item.variant.asset.name.to_string(),
                            layer: self.names[*i].clone(),
                            corner: item.corner,
                        });
                    }
                }
            }
        }
        None
    }
}

pub(crate) fn check_pose(pose: crate::world::WorldTransform, name: &str) -> Result<()> {
    ensure!(pose.at.iter().all(|v| v.is_finite()) && pose.rot.is_finite()
        && pose.rot.length_squared() > 0. && pose.scale.is_finite() && pose.scale > 0.,
        "invalid transform on Placed {name:?}");
    Ok(())
}

fn hidden_layer(stage: &Stage, name: &str) -> bool {
    stage.hidden.iter().any(|(kind, hidden)| kind == "layer" && hidden == name)
}

pub(crate) fn model_key<'a>(stage: &Stage, name: &'a str) -> Result<(&'a str, Option<&'a str>)> {
    stage.defs.get("model").context("scene has no models")?;
    if stage.definition("model", name).is_some() {
        return Ok((name, None));
    }
    for (split, _) in name.rmatch_indices('/') {
        if stage.definition("model", &name[..split]).is_some() {
            return Ok((&name[..split], Some(&name[split + 1..])));
        }
    }
    anyhow::bail!("missing Placed model {name:?}")
}

pub(crate) fn model_member<'a>(stage: &Stage, name: &'a str) -> Result<(ModelRef, Option<&'a str>)> {
    let (name, member) = model_key(stage, name)?;
    Ok((stage.model_ref(name)?, member))
}

impl crate::Scene {
    /// Cast a click ray through the live true-voxel world. Terrain and writes
    /// occlude an authored object. Input position and reach are in metres.
    pub fn pick_placed(
        &self,
        from: [f64; 3],
        dir: [f64; 3],
        reach_m: f64,
    ) -> Result<Option<PlacedHit>> {
        Ok(self
            .pick_world(from, dir, reach_m)?
            .and_then(|(_, owner)| owner))
    }

    /// Distance to the first occupied voxel in metres, and its authored owner when present.
    /// An unowned terrain or edit hit can occlude a selectable simulation body.
    pub fn pick_world(
        &self,
        from: [f64; 3],
        dir: [f64; 3],
        reach_m: f64,
    ) -> Result<Option<(f64, Option<PlacedHit>)>> {
        self.surface_hit(from, dir, reach_m)?.map(|hit| {
            Ok((hit.distance_m, self.pick_placed_at(hit.voxel)?))
        }).transpose()
    }

    /// First occupied world voxel and the faces crossed to enter it.
    pub fn surface_hit(&self, from: [f64; 3], dir: [f64; 3], reach_m: f64)
        -> Result<Option<voxel_engine::ray::VoxelHit<()>>> {
        voxel_engine::ray::cast_surface(self.voxels()?.as_ref(), from.into(), dir.into(), reach_m, self.frame().voxel_m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinds::{Rot, Transform};
    use crate::{Change, IdText, Layer, Overrides, Project, Scene, Stack, Target};
    use std::path::Path;

    #[test]
    fn yard_placement_moves_and_undo_restore_identity_geometry_and_cache_key() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let reg = Registry::core();
        let over = Overrides::default();
        let layer = Layer::read(&project.scene("yard"))?;
        let mut scene = Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)?;
        let near = scene.voxels()?;
        let origin = [509 * 16, 32 * 16 + 14, 515 * 16];
        let cairn = scene.pick_placed_at(origin)?.unwrap();
        assert_eq!((&*cairn.model, &*cairn.layer), ("yard:cairn", "props"));
        let key = scene.cache_key("near", 0.01);
        assert_eq!(near.voxel(origin), 2);
        assert_eq!(scene.pick_placed([509., 38., 515.], [0., -1., 0.], 8.)?, Some(cairn.clone()));
        assert_eq!(scene.pick_placed([509., 38., 515.], [0., -1., 0.], 0.5)?, None);
        let transform = Transform { at: [514.0625, 32., 515.], rot: Rot::Yaw(37.), scale: 1. };
        let target = Target::Entity(IdText("cairn".into()));
        let undo = scene.apply(Change::SetPart {
            target: target.clone(),
            kind: "Transform".into(),
            fields: Some(crate::Fields::of(&transform)?),
        })?;
        assert!(Arc::ptr_eq(&near, &scene.voxels()?));
        assert_eq!(scene.cache_key("near", 0.01), key);
        assert_eq!(scene.pick_placed_at(origin)?, None);
        assert_eq!(near.voxel(origin), 0);
        let after = [514 * 16 + 1, origin[1], origin[2]];
        assert_eq!(scene.pick_placed_at(after)?.unwrap().id, cairn.id);
        assert_eq!(scene.take_placement_boxes().len(), 2);
        let bad = crate::kinds::Placed { model: "missing:thing".into(), layer: "props".into() };
        assert!(scene.set(cairn.id, &bad).is_err());
        assert_eq!(scene.pick_placed_at(after)?.unwrap().id, cairn.id);
        scene.apply(undo)?;
        assert_eq!(scene.pick_placed_at(origin)?, Some(cairn.clone()));
        let key_after = scene.cache_key("near", 0.01);
        scene.set(cairn.id, &transform)?;
        assert_eq!(scene.pick_placed_at(after)?.unwrap().id, cairn.id);
        assert_eq!(key_after, key);
        near.edit(|l| l.set(after, 2));
        assert_eq!(scene.pick_placed_at(after)?, None);
        Ok(())
    }
}
