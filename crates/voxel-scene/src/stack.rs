//! A scene's layers, opened; and what they come to, composed.
//!
//! The whole of composition:
//! - `defs` and `entities` define. A key defined twice anywhere in the
//!   stack is an error that names both files.
//! - `over` lays fields onto what weaker layers defined, each field
//!   whole. A target that is not there is noted and dropped.
//! - `hide` and `off` put a thing out of use; nothing is erased from the
//!   layers.
//! - Tables keep the order of the weakest layer that mentions a key; new
//!   keys go at the end.
//!
//! The stage is derived: nothing is ever written to it, only to a layer,
//! and it is made again.

use crate::file::{raw, Fields, IdText, Layer, LayerRef, Record, Table};
use crate::key::KeyHasher;
use crate::kinds::{Air, LayerDef, LayerIs, Sun, WorldDef};
use crate::registry::{pack_of, Build, Prebuilt, Registry};
use crate::Part;
use anyhow::{anyhow, bail, ensure, Context as _, Result};
use ron::value::RawValue;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use voxel_engine::material::{GpuMaterial, MaterialRegistry};

/// What whoever opens a scene changes of it without a file: the command
/// line's flags, a test's variant.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    /// Definitions put out of use: (kind, name).
    pub hide: Vec<(String, String)>,
    /// One field of one part of one entity given a value, as RON:
    /// (entity, kind, field, value). The entity by its id - or `?Kind`:
    /// the one entity that carries a part of that kind, for a caller that
    /// cannot know what a scene calls its sun.
    pub set: Vec<(String, String, String, String)>,
    /// A layer under the scene's replaced by another: (which, by what).
    /// Which: a file's layer by the name in its header; a made layer by
    /// its maker's name, since what it would have been called is not
    /// known without making it.
    pub replace: Vec<(String, LayerRef)>,
    /// Where the world is built around, metres, when it is not where the
    /// scene starts.
    pub anchor: Option<[f32; 3]>,
    /// No far tree, whatever the world's row says.
    pub no_far: bool,
}

/// Something a scene's files say that came to nothing, or that this
/// build cannot read: said, not hidden, and not an error.
#[derive(Clone, Debug, PartialEq)]
pub struct Note(pub String);

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The layers of an opened scene, weakest first, with what their makers
/// handed over whole.
pub struct Stack {
    layers: Vec<Layer>,
    pub(crate) built: Prebuilt,
    over: Overrides,
    notes: Vec<Note>,
}

impl Stack {
    /// The scene file at `root` and every layer under it.
    pub fn open(root: &Path, reg: &Registry, over: &Overrides) -> Result<Stack> {
        Self::open_layer(Layer::read(root)?, reg, over)
    }

    /// As [`Stack::open`], of a root layer that is already read.
    pub fn open_layer(root: Layer, reg: &Registry, over: &Overrides) -> Result<Stack> {
        let mut stack = Stack { layers: Vec::new(), built: Prebuilt::default(), over: over.clone(), notes: Vec::new() };
        let mut replaced = vec![false; over.replace.len()];
        let mut open = vec![root.path.clone()];
        stack.gather(root, reg, &mut replaced, &mut open)?;
        for ((which, _), done) in over.replace.iter().zip(replaced) {
            if !done {
                stack.notes.push(Note(format!("no layer \"{which}\" to put another in the place of")));
            }
        }
        Ok(stack)
    }

