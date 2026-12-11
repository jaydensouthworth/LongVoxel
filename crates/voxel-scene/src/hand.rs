//! Editable placement state retained by the scene's voxel source handles.
use crate::kinds::{LayerDef, LayerIs, ModelRef, Placed, PlacementBy};
use crate::registry::{Build, Part, Registry};
use crate::Stage;
use anyhow::{ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
    names: Option<Vec<String>>,
    assets: Assets,
    instances: BTreeMap<u64, Instance>,
}

/// List and procedural overlays in the order used to resolve ownership.
enum PickLayer {
    List(usize),
    Rule(Arc<Composed>),
}

pub(crate) struct Hand {
    pick_order: Vec<PickLayer>,
    pub layers: Vec<Arc<ListLayer>>,
    names: Vec<String>,
    assets: Assets,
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
            names: vec![],
            assets: Default::default(),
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
            // Keep one live, initially unnamed list over the last procedural rule.
            // Streamers, physics readers and far projections can retain it before an editor opens.
            let list = Arc::new(ListLayer::new(procedural, block, seed));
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
                LayerIs::Placed { by: PlacementBy::Rule { .. }, .. } if interleaved => {
                    let placed = Arc::new(rules.context("missing procedural composition")?.layer_on(rule, live));
                    live = placed.clone();
                    hand.pick_order.push(PickLayer::Rule(placed));
                    rule += 1;
                }
                LayerIs::Placed { by: PlacementBy::List, models } => {
                    ensure!(models.is_empty(), "list layer {name:?} gets its models from Placed entities");
                    let list = Arc::new(ListLayer::new(live, block, seed));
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
        let layers = names.as_deref().unwrap_or(&self.names);
        let mut assets = Assets::default();
        let mut instances = BTreeMap::new();
        let mut named = HashMap::new();
        for row in rows {
            let entity = &stage.entities[row];
            if !stage.in_use[row] {
                continue;
            }
            let Some(fields) = entity.parts.get(Placed::NAME) else { continue };
            let part: Placed = fields.to()?;
            if hidden_layer(stage, &part.layer) {
                continue;
            }
            let layer = layers.iter().position(|name| *name == part.layer)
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
                    if !self.assets.original.contains_key(&key) && !assets.original.contains_key(&key) {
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
            let model = match self.assets.turned.get(&variant).or_else(|| assets.turned.get(&variant)) {
                Some(model) => model,
                None => {
                    let base = self.assets.original.get(asset).unwrap_or_else(|| &assets.original[asset]);
                    let model = if variant.turn == Turn::Axis(AxisRotation::IDENTITY) && pose.scale == 1. {
                        base.clone()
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
            instances.insert(stage.id(row).0, Instance { layer, variant, corner, bounds: VoxelBox { lo: corner, hi } });
        }
        Ok(Plan { names, assets, instances })
    }

    /// The plan has already checked slots, coordinates, model blocks, and IDs.
    pub fn publish(&mut self, plan: Plan) -> Vec<VoxelBox> {
        let full = plan.names.is_some();
        if let Some(names) = plan.names { self.names = names; }
        let mut changed = Vec::new();
        self.assets.original.extend(plan.assets.original);
        self.assets.turned.extend(plan.assets.turned);
        let mut remove = Vec::new();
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
            }
        }
        // Moving a pose cannot change its original asset.
        if full {
            let originals: HashSet<_> = self.slots.keys().map(|(_,v)| &v.asset).collect();
            self.assets.original.retain(|asset, _| originals.contains(asset));
        }
        changed
    }

    fn release_slot(&mut self, layer: usize, variant: Variant, released: &mut HashSet<Variant>) {
        let key = (layer, variant);
        let slot = self.slots[&key];
        if !self.layers[layer].uses_model(slot) {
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
        if hidden_layer(stage, &part.layer) {
            continue;
        }
        ensure!(layers.contains(part.layer.as_str()), "Placed {:?} names missing list layer {:?}", entity.id.0, part.layer);
        check_pose(stage.placed(row), &entity.id.0)?;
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

fn hidden_layer(stage: &Stage, name: &str) -> bool {
    stage.hidden.iter().any(|(kind, hidden)| kind == "layer" && hidden == name)
}

pub(crate) fn model_member<'a>(stage: &Stage, name: &'a str) -> Result<(ModelRef, Option<&'a str>)> {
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
        let voxels = self.voxels()?;
        // Cache the current 4x4x4 block across consecutive fine voxel visits.
        let mut block = None;
        let mut mask = 0;
        let occupied = |voxel: [i64; 3]| {
            let low = voxel.map(|n| n.div_euclid(4) * 4);
            if block != Some(low) {
                block = Some(low);
                mask = voxels.sample_block(low, 1, &mut [0; 64], &mut [0.; 3]);
                mask |= voxels.buried(low, 1, &mut [0; 64]);
            }
            let bit = voxel[0].rem_euclid(4) + 4 * voxel[1].rem_euclid(4) + 16 * voxel[2].rem_euclid(4);
            (mask & (1 << bit) != 0).then_some(())
        };
        voxel_engine::ray::cast(from.into(), dir.into(), reach_m, self.frame().voxel_m, occupied)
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