    /// `layer`'s weaker layers, weakest first, and then itself.
    fn gather(&mut self, layer: Layer, reg: &Registry, replaced: &mut [bool], open: &mut Vec<PathBuf>) -> Result<()> {
        let dir = layer.path.parent().map(Path::to_path_buf).unwrap_or_default();
        for under in &layer.layers {
            let mut under = under.clone();
            // (a file is read to know its name; a made layer is not made
            // for that)
            let mut read = match &under {
                LayerRef::File(file) => Some(Layer::read(&dir.join(file))?),
                LayerRef::Made { .. } => None,
            };
            let is = match (&under, &read) {
                (LayerRef::Made { by, .. }, _) => by.as_str(),
                (_, Some(l)) => l.name.as_str(),
                (LayerRef::File(_), None) => unreachable!(),
            };
            if let Some(at) = self.over.replace.iter().position(|(which, _)| which == is) {
                replaced[at] = true;
                under = self.over.replace[at].1.clone();
                read = match &under {
                    LayerRef::File(file) => Some(Layer::read(&dir.join(file))?),
                    LayerRef::Made { .. } => None,
                };
            }
            let made = match (under, read) {
                (_, Some(read)) => read,
                (LayerRef::Made { by, with }, None) => {
                    let maker = reg.makers.get(by.as_str()).ok_or_else(|| {
                        anyhow!("{}: a layer made by \"{by}\", which is not registered", layer.path.display())
                    })?;
                    let none = MaterialRegistry::new();
                    let build = Build { materials: &none, block: 0, anchor: self.over.anchor, content: &self.built.content };
                    let mut made = maker(&with, &build).with_context(|| format!("{}: the layer made by \"{by}\"", layer.path.display()))?;
                    // (for messages, and so that paths it names are beside the file that asked for it)
                    made.layer.path = dir.join(format!("{} made by {by}", layer.path.file_name().unwrap_or_default().to_string_lossy()));
                    let built = made.built;
                    ensure!(
                        !(self.built.materials.is_some() && built.materials.is_some()),
                        "{}: two makers each hand over a whole material table",
                        layer.path.display()
                    );
                    ensure!(
                        !(self.built.effects.is_some() && built.effects.is_some()),
                        "{}: two makers each hand over the scene's effects whole",
                        layer.path.display()
                    );
                    ensure!(
                        !(self.built.physics.is_some() && built.physics.is_some()),
                        "{}: two makers each hand over the scene's physical side whole",
                        layer.path.display()
                    );
                    self.built.materials = self.built.materials.take().or(built.materials);
                    self.built.effects = self.built.effects.take().or(built.effects);
                    self.built.physics = self.built.physics.take().or(built.physics);
                    self.built.content.extend(built.content);
                    made.layer
                }
                (LayerRef::File(_), None) => unreachable!(),
            };
            ensure!(!open.contains(&made.path), "{} is a layer under itself", made.path.display());
            open.push(made.path.clone());
            self.gather(made, reg, replaced, open)?;
            open.pop();
        }
        self.layers.push(layer);
        Ok(())
    }

    /// Weakest first; the last is the scene's own file.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// What the layers come to.
    pub fn compose(&self, reg: &Registry) -> Result<Stage> {
        let root = self.layers.last().context("a stack with no layer")?;
        let mut stage = Stage {
            name: root.name.clone(),
            needs: Vec::new(),
            defs: Table::default(),
            entities: Vec::new(),
            extra: BTreeMap::new(),
            procedural_hash: 0,
            notes: self.notes.clone(),
        };
        // (which layer defined each thing: to name both files of a clash)
        let mut def_from: BTreeMap<(String, String), usize> = BTreeMap::new();
        let mut entity_from: BTreeMap<IdText, usize> = BTreeMap::new();
        let file = |i: usize| self.layers[i].path.display();
        for (li, layer) in self.layers.iter().enumerate() {
            for need in &layer.needs {
                if !stage.needs.contains(need) {
                    stage.needs.push(need.clone());
                }
            }
            for (kind, rows) in layer.defs.iter() {
                for (name, fields) in rows.iter() {
                    if let Some(first) = def_from.insert((kind.to_string(), name.to_string()), li) {
                        bail!("{kind} \"{name}\" is defined twice: in {} and in {}", file(first), file(li));
                    }
                    stage.defs.entry(kind).0.push((name.to_string(), fields.clone()));
                }
            }
            for record in &layer.entities {
                if let Some(first) = entity_from.insert(record.id.clone(), li) {
                    bail!("the entity \"{}\" is defined twice: in {} and in {}", record.id, file(first), file(li));
                }
                stage.entities.push(record.clone());
            }
            for (kind, rows) in layer.over.defs.iter() {
                for (name, fields) in rows.iter() {
                    match stage.defs.get_mut(kind).and_then(|t| t.get_mut(name)) {
                        Some(under) => under.overlay(fields),
                        None => stage.notes.push(Note(format!("{}: changes {kind} \"{name}\", which nothing under it defines: dropped", file(li)))),
                    }
                }
            }
            for (id, change) in layer.over.entities.iter() {
                let Some(record) = stage.entities.iter_mut().find(|r| r.id.0 == id) else {
                    stage.notes.push(Note(format!("{}: changes the entity \"{id}\", which nothing under it defines: dropped", file(li))));
                    continue;
                };
                if let Some(name) = &change.name {
                    record.name = name.clone();
                }
                if let Some(parent) = &change.parent {
                    record.parent = parent.clone();
                }
                if let Some(off) = change.off {
                    record.off = off;
                }
                for (kind, fields) in change.parts.iter() {
                    record.parts.entry(kind).overlay(fields);
                }
                for kind in &change.without {
                    record.parts.remove(kind);
                }
            }
            for (kind, names) in layer.over.hide.iter() {
                for name in names {
                    stage.hide(kind, name, &format!("{}", file(li)));
                }
            }
            for (key, value) in &layer.extra {
                stage.extra.insert(key.clone(), value.clone());
            }
        }
        // ... and over all of them, what whoever opened the scene said
        for (kind, name) in &self.over.hide {
            stage.hide(kind, name, "the command line");
        }
        for (target, kind, field, value) in &self.over.set {
            let at = match target.strip_prefix('?') {
                None => stage.entities.iter().position(|r| r.id.0 == *target),
                Some(carried) => {
                    let mut carriers = stage.entities.iter().enumerate().filter(|(_, r)| !r.off && r.parts.get(carried).is_some());
                    match (carriers.next(), carriers.next()) {
                        (Some((at, _)), None) => Some(at),
                        (Some(_), Some(_)) => {
                            stage.notes.push(Note(format!("{kind}.{field} = {value}: more than one entity carries {carried}; none is changed")));
                            continue;
                        }
                        _ => None,
                    }
                }
            };
            let Some(at) = at else {
                stage.notes.push(Note(format!(
                    "{kind}.{field} = {value}: {}; nothing is changed",
                    match target.strip_prefix('?') {
                        Some(carried) => format!("no entity of this scene carries {carried}"),
                        None => format!("this scene has no entity \"{target}\""),
                    }
                )));
                continue;
            };
            let value = raw(value).with_context(|| format!("{kind}.{field}"))?;
            stage.entities[at].parts.entry(kind).set(field, value);
        }
        stage.check(reg)?;
        stage.procedural_hash = stage.what_decides_voxels(reg, self.built.materials.as_ref())?;
        Ok(stage)
    }
}

/// What the layers come to: flat, checked, nothing left to resolve.
pub struct Stage {
    /// The scene's name: its own file's.
    pub name: String,
    /// The packs its layers ask for.
    pub needs: Vec<String>,
    /// Definitions in use: kind -> name -> fields.
    pub defs: Table<Table<Fields>>,
    /// Entities, those that are off among them (marked).
    pub entities: Vec<Record>,
    pub extra: BTreeMap<String, Box<RawValue>>,
    /// A hash of what decides the generated voxels, taken of values as
    /// they are once read - defaults filled in - and not of any text.
    pub procedural_hash: u64,
    pub notes: Vec<Note>,
}

impl Stage {
    fn hide(&mut self, kind: &str, name: &str, who: &str) {
        if self.defs.get_mut(kind).and_then(|t| t.remove(name)).is_none() {
            self.notes.push(Note(format!("{who}: hides {kind} \"{name}\", which nothing defines: dropped")));
        }
    }

    /// The rows of a kind of definition, read as it.
    pub fn defs_of<T: Part>(&self) -> Result<Vec<(&str, T)>> {
        let Some(rows) = self.defs.get(T::NAME) else {
            return Ok(Vec::new());
        };
        rows.iter().map(|(name, fields)| Ok((name, fields.to::<T>().map_err(|e| anyhow!("{} \"{name}\": {e}", T::NAME))?))).collect()
    }

    /// The entities in use that carry a part of this kind, with it.
    pub fn carrying<T: Part>(&self) -> Result<Vec<(&Record, T)>> {
        let mut found = Vec::new();
        for record in self.entities.iter().filter(|r| !r.off) {
            if let Some(fields) = record.parts.get(T::NAME) {
                found.push((record, fields.to::<T>().map_err(|e| anyhow!("the entity \"{}\", its {}: {e}", record.id, T::NAME))?));
            }
        }
        Ok(found)
    }

    /// One entity's part of this kind, if it carries one.
    pub fn part<T: Part>(&self, record: &Record) -> Result<Option<T>> {
        record
            .parts
            .get(T::NAME)
            .map(|fields| fields.to::<T>().map_err(|e| anyhow!("the entity \"{}\", its {}: {e}", record.id, T::NAME)))
            .transpose()
    }

    /// The world's frame: the one `world` row there is.
    pub fn world(&self) -> Result<WorldDef> {
        let mut rows = self.defs_of::<WorldDef>()?;
        ensure!(rows.len() == 1, "a scene has one \"world\" row; this one has {}", rows.len());
        Ok(rows.remove(0).1)
    }

    /// The voxel stack's generator: its row's name, the name it was
    /// registered under, and its parameters as written.
    pub fn generator(&self) -> Result<(&str, String, Box<RawValue>)> {
        let mut rows = self.defs_of::<LayerDef>()?;
        ensure!(
            rows.len() == 1,
            "the voxel stack is one \"layer\" row for now, a generator; this scene has {}",
            rows.len()
        );
        let (name, LayerDef { is: LayerIs::Generator { kind, with } }) = rows.remove(0);
        Ok((name, kind, with))
    }

    /// Every row reads as its kind; a kind nobody registered is noted,
    /// once, and its rows kept as they were written.
    fn check(&mut self, reg: &Registry) -> Result<()> {
        let mut unknown: Vec<String> = Vec::new();
        for (kind, rows) in self.defs.iter() {
            // (the one table whose rows are not all of one kind: each is
            // read as the subsystem of its name reads it)
            if kind == crate::sim::TABLE {
                for (name, fields) in rows.iter() {
                    let subsystem = reg.subsystems.get(name).ok_or_else(|| {
                        let known: Vec<&str> = reg.subsystems.keys().copied().collect();
                        anyhow!("{kind} \"{name}\": no such part of a simulation is registered (there are: {})", known.join(", "))
                    })?;
                    (subsystem.check)(fields).map_err(|e| anyhow!("{kind} \"{name}\": {e}"))?;
                }
                continue;
            }
            match reg.defs.get(kind) {
                Some(known) => {
                    for (name, fields) in rows.iter() {
                        (known.check)(fields).map_err(|e| anyhow!("{kind} \"{name}\": {e}"))?;
                    }
                }
                None if !rows.is_empty() => unknown.push(format!("definitions of kind \"{kind}\"")),
                None => {}
            }
        }
        for record in &self.entities {
            for (kind, fields) in record.parts.iter() {
                match reg.parts.get(kind) {
                    Some(known) => (known.check)(fields).map_err(|e| anyhow!("the entity \"{}\", its {kind}: {e}", record.id))?,
                    None => unknown.push(format!("parts of kind \"{kind}\"")),
                }
            }
            if let Some(parent) = &record.parent {
                if !self.entities.iter().any(|r| r.id == *parent) {
                    self.notes.push(Note(format!("the entity \"{}\" names a parent \"{parent}\" that is not there", record.id)));
                }
            }
        }
        unknown.sort();
        unknown.dedup();
        for what in unknown {
            self.notes.push(Note(format!("{what}: not read by this build; kept as written")));
        }
        for need in &self.needs {
            ensure!(reg.packs.contains_key(need.as_str()), "the scene needs the pack \"{need}\", which is not registered");
        }
        // (one of each: there is one sun in the sky)
        ensure!(self.carrying::<Sun>()?.len() <= 1, "more than one entity carries a Sun");
        ensure!(self.carrying::<Air>()?.len() <= 1, "more than one entity carries Air");
        Ok(())
    }

    /// See [`Stage::procedural_hash`]. The engine's own fingerprint is in
    /// it (the tree builder's and the material table's code; the test
    /// scene's too, while the engine holds that), then the world's row,
    /// what of each material is baked into a tree - its byte, its albedo,
    /// its flags - and the generator: its name, its pack's fingerprint
    /// and its parameters. Not: any name, any entity, anything not a
    /// voxel.
    fn what_decides_voxels(&self, reg: &Registry, whole_table: Option<&MaterialRegistry>) -> Result<u64> {
        let mut h = KeyHasher::new();
        h.u64(voxel_engine::cache::content_fingerprint());
        h.value(&self.world()?);
        let table = self.materials(whole_table)?;
        let baked: &[GpuMaterial] = bytemuck::cast_slice(table.gpu_bytes());
        for (id, m) in baked.iter().enumerate() {
            h.u64(id as u64);
            h.value(&m.albedo);
            h.u64(m.flags as u64);
        }
        let (row, kind, with) = self.generator()?;
        let generator = reg
            .generators
            .get(kind.as_str())
            .ok_or_else(|| anyhow!("layer \"{row}\" names the generator \"{kind}\", which is not registered"))?;
        let pack = reg
            .packs
            .get(pack_of(&kind))
            .ok_or_else(|| anyhow!("the generator \"{kind}\" is of the pack \"{}\", which is not registered", pack_of(&kind)))?;
        h.str(&kind);
        h.u64(pack.fingerprint);
        h.u64((generator.key)(&with).with_context(|| format!("layer \"{row}\""))?);
        Ok(h.finish())
    }

    /// The scene's material table: the one handed over whole, or the one
    /// its `material` rows make - not both.
    pub(crate) fn materials(&self, whole_table: Option<&MaterialRegistry>) -> Result<MaterialRegistry> {
        let rows = self.defs.get(crate::kinds::MaterialDef::NAME).filter(|rows| !rows.is_empty());
        match (whole_table, rows) {
            (Some(_), Some(_)) => bail!("the scene has \"material\" rows and a material table handed over whole by its maker: one or the other"),
            (Some(table), None) => Ok(table.clone()),
            (None, Some(rows)) => crate::kinds::material_table(rows),
            (None, None) => bail!("the scene has no materials"),
        }
    }
}
