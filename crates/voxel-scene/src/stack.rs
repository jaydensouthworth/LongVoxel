//! A scene's layers, opened; and what they come to, composed.
//!
//! The whole of composition:
//! - `defs` and `entities` define. A key defined twice anywhere in the
//!   stack is an error that names both files.
//! - `over` lays fields onto what weaker layers defined, each field
//!   whole. A target that is not there is noted and dropped - unless it
//!   is of a place that is not resident: then it waits for the place.
//! - `hide` and `off` put a thing out of use; nothing is erased from the
//!   layers. What stands on a thing that is off is out of use with it.
//! - Tables keep the order of the weakest layer that mentions a key; new
//!   keys go at the end.
//!
//! The stage is derived: nothing is ever written to it, only to a layer,
//! and it is made again. Which layer is written to is the stack's
//! *target*; over all the layers there is one more that is no file's,
//! for what a running scene says of its things from moment to moment
//! (`Scene::set`).

pub(crate) mod templates;

use crate::file::{raw, whereabouts, Fields, IdText, Layer, LayerRef, OverRec, Record, Role, Spot, Table};
use crate::key::KeyHasher;
use crate::kinds::{yaw_pitch_of, LayerDef, LayerIs, PlacementBy, Transform, WorldDef};
use crate::place::{hash_of, Place, PlaceHead, PlaceIndex};
use crate::registry::{pack_of, Build, Cost, Kind, Prebuilt, RefTo, Registry};
use crate::world::WorldTransform;
use crate::Part;
use anyhow::{anyhow, bail, ensure, Context as _, Result};
use ron::value::RawValue;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use voxel_ecs::id::Id;
use voxel_engine::material::{GpuMaterial, MaterialRegistry};

/// What whoever opens a scene changes of it without a file: the command
/// line's flags, a test's variant.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    /// Temporary row overrides composed above the files for this run.
    pub overlay: crate::Over,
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
    pub anchor: Option<[f64; 3]>,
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

/// What opening a scene read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Opened {
    /// The files of layers looked into at all (a place's, to see that it
    /// is the file its header was read from).
    pub files: usize,
    /// The rows of places that were read: none, when the index of places
    /// has every place as its file is.
    pub place_rows: usize,
}

/// What the stack keeps beside each layer.
#[derive(Clone, Debug, Default)]
struct Slot {
    /// Made by registered code: it has no file, and nothing is written to
    /// it.
    made: bool,
    /// Changed since it was read or written.
    dirty: bool,
    versions: crate::change::revision::Versions,
    /// A layer that says where it is. While it is not resident, the layer
    /// kept for it is its header and no rows.
    place: Option<Place>,
}

/// The layers of an opened scene, weakest first, with what their makers
/// handed over whole.
#[derive(Clone)]
pub struct Stack {
    layers: Vec<Layer>,
    slots: Vec<Slot>,
    /// Over all of them, and no file's: what the running scene says.
    pub(crate) live: Layer,
    target: usize,
    /// The authored target to restore on stop. During play, the last two
    /// layers hold the pre-play live overrides and the session's changes.
    before_play: Option<usize>,
    session_number: u64,
    pub(crate) built: Prebuilt,
    over: Overrides,
    notes: Vec<Note>,
    index: PlaceIndex,
    opened: Opened,
    templates: templates::Sources,
}

impl OverRec {
    pub(crate) fn apply_to(&self, record: &mut Record) {
        if let Some(name) = &self.name { record.name = name.clone(); }
        if let Some(parent) = &self.parent { record.parent = parent.clone(); }
        if let Some(off) = self.off { record.off = off; }
        for (kind, fields) in self.parts.iter() {
            record.parts.entry(kind).overlay(fields);
        }
        for kind in &self.without { record.parts.remove(kind); }
    }
}

/// How many rows a layer holds.
fn rows_of(layer: &Layer) -> usize {
    let defs = |tables: &Table<Table<Fields>>| tables.iter().map(|(_, rows)| rows.len()).sum::<usize>();
    defs(&layer.defs) + layer.entities.len() + defs(&layer.over.defs) + layer.over.entities.len()
}

/// A place that is not resident: its header, as a layer with no rows.
fn shell(file: &Path, head: &PlaceHead) -> Layer {
    let mut layer = Layer::new(&head.name, Role::Layer);
    layer.path = file.to_path_buf();
    layer.region = Some(head.region);
    layer.reach = head.reach;
    layer
}

/// A layer as read, made ready to be composed: kinds that have been
/// renamed are called what they are called now, rows written in an older
/// version of their kind are brought to the one this build reads, and
/// what cannot be right whatever lies under or over the layer is refused
/// here, where the file and the line can be named - an id that is no id,
/// a part an entity is given twice, a field its kind has not.
fn prepare(layer: &mut Layer, reg: &Registry) -> Result<()> {
    let file = layer.path.clone();
    let called = |name: &str| reg.called(name).to_string();

    // Names kinds used to have.
    let rename = |key: &mut String| {
        if let Some(now) = reg.aliases.get(key.as_str()) {
            *key = now.to_string();
        }
    };
    for (kind, _) in layer.defs.0.iter_mut().chain(&mut layer.over.defs.0) {
        rename(kind);
    }
    for (kind, _) in &mut layer.over.hide.0 {
        rename(kind);
    }
    for record in &mut layer.entities {
        record.parts.0.iter_mut().for_each(|(kind, _)| rename(kind));
    }
    for (_, change) in &mut layer.over.entities.0 {
        change.parts.0.iter_mut().for_each(|(kind, _)| rename(kind));
        change.without.iter_mut().for_each(rename);
    }
    for (old, now) in &reg.aliases {
        if let Some(version) = layer.kinds.remove(*old) {
            layer.kinds.insert(now.to_string(), version);
        }
    }

    // Ids, and an entity's parts.
    for record in &layer.entities {
        record.id.id().with_context(|| format!("{}", file.display()))?;
        if let Some(parent) = &record.parent {
            parent.id().with_context(|| format!("{}: the parent of \"{}\"", file.display(), record.id))?;
        }
        let mut kinds = BTreeSet::new();
        for (kind, _) in record.parts.iter() {
            ensure!(kinds.insert(kind), "{}: the entity \"{}\" is given a {kind} twice", whereabouts(&file, Spot::Part { id: &record.id.0, kind }, None, &called), record.id);
        }
    }

    // Versions. (Of the kinds this build knows: one it does not is kept
    // as written, whatever version its rows say they are in.)
    let mut parts_used: BTreeSet<String> = layer.entities.iter().flat_map(|r| r.parts.iter().map(|(k, _)| k.to_string())).collect();
    parts_used.extend(layer.over.entities.iter().flat_map(|(_, r)| r.parts.iter().map(|(k, _)| k.to_string())));
    let defs_used: BTreeSet<String> = layer.defs.iter().chain(layer.over.defs.iter()).map(|(k, _)| k.to_string()).collect();
    for (used, known, is_part) in [(&parts_used, &reg.parts, true), (&defs_used, &reg.defs, false)] {
        for name in used {
            let Some(kind) = known.get(name.as_str()) else { continue };
            let mut have = layer.kinds.get(name).copied().unwrap_or(1);
            ensure!(
                have <= kind.version,
                "{}: its {name} rows are written in version {have}; this build reads version {}",
                file.display(),
                kind.version
            );
            while have < kind.version {
                let migrate = kind
                    .migrate
                    .ok_or_else(|| anyhow!("{}: its {name} rows are written in version {have}, and nothing reads that into version {}", file.display(), have + 1))?;
                let mut each = |fields: &mut Fields| migrate(have, fields).with_context(|| format!("{}: a {name} row, read from version {have}", file.display()));
                if is_part {
                    for record in &mut layer.entities {
                        record.parts.get_mut(name).map(&mut each).transpose()?;
                    }
                    for (_, change) in &mut layer.over.entities.0 {
                        change.parts.get_mut(name).map(&mut each).transpose()?;
                    }
                } else {
                    for (_, rows) in layer.defs.0.iter_mut().chain(&mut layer.over.defs.0).filter(|(k, _)| k == name) {
                        for (_, fields) in &mut rows.0 {
                            each(fields)?;
                        }
                    }
                }
                have += 1;
            }
            // (the newest is what is written back)
            if kind.version == 1 {
                layer.kinds.remove(name);
            } else {
                layer.kinds.insert(name.clone(), kind.version);
            }
        }
    }

    // Fields a kind has not. (By name, of each row as this layer says
    // it: a row laid over another says only some of its kind's fields,
    // and each of those has still to be one of them.)
    let known = |kind: &Kind, fields: &Fields, spot: Spot, what: String| -> Result<()> {
        let Some(has) = kind.fields else { return Ok(()) };
        for (field, _) in &fields.0 {
            if !has.contains(&field.as_str()) {
                let near = crate::text::nearest(field, has.iter().copied()).map(|n| format!(" - did you mean \"{n}\"?")).unwrap_or_default();
                bail!(
                    "{}: {what} has a field \"{field}\", and a {} has none of that name (it has: {}){near}",
                    whereabouts(&file, spot, Some(field), &called),
                    kind.name,
                    has.join(", ")
                );
            }
        }
        Ok(())
    };
    for (kind, rows) in layer.defs.iter() {
        if let Some(def) = reg.defs.get(kind) {
            for (name, fields) in rows.iter() {
                known(def, fields, Spot::Def { kind, name }, format!("{kind} \"{name}\""))?;
            }
        }
    }
    for (kind, rows) in layer.over.defs.iter() {
        if let Some(def) = reg.defs.get(kind) {
            for (name, fields) in rows.iter() {
                known(def, fields, Spot::OverDef { kind, name }, format!("what is laid over {kind} \"{name}\""))?;
            }
        }
    }
    for record in &layer.entities {
        for (kind, fields) in record.parts.iter() {
            if let Some(part) = reg.parts.get(kind) {
                known(part, fields, Spot::Part { id: &record.id.0, kind }, format!("the entity \"{}\", its {kind}", record.id))?;
            }
        }
    }
    for (id, change) in layer.over.entities.iter() {
        for (kind, fields) in change.parts.iter() {
            if let Some(part) = reg.parts.get(kind) {
                known(part, fields, Spot::OverPart { id, kind }, format!("what is laid over the entity \"{id}\", its {kind}"))?;
            }
        }
    }
    Ok(())
}

impl Stack {
    /// The scene file at `root` and every layer under it.
    pub fn open(root: &Path, reg: &Registry, over: &Overrides) -> Result<Stack> {
        Self::open_layer(Layer::read(root)?, reg, over)
    }

    /// As [`Stack::open`], of a root layer that is already read.
    pub fn open_layer(root: Layer, reg: &Registry, over: &Overrides) -> Result<Stack> {
        let dir = root.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut notes = Vec::new();
        let index = PlaceIndex::read(&dir, &mut notes);
        let mut live = Layer::new("what the running scene says", Role::Layer);
        live.over = over.overlay.clone();
        live.path = dir.join("(no file: what the running scene says)");
        let mut stack = Stack {
            layers: Vec::new(),
            slots: Vec::new(),
            live,
            target: 0,
            before_play: None,
            session_number: 0,
            built: Prebuilt::default(),
            over: over.clone(),
            notes,
            index,
            templates: templates::Sources::default(),
            opened: Opened { files: 1, place_rows: 0 },
        };
        let mut replaced = vec![false; over.replace.len()];
        let mut open = vec![root.path.clone()];
        stack.gather(root, false, reg, &mut replaced, &mut open)?;
        for ((which, _), done) in over.replace.iter().zip(replaced) {
            if !done {
                stack.notes.push(Note(format!("no layer \"{which}\" to put another in the place of")));
            }
        }
        stack.index.settle(&mut stack.notes);
        // (what is changed is written to the scene's own file, until
        // someone says another)
        stack.target = stack.layers.len() - 1;
        Ok(stack)
    }

    /// The layer file at `path`, which a scene lists: a place, if the
    /// index has it as it is or its header says where it is (kept as its
    /// header, and nothing handed back); else the layer, read.
    fn file(&mut self, path: &Path, in_places: bool, reg: &Registry) -> Result<Option<Layer>> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        self.opened.files += 1;
        let hash = hash_of(&bytes);
        let key = self.index.key(path);
        let head = match self.index.fresh(&key, hash) {
            Some(head) => head,
            None => {
                let text = String::from_utf8(bytes).map_err(|_| anyhow!("{}: not text", path.display()))?;
                let mut layer = Layer::parse(path, &text)?;
                if layer.region.is_none() {
                    ensure!(!in_places, "{}: it is in a folder of places, and says no `region`", path.display());
                    return Ok(Some(layer));
                }
                // (a place the index has not, or has as another file:
                // read whole, for what its header is)
                ensure!(layer.layers.is_empty(), "{}: a place has no layers under it", path.display());
                prepare(&mut layer, reg)?;
                self.opened.place_rows += rows_of(&layer);
                let head = PlaceHead::of(&layer, hash)?;
                self.index.put(&key, head.clone());
                head
            }
        };
        self.layers.push(shell(path, &head));
        self.slots.push(Slot { made: false, dirty: false, versions: Default::default(), place: Some(Place { head, file: path.to_path_buf(), resident: false, key }) });
        Ok(None)
    }

    /// `layer`'s weaker layers, weakest first, and then itself.
    fn gather(&mut self, mut layer: Layer, made: bool, reg: &Registry, replaced: &mut [bool], open: &mut Vec<PathBuf>) -> Result<()> {
        prepare(&mut layer, reg)?;
        let dir = layer.path.parent().map(Path::to_path_buf).unwrap_or_default();
        for under in &layer.layers {
            let mut under = under.clone();
            if let LayerRef::Places(folder) = &under {
                let folder = dir.join(folder);
                let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
                    .with_context(|| format!("{}: the folder of places {}", layer.path.display(), folder.display()))?
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".layer.ron")))
                    .collect();
                // (in the order of their names, whatever order the
                // system lists a folder in)
                files.sort();
                for file in files {
                    self.file(&file, true, reg)?;
                }
                continue;
            }
            // (a file is read to know its name; a made layer is not made
            // for that)
            let read_file = |stack: &mut Stack, under: &LayerRef| match under {
                LayerRef::File(file) => stack.file(&dir.join(file), false, reg).map(Some),
                LayerRef::Template(name) => bail!("Template({name:?}) is only valid inside a template source"),
                _ => Ok(None),
            };
            let mut read = match read_file(self, &under)? {
                // (a place: kept as its header, and there is no more to do)
                Some(None) => continue,
                Some(Some(layer)) => Some(layer),
                None => None,
            };
            let is = match (&under, &read) {
                (LayerRef::Made { by, .. }, _) => by.as_str(),
                (_, Some(l)) => l.name.as_str(),
                _ => unreachable!(),
            };
            if let Some(at) = self.over.replace.iter().position(|(which, _)| which == is) {
                replaced[at] = true;
                under = self.over.replace[at].1.clone();
                read = match read_file(self, &under)? {
                    Some(None) => continue,
                    Some(Some(layer)) => Some(layer),
                    None => None,
                };
            }
            let (found, was_made) = match (under, read) {
                (_, Some(read)) => (read, false),
                (LayerRef::Made { by, with }, None) => {
                    let maker = reg.makers.get(by.as_str()).ok_or_else(|| {
                        anyhow!("{}: a layer made by \"{by}\", which is not registered", layer.path.display())
                    })?;
                    let none = MaterialRegistry::new();
                    let build = Build { materials: &none, block: 0, anchor: self.over.anchor, content: &self.built.content };
                    let mut made = maker(&with, &build, &dir).with_context(|| format!("{}: the layer made by \"{by}\"", layer.path.display()))?;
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
                    (made.layer, true)
                }
                _ => unreachable!(),
            };
            ensure!(!open.contains(&found.path), "{} is a layer under itself", found.path.display());
            open.push(found.path.clone());
            self.gather(found, was_made, reg, replaced, open)?;
            open.pop();
        }
        self.layers.push(layer);
        self.slots.push(Slot { made, dirty: false, versions: Default::default(), place: None });
        Ok(())
    }

    /// Weakest first; the last is the scene's own file. (A place that is
    /// not resident is here as its header, with no rows.)
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub(crate) fn source_layers(&self) -> impl Iterator<Item = &Layer> {
        self.layers.iter().zip(&self.slots).filter_map(|(layer, slot)| (!slot.made).then_some(layer))
    }

    /// What opening it read.
    pub fn opened(&self) -> Opened {
        self.opened
    }

    /// The scene's places: each with which layer of the stack it is.
    pub fn places(&self) -> impl Iterator<Item = (usize, &Place)> {
        self.slots.iter().enumerate().filter_map(|(i, slot)| Some((i, slot.place.as_ref()?)))
    }

    /// A place made resident - its file read, and its rows the layer's -
    /// or let go, back to its header. (The stage is as it was until the
    /// stack is composed again.)
    pub(crate) fn set_resident(&mut self, i: usize, resident: bool, reg: &Registry) -> Result<()> {
        let slot = self.slots.get_mut(i).context("no such layer")?;
        let place = slot.place.as_mut().with_context(|| format!("{} is no place: it is always there", self.layers[i].path.display()))?;
        if place.resident == resident {
            return Ok(());
        }
        if !resident {
            ensure!(!slot.dirty, "{} has changes that are not written: it is not let go before it is saved", place.file.display());
            self.layers[i] = shell(&place.file, &place.head);
            place.resident = false;
            return Ok(());
        }
        let bytes = std::fs::read(&place.file).with_context(|| format!("reading {}", place.file.display()))?;
        let text = String::from_utf8(bytes).map_err(|_| anyhow!("{}: not text", place.file.display()))?;
        let mut layer = Layer::parse(&place.file, &text)?;
        prepare(&mut layer, reg)?;
        ensure!(layer.layers.is_empty(), "{}: a place has no layers under it", place.file.display());
        let head = PlaceHead::of(&layer, hash_of(text.as_bytes()))?;
        if head != place.head {
            slot.versions = Default::default();
            // (its file is not the one its header was read from when the
            // scene was opened: the header is read again with the rows,
            // and whether its ids are still its own is for the stage)
            self.notes.push(Note(format!("{}: changed since the scene was opened; its header is read again", place.file.display())));
            place.head = head.clone();
            let key = place.key.clone();
            if let Err(e) = self.index.written(&key, head) {
                self.notes.push(Note(format!("the index of places could not be written: {e:#}")));
            }
        }
        place.resident = true;
        self.layers[i] = layer;
        Ok(())
    }

    pub fn playing(&self) -> bool {
        self.before_play.is_some()
    }

    pub(crate) fn session_id(&self) -> Option<u64> {
        self.before_play.map(|_| self.session_number)
    }

    /// Composed source layers, including registered layer makers but
    /// excluding the two transient override layers used during Play.
    pub fn file_layer_count(&self) -> usize {
        self.layers.len() - if self.playing() { 2 } else { 0 }
    }

    /// Keep typed overrides made in edit mode visible underneath play.
    /// Moving that layer back on stop restores those exact overrides.
    pub(crate) fn begin_play(&mut self) -> Result<()> {
        ensure!(!self.playing(), "the scene is already playing");
        let mut live = Layer::new("live play changes", Role::Layer);
        live.path = self.live.path.clone();
        let frozen = std::mem::replace(&mut self.live, live);
        let mut play = Layer::new("play session", Role::Layer);
        play.path = frozen.path.with_file_name("(play session)");
        self.before_play = Some(self.target);
        // An inverse from another open viewport must not target our session.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.session_number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.layers.extend([frozen, play]);
        self.slots.extend([Slot::default(), Slot::default()]);
        self.target = self.layers.len() - 1;
        Ok(())
    }

    pub(crate) fn end_play(&mut self) -> Result<()> {
        self.target = self.before_play.take().context("the scene is in edit mode")?;
        self.layers.pop();
        self.live = self.layers.pop().expect("saved live layer");
        self.slots.truncate(self.layers.len());
        Ok(())
    }

    /// Which layer changes are written to.
    pub fn target(&self) -> usize {
        self.target
    }

    /// Can this layer be written to? What says why not.
    pub fn writable(&self, i: usize) -> Result<()> {
        ensure!(!self.playing() || i == self.layers.len() - 1, "play changes belong to the session layer");
        self.check_layer(i)
    }

    fn check_layer(&self, i: usize) -> Result<()> {
        let layer = self.layers.get(i).context("no such layer")?;
        let slot = &self.slots[i];
        ensure!(!slot.made, "{} is made by registered code each time the scene is opened: it has no file to write", layer.path.display());
        ensure!(layer.role != Role::Defs, "{} is kept by hand (its role is Defs): no tool writes it", layer.path.display());
        ensure!(slot.place.as_ref().is_none_or(|place| place.resident), "{} is a place that is not resident: its rows are not here to change", layer.path.display());
        Ok(())
    }

    /// Changes are written to this layer from now on.
    pub fn set_target(&mut self, i: usize) -> Result<()> {
        self.writable(i)?;
        self.target = i;
        Ok(())
    }

    /// A layer, to change; it is marked as changed. (Not one that cannot
    /// be written.)
    pub(crate) fn layer_mut(&mut self, i: usize) -> Result<&mut Layer> {
        self.writable(i)?;
        self.slots[i].dirty = true;
        Ok(&mut self.layers[i])
    }

    /// Called once per committed row transaction, never during rollback.
    pub(crate) fn finish_edit(&mut self, layer: usize, edge: crate::change::revision::Edge, changed: bool) -> crate::change::revision::Edge {
        let slot = &mut self.slots[layer];
        let inverse = if changed { slot.versions.apply(edge) } else { Default::default() };
        slot.dirty = slot.versions.changed();
        inverse
    }

    pub(crate) fn has_unsaved_changes(&self) -> bool {
        self.slots.iter().any(|slot| slot.dirty)
    }

    /// The layers that have been changed and not written.
    pub fn dirty(&self) -> Vec<usize> {
        (0..self.layers.len()).filter(|&i| self.slots[i].dirty).collect()
    }

    /// (For putting a layer back as it was before a change that failed.)
    pub(crate) fn set_dirty(&mut self, i: usize, dirty: bool) {
        self.slots[i].dirty = dirty;
    }

    /// Write a layer to its file, changed or not: the file is then the
    /// layer in the writer's one spelling (`write.rs`). Not a layer kept
    /// by hand, nor one that code makes.
    pub fn write(&mut self, i: usize, reg: &Registry) -> Result<()> {
        ensure!(i < self.file_layer_count(), "a play session has no layer file");
        // A save during play can flush pre-existing authored edits only.
        // The session write target and its frozen overrides have no file.
        self.check_layer(i)?;
        let (layer, slot) = (&self.layers[i], &mut self.slots[i]);
        let text = layer.text(Some(reg));
        crate::write::write_file(&layer.path, &text)?;
        slot.dirty = false;
        slot.versions.write();
        if let Some(place) = &mut slot.place {
            // (its header is the index's to keep as the file now is)
            place.head = PlaceHead::of(layer, hash_of(text.as_bytes()))?;
            self.index.written(&place.key, place.head.clone())?;
        }
        Ok(())
    }

    /// Write every layer that has been changed; the files written.
    pub fn save(&mut self, reg: &Registry) -> Result<Vec<PathBuf>> {
        let mut written = Vec::new();
        for i in 0..self.file_layer_count() {
            if !self.slots[i].dirty { continue; }
            self.write(i, reg)?;
            written.push(self.layers[i].path.clone());
        }
        Ok(written)
    }

    // A typed CLI override can choose a carrier by kind. Preserve its precedence
    // by using the regular composer in that case.
    pub(crate) fn has_cli_field_overrides(&self) -> bool {
        !self.over.set.is_empty()
    }

    /// A CLI field wins even over the live layer. A new Transform can
    /// itself become the carrier selected by a kind-based override.
    pub(crate) fn overrides_pose(&self, stage: &Stage, row: usize, fields: &Fields) -> bool {
        let record = &stage.entities[row];
        self.over.set.iter().any(|(target, kind, field, _)| {
            if kind != Transform::NAME || fields.get(field).is_none() { return false; }
            match target.strip_prefix('?') {
                None => *target == record.id.0,
                Some(carried) => !record.off && (carried == kind || record.parts.get(carried).is_some())
                    && !stage.entities.iter().enumerate().any(|(i, r)| i != row && !r.off && r.parts.get(carried).is_some()),
            }
        })
    }

    /// Recompose a single row when neither residency nor CLI overrides can
    /// change the set of entities or the carrier of an override.
    pub(crate) fn resolve_record(&self, stage: &Stage, row: usize) -> Record {
        let (layer, at) = stage.defining_row(row);
        let mut record = stage.template_member(row).map_or_else(|| self.layers[layer].entities[at].clone(), |m| m.base.clone());
        for layer in self.layers[layer..].iter().chain([&self.live]) {
            if let Some(over) = layer.over.entities.get(&record.id.0) {
                over.apply_to(&mut record);
            }
        }
        record
    }

    pub(crate) fn resolve_component(&self, stage: &Stage, row: usize, kind: &str) -> Option<Fields> {
        let (layer, at) = stage.defining_row(row);
        let record = stage.template_member(row).map_or_else(|| &self.layers[layer].entities[at], |m| &m.base);
        let mut fields = record.parts.get(kind).cloned();
        for layer in self.layers[layer..].iter().chain([&self.live]) {
            let Some(over) = layer.over.entities.get(&record.id.0) else { continue };
            if let Some(values) = over.parts.get(kind) {
                fields.get_or_insert_with(Fields::default).overlay(values);
            }
            if over.without.iter().any(|name| name == kind) { fields = None; }
        }
        fields
    }

    /// What the layers come to.
    pub fn compose(&self, reg: &Registry) -> Result<Stage> {
        let root = self.layers[..self.file_layer_count()].last().context("a stack with no layer")?;
        let mut stage = Stage {
            name: root.name.clone(),
            needs: Vec::new(),
            defs: Table::default(),
            entities: Vec::new(),
            extra: BTreeMap::new(),
            procedural_hash: 0,
            notes: self.notes.clone(),
            waiting: Vec::new(),
            hidden: Vec::new(),
            files: self.layers.iter().map(|l| l.path.clone()).chain([self.live.path.clone()]).collect(),
            made: self.slots.iter().map(|slot| slot.made).chain([false]).collect(),
            from: Vec::new(),
            file_rows: Vec::new(),
            members: HashMap::new(),
            def_from: HashMap::new(),
            rows: HashMap::new(),
            number_rows: HashMap::new(),
            def_overrides: BTreeMap::new(),
            ids: Vec::new(),
            parents: Vec::new(),
            children: HashMap::new(),
            roots: Vec::new(),
            effects_rows: Vec::new(),
            referenced_entities: BTreeSet::new(),
            placed: Vec::new(),
            in_use: Vec::new(),
        };
        // (which layer defined each thing: to name both files of a clash
        // - a place that is not resident among them, by its header)
        let mut away_entities: BTreeMap<IdText, usize> = BTreeMap::new();
        let mut away_instances: BTreeMap<&str, usize> = BTreeMap::new();
        let mut away_defs: BTreeMap<(String, String), usize> = BTreeMap::new();
        let file = |i: usize| self.layers.get(i).unwrap_or(&self.live).path.display();
        let layers = self.layers.iter().zip(&self.slots).map(|(layer, slot)| (layer, slot.place.as_ref())).chain([(&self.live, None)]);
        for (li, (layer, place)) in layers.clone().enumerate() {
            for need in &layer.needs {
                if !stage.needs.contains(need) {
                    stage.needs.push(need.clone());
                }
            }
            if let Some(place) = place.filter(|place| !place.resident) {
                // (not here: what it defines is known, and is its own)
                for (kind, name) in &place.head.defs {
                    let key = (kind.clone(), name.clone());
                    if let Some(first) = stage.definition_layer(kind, name).or_else(|| away_defs.get(&key).copied()) {
                        bail!("{kind} \"{name}\" is defined twice: in {} and in {}", file(first), file(li));
                    }
                    away_defs.insert(key, li);
                }
                continue;
            }
            for (kind, rows) in layer.defs.iter() {
                for (name, fields) in rows.iter() {
                    let key = (kind.to_string(), name.to_string());
                    if let Some(first) = stage.definition_layer(kind, name).or_else(|| away_defs.get(&key).copied()) {
                        bail!("{kind} \"{name}\" is defined twice: in {} and in {}", file(first), file(li));
                    }
                    let table = stage.defs.entry(kind);
                    let site = DefinitionSite { layer: li, row: Some(table.len()) };
                    stage.def_from.entry(key.0).or_default().insert(key.1, site);
                    table.0.push((name.to_owned(), fields.clone()));
                }
            }
            for (kind, rows) in layer.over.defs.iter() {
                for (name, fields) in rows.iter() {
                    let row = stage.definition_row(kind, name);
                    match row.map(|row| &mut stage.defs.get_mut(kind).unwrap().0[row].1) {
                        Some(under) => {
                            under.overlay(fields);
                            for (field, _) in &fields.0 {
                                stage.def_overrides.insert((kind.to_owned(), name.to_owned(), field.clone()), li);
                            }
                        }
                        None => match away_defs.get(&(kind.to_string(), name.to_string())) {
                            Some(away) => stage.waiting.push(Waiting { file: layer.path.clone(), what: format!("{kind} \"{name}\""), place: file(*away).to_string() }),
                            None => stage.notes.push(Note(format!("{}: changes {kind} \"{name}\", which nothing under it defines: dropped", file(li)))),
                        },
                    }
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
        // Resolve template files from the strongest definition of each
        // field. Instance children then take part in normal layer overrides.
        let mut templates = templates::Compiler::new(&stage, &self.templates, reg)?;
        for (li, (layer, place)) in layers.enumerate() {
            if let Some(place) = place.filter(|place| !place.resident) {
                for id in &place.head.entities {
                    if let Some(first) = stage.row(&id.0).map(|row| &stage.from[row]).or(away_entities.get(id)) {
                        bail!("the entity \"{id}\" is defined twice: in {} and in {}", file(*first), file(li));
                    }
                    away_entities.insert(id.clone(), li);
                }
                for instance in &place.head.instances {
                    away_instances.insert(&instance.0, li);
                }
                continue;
            }
            for (file_row, record) in layer.entities.iter().enumerate() {
                if let Some(first) = stage.row(&record.id.0).map(|row| &stage.from[row]).or(away_entities.get(&record.id)) {
                    bail!("the entity \"{}\" is defined twice: in {} and in {}", record.id, file(*first), file(li));
                }
                stage.rows.insert(record.id.0.clone(), stage.entities.len());
                stage.entities.push(record.clone());
                stage.from.push(li);
                stage.file_rows.push(file_row);
                if record.from.is_some() {
                    templates.expand_into(&mut stage, li, record, &away_entities)
                        .with_context(|| format!("{} instance {}", layer.path.display(), record.id))?;
                }
            }
            for (id, change) in layer.over.entities.iter() {
                let Some(row) = stage.row(id) else {
                    let away = away_entities.get(&IdText(id.to_string())).or_else(||
                        id.match_indices('/').find_map(|(slash, _)| away_instances.get(&id[..slash])));
                    match away {
                        Some(away) => stage.waiting.push(Waiting { file: layer.path.clone(), what: format!("the entity \"{id}\""), place: file(*away).to_string() }),
                        None => stage.notes.push(Note(format!("{}: changes the entity \"{id}\", which nothing under it defines: dropped", file(li)))),
                    }
                    continue;
                };
                change.apply_to(&mut stage.entities[row]);
            }
        }
        for (target, kind, field, value) in &self.over.set {
            let at = match target.strip_prefix('?') {
                None => stage.row(target),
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
        stage.check(reg, &self.built)?;
        let storage = [
            voxel_engine::cache::storage_format(voxel_engine::world::material_pairs_enabled()),
            voxel_engine::cache::engine_fingerprint(),
        ];
        stage.procedural_hash = stage.what_decides_voxels(reg, self.built.materials.as_ref(), storage)?;
        Ok(stage)
    }
}

/// A change that waits: what a layer lays over something of a place that
/// is not resident. It is made when the place is.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// The file that says the change.
    pub file: PathBuf,
    /// What it is a change to.
    pub what: String,
    /// The place's file.
    pub place: String,
}

/// A definition keeps its layer even if a stronger layer hides it. Only
/// visible definitions have a row in the ordered table.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DefinitionSite {
    layer: usize,
    row: Option<usize>,
}

/// What the layers come to: flat, checked, nothing left to resolve.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    /// The scene's name: its own file's.
    pub name: String,
    /// The packs its layers ask for.
    pub needs: Vec<String>,
    /// Definitions in use: kind -> name -> fields.
    pub defs: Table<Table<Fields>>,
    /// Entities, those that are off among them (marked).
    pub(crate) entities: Vec<Record>,
    pub extra: BTreeMap<String, Box<RawValue>>,
    /// A hash of what decides the generated voxels, taken of values as
    /// they are once read - defaults filled in - and not of any text.
    pub procedural_hash: u64,
    pub notes: Vec<Note>,
    /// Changes to things of places that are not resident.
    pub waiting: Vec<Waiting>,
    /// Definitions put out of use: (kind, name).
    pub hidden: Vec<(String, String)>,
    /// The files of the stack's layers, weakest first; and which of them
    /// code made.
    files: Vec<PathBuf>,
    made: Vec<bool>,
    /// Which layer defines each entity, and each definition.
    from: Vec<usize>,
    file_rows: Vec<usize>,
    members: HashMap<IdText, templates::TemplateMember>,
    def_from: HashMap<String, HashMap<String, DefinitionSite>>,
    /// Strongest override of each individual field. Untouched fields use def_from.
    def_overrides: BTreeMap<(String, String, String), usize>,
    /// Of each entity, in the order of `entities`: the number its id is;
    /// the row it stands on; where it is in the world with everything it
    /// stands on reckoned in; and whether it is in use - neither it nor
    /// anything it stands on is off.
    pub(crate) ids: Vec<Id>,
    /// Stable lookup by file spelling and by runtime number. Neither index sets row order.
    rows: HashMap<String, usize>,
    pub(crate) number_rows: HashMap<Id, usize>,
    pub(crate) parents: Vec<Option<usize>>,
    children: HashMap<Id, Vec<usize>>,
    roots: Vec<usize>,
    /// Rows contributing scene effects, in authored order, including temporarily hidden rows.
    pub(crate) effects_rows: Vec<usize>,
    /// Incoming entity references carried by active parts or definitions, excluding parent links.
    pub(crate) referenced_entities: BTreeSet<Id>,
    pub(crate) placed: Vec<WorldTransform>,
    pub(crate) in_use: Vec<bool>,
}

pub(crate) mod structural;

impl Stage {
    // Scene composition and linked previews use the same inheritance rules.
    fn resolve_poses<'a>(&self, record: impl Fn(usize) -> &'a Record, parents: &[Option<usize>], file: impl Fn(usize) -> &'a Path)
        -> Result<(Vec<WorldTransform>, Vec<bool>)> {
        // Resolve each parent chain once. A second visit on the current
        // chain identifies exactly the cycle, excluding any incoming tail.
        let n = parents.len();
        let mut placed: Vec<Option<WorldTransform>> = vec![None; n];
        let mut in_use = vec![false; n];
        let mut visiting = vec![false; n];
        let mut chain = Vec::new();
        for row in 0..n {
            let mut next = Some(row);
            while let Some(at) = next {
                if placed[at].is_some() { break; }
                if visiting[at] {
                    let first = chain.iter().position(|&index| index == at).expect("visiting on this chain");
                    let ring: &[usize] = &chain[first..];
                    let said: Vec<String> = ring.iter().map(|&r| format!("\"{}\" ({})", record(r).id, file(r).display())).collect();
                    bail!("the entities {} stand on one another in a ring: \"{}\" on \"{}\"", said.join(" and "), record(at).id, record(parents[at].unwrap()).id);
                }
                visiting[at] = true;
                chain.push(at);
                next = parents[at];
            }
            while let Some(at) = chain.pop() {
                let own: Transform = self.part(record(at))?.unwrap_or_default();
                let parent = parents[at];
                placed[at] = Some(WorldTransform::of(parent.and_then(|p| placed[p].as_ref()), &own));
                in_use[at] = !record(at).off && parent.is_none_or(|p| in_use[p]);
                visiting[at] = false;
            }
        }
        Ok((placed.into_iter().map(|at| at.expect("every row was reckoned")).collect(), in_use))
    }

    fn hide(&mut self, kind: &str, name: &str, who: &str) {
        let Some(row) = self.definition_row(kind, name) else {
            self.notes.push(Note(format!("{who}: hides {kind} \"{name}\", which nothing defines: dropped")));
            return;
        };
        let table = &mut self.defs.get_mut(kind).unwrap().0;
        table.remove(row);
        let sites = self.def_from.get_mut(kind).unwrap();
        sites.get_mut(name).unwrap().row = None;
        for (i, (key, _)) in table.iter().enumerate().skip(row) {
            sites.get_mut(key).unwrap().row = Some(i);
        }
        self.hidden.push((kind.to_owned(), name.to_owned()));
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
        for (row, record) in self.entities.iter().enumerate() {
            // (before the stage has reckoned who stands on what, a thing
            // is in use if it is not itself off)
            if !self.in_use.get(row).copied().unwrap_or(!record.off) {
                continue;
            }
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

    /// Index of the source layer that introduces this entity. For a
    /// linked member this is the layer that places the instance. The
    /// member's template file is available separately via defined_in.
    pub fn defining_layer(&self, row: usize) -> usize {
        self.from[row]
    }

    pub(crate) fn defining_row(&self, row: usize) -> (usize, usize) {
        (self.from[row], self.file_rows[row])
    }

    /// Resolved entities in authored order. Use a scene change to edit a row.
    pub fn entities(&self) -> &[Record] { &self.entities }

    /// Direct children in authored row order. `None` names the scene roots.
    pub fn child_rows(&self, parent: Option<usize>) -> &[usize] {
        match parent {
            None => &self.roots,
            Some(row) => self.ids.get(row).and_then(|id| self.children.get(id)).map_or(&[], Vec::as_slice),
        }
    }

    /// Which row the entity of this id is.
    pub fn row(&self, id: &str) -> Option<usize> {
        self.rows.get(id).copied()
    }

    /// The entity of this id.
    pub fn entity(&self, id: &str) -> Option<&Record> {
        self.row(id).map(|row| &self.entities[row])
    }

    /// The file of the layer that defines an entity, and whether code
    /// made that layer.
    pub fn defined_in(&self, row: usize) -> (&Path, bool) {
        if let Some(member) = self.template_member(row) { return (member.file.as_path(), false); }
        let layer = self.from[row];
        (&self.files[layer], self.made[layer])
    }

    pub(crate) fn definition_layer(&self, kind: &str, name: &str) -> Option<usize> {
        Some(self.def_from.get(kind)?.get(name)?.layer)
    }

    pub(crate) fn definition_row(&self, kind: &str, name: &str) -> Option<usize> {
        self.def_from.get(kind)?.get(name)?.row
    }

    /// Resolve by name while retaining the authored order of the tables.
    pub fn definition(&self, kind: &str, name: &str) -> Option<&Fields> {
        let table = self.defs.get(kind)?;
        match self.definition_row(kind, name).and_then(|row| table.0.get(row)) {
            Some((key, fields)) if key == name => Some(fields),
            // The ordered tables are also public on standalone stages.
            // A caller may have edited them since composition.
            _ => table.get(name),
        }
    }

    pub(crate) fn same_definitions(&self, other: &Self) -> bool {
        self.defs == other.defs && self.def_from == other.def_from
            && self.def_overrides == other.def_overrides && self.files == other.files
    }

    /// The file of the layer that defines a definition.
    pub fn def_defined_in(&self, kind: &str, name: &str) -> Option<&Path> {
        self.definition_layer(kind, name).map(|layer| self.files[layer].as_path())
    }

    /// The strongest file that wrote this field, falling back to the file
    /// that defined the row. Relative resource paths resolve beside it.
    pub fn def_field_written_in(&self, kind: &str, name: &str, field: &str) -> Option<&Path> {
        let source = self.def_overrides.get(&(kind.to_owned(), name.to_owned(), field.to_owned()));
        source.map(|&i| self.files[i].as_path()).or_else(|| self.def_defined_in(kind, name))
    }

    /// Where an entity is in the world, with everything it stands on
    /// reckoned in.
    pub fn placed(&self, row: usize) -> WorldTransform {
        self.placed[row]
    }

    /// Is an entity in use: neither it nor anything it stands on off?
    pub fn in_use(&self, row: usize) -> bool {
        self.in_use[row]
    }

    /// The number an entity's id is.
    pub fn id(&self, row: usize) -> Id {
        self.ids[row]
    }

    /// Which way an entity looks, degrees: as its own turn was written,
    /// if nothing it stands on is turned; else as all of them come to.
    pub fn looks(&self, row: usize) -> Result<(f32, f32)> {
        let own: Transform = self.part(&self.entities[row])?.unwrap_or_default();
        let mut up = self.parents[row];
        while let Some(parent) = up {
            if self.placed[parent].rot != glam::Quat::IDENTITY {
                return Ok(yaw_pitch_of(self.placed[row].rot));
            }
            up = self.parents[parent];
        }
        Ok(own.rot.yaw_pitch())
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
        let rows = self.defs_of::<LayerDef>()?;
        let mut rows = rows.into_iter();
        let Some((name, layer)) = rows.next() else {
            bail!("the voxel stack requires one \"layer\" row for its generator; this scene has 0");
        };
        let LayerIs::Generator { kind, with } = layer.is else {
            bail!("the first voxel layer \"{name}\" must be the ground generator");
        };
        let mut has_edits = false;
        for (name, layer) in rows {
            match layer.is {
                LayerIs::Edits { .. } => has_edits = true,
                // A tool can append a manual list to a scene whose painted layers already exist.
                // Their authored voxel overrides still apply above every placed model.
                LayerIs::Placed { by: PlacementBy::List, .. } => {}
                LayerIs::Placed { by: PlacementBy::Rule { .. }, .. } => ensure!(!has_edits, "procedural placement layer {name:?} must precede edits"),
                LayerIs::Generator { .. } => bail!("a second generator in layer {name:?}"),
            }
        }
        Ok((name, kind, with))
    }

    /// Where an entity's part is written, for a message.
    fn where_part(&self, row: usize, kind: &str, reg: &Registry) -> String {
        whereabouts(self.defined_in(row).0, Spot::Part { id: &self.entities[row].id.0, kind }, None, &|name| reg.called(name).to_string())
    }

    /// Every row reads as its kind; a kind nobody registered is noted,
    /// once, and its rows kept as they were written. Then what the rows
    /// are to one another: who stands on whom, what each names, and how
    /// many of a kind there may be.
    fn check(&mut self, reg: &Registry, built: &Prebuilt) -> Result<()> {
        let called = |name: &str| reg.called(name).to_string();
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
                    (subsystem.check)(fields).map_err(|e| {
                        let file = self.def_defined_in(kind, name).map(|file| whereabouts(file, Spot::Def { kind, name }, None, &called)).unwrap_or_default();
                        anyhow!("{file}: {kind} \"{name}\": {e}")
                    })?;
                }
                continue;
            }
            match reg.defs.get(kind) {
                Some(known) => {
                    for (name, fields) in rows.iter() {
                        (known.check)(fields).map_err(|e| {
                            let file = self.def_defined_in(kind, name).map(|file| whereabouts(file, Spot::Def { kind, name }, None, &called)).unwrap_or_default();
                            anyhow!("{file}: {kind} \"{name}\": {e}")
                        })?;
                    }
                }
                None if !rows.is_empty() => unknown.push(format!("definitions of kind \"{kind}\"")),
                None => {}
            }
        }
        self.effects_rows.clear();
        for (row, record) in self.entities.iter().enumerate() {
            let mut has_effects = false;
            for (kind, fields) in record.parts.iter() {
                match reg.parts.get(kind) {
                    Some(known) => {
                        has_effects |= matches!(known.cost, Cost::Effects | Cost::CloudBake);
                        (known.check)(fields).map_err(|e| anyhow!("{}: the entity \"{}\", its {kind}: {e}", self.where_part(row, kind, reg), record.id))?
                    }
                    None => unknown.push(format!("parts of kind \"{kind}\"")),
                }
            }
            if has_effects { self.effects_rows.push(row); }
        }
        unknown.sort();
        unknown.dedup();
        for what in unknown {
            self.notes.push(Note(format!("{what}: not read by this build; kept as written")));
        }
        for need in &self.needs {
            ensure!(reg.packs.contains_key(need.as_str()), "the scene needs the pack \"{need}\", which is not registered");
        }

        // The number each id is: one thing's.
        self.number_rows = HashMap::with_capacity(self.entities.len());
        self.ids.clear();
        for (row, record) in self.entities.iter().enumerate() {
            let id = record.id.id().with_context(|| format!("{}", self.files[self.from[row]].display()))?;
            if let Some(first) = self.number_rows.insert(id, row) {
                bail!(
                    "the ids \"{}\" ({}) and \"{}\" ({}) come to one number: one of them has to be called something else",
                    self.entities[first].id,
                    self.files[self.from[first]].display(),
                    record.id,
                    self.files[self.from[row]].display()
                );
            }
            self.ids.push(id);
        }

        // Who stands on whom. A parent that is not there, and a ring of
        // things each standing on the next, are refused: there is no
        // place such a thing could be.
        self.parents = Vec::with_capacity(self.entities.len());
        for (row, record) in self.entities.iter().enumerate() {
            self.parents.push(match &record.parent {
                None => None,
                Some(parent) => Some(self.row(&parent.0).ok_or_else(|| {
                    let near = crate::text::nearest(&parent.0, self.entities.iter().map(|r| r.id.0.as_str())).map(|n| format!(" - did you mean \"{n}\"?")).unwrap_or_default();
                    anyhow!(
                        "the entity \"{}\" ({}) stands on \"{parent}\", and there is no such entity{near}",
                        record.id,
                        self.files[self.from[row]].display()
                    )
                })?),
            });
        }
        self.children.clear();
        self.roots.clear();
        for (row, &parent) in self.parents.iter().enumerate() {
            if let Some(parent) = parent { self.children.entry(self.ids[parent]).or_default().push(row); } else { self.roots.push(row); }
        }
        let n = self.entities.len();
        (self.placed, self.in_use) = self.resolve_poses(|r| &self.entities[r], &self.parents, |r| &self.files[self.from[r]])?;

        // How many of a kind there may be.
        for kind in reg.parts.values() {
            if let Some(most) = kind.most {
                let carriers: Vec<&str> = (0..n).filter(|&row| self.in_use[row] && self.entities[row].parts.get(kind.name).is_some()).map(|row| self.entities[row].id.0.as_str()).collect();
                ensure!(
                    carriers.len() <= most as usize,
                    "{} entities carry a {} ({}): a scene has {most} at most",
                    carriers.len(),
                    kind.name,
                    carriers.join(", ")
                );
            }
        }

        // What each row names: a name that names nothing is said, with
        // the nearest there is. (What is made of the row then leaves it
        // out.)
        let mut dangling = Vec::new();
        let mut referenced_entities = BTreeSet::new();
        {
            let defined = |kind: &str, name: &str| self.definition_row(kind, name).is_some() || handed_over(built, kind, name);
            let names = |kind: &str| -> Vec<String> {
                let mut names: Vec<String> = self.defs.get(kind).map(|rows| rows.iter().map(|(name, _)| name.to_string()).collect()).unwrap_or_default();
                names.extend(handed_over_names(built, kind));
                names
            };
            let mut look = |who: String, kind: &Kind, fields: &Fields| {
                let Some(refs) = kind.refs else { return };
                refs(fields, &mut |named| {
                    let (what, there, near) = match named {
                        RefTo::Entity(id) => {
                            if let Some(row) = self.row(id) {
                                referenced_entities.insert(self.ids[row]);
                                return;
                            }
                            (format!("the entity \"{id}\""), false,
                             crate::text::nearest(id, self.entities.iter().map(|r| r.id.0.as_str())).map(str::to_string))
                        }
                        RefTo::Def { kind, name } => {
                            let known = names(kind);
                            (format!("the {kind} \"{name}\""), defined(kind, name), crate::text::nearest(name, known.iter().map(String::as_str)).map(str::to_string))
                        }
                    };
                    if !there {
                        let near = near.map(|n| format!(" - did you mean \"{n}\"?")).unwrap_or_default();
                        dangling.push(Note(format!("{who} names {what}, and there is none{near}")));
                    }
                });
            };
            for (kind, rows) in self.defs.iter() {
                if let Some(known) = reg.defs.get(kind) {
                    for (name, fields) in rows.iter() {
                        look(format!("{kind} \"{name}\""), known, fields);
                    }
                }
            }
            for (row, record) in self.entities.iter().enumerate().filter(|(row, _)| self.in_use[*row]) {
                for (kind, fields) in record.parts.iter() {
                    if let Some(known) = reg.parts.get(kind) {
                        look(format!("{}: the entity \"{}\", its {kind},", self.files[self.from[row]].display(), record.id), known, fields);
                    }
                }
            }
        }
        self.referenced_entities = referenced_entities;
        self.notes.extend(dangling);
        Ok(())
    }

    /// The caller supplies the compatibility prefix for disk geometry or gameplay.
    /// Both hash the same world, materials, generator parameters and placement rules.
    pub(crate) fn what_decides_voxels(&self, reg: &Registry, whole_table: Option<&MaterialRegistry>, prefix: [u64; 2]) -> Result<u64> {
        let mut h = KeyHasher::new();
        for word in prefix { h.u64(word); }
        h.value(&self.world()?);
        let table = self.materials(whole_table)?;
        let baked: &[GpuMaterial] = bytemuck::cast_slice(table.gpu_bytes());
        for (id, m) in baked.iter().enumerate() {
            h.u64(id as u64);
            // A generator or rule can resolve a material name to this byte.
            h.str(table.name(id as u8));
            h.value(&m.albedo);
            // A finish affects only lighting. As for emission, adding,
            // polishing or removing it leaves every voxel level intact.
            h.u64(u64::from(m.flags & !(voxel_engine::material::MAT_FINISH | voxel_engine::material::MAT_RELIEF)));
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
        self.hash_placements(reg, &table, &mut h)?;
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

    /// One part of one entity said anew, in the stage as it stands: what
    /// `Scene::set` does in place of composing every layer again. Where
    /// the entity and everything that stands on it are is reckoned
    /// again. (The rows that changed place, the entity's own first.)
    pub(crate) fn set_part(&mut self, row: usize, kind: &str, fields: &Fields) -> Result<Vec<usize>> {
        // (laid over the row as a layer's `over` is, so that the row is
        // field for field what composing the layers again would make it)
        self.entities[row].parts.entry(kind).overlay(fields);
        if kind != Transform::NAME {
            return Ok(vec![row]);
        }
        // (rows in an order that has each after the row it stands on:
        // the entity, then whatever stands on something already moved)
        let mut moved = vec![row];
        let mut at = 0;
        while at < moved.len() {
            let on = moved[at];
            moved.extend_from_slice(self.child_rows(Some(on)));
            at += 1;
        }
        for &r in &moved {
            let own: Transform = self.part(&self.entities[r])?.unwrap_or_default();
            self.placed[r] = WorldTransform::of(self.parents[r].map(|p| &self.placed[p]), &own);
        }
        Ok(moved)
    }
}

/// Is a definition of this kind and name among what a scene's maker
/// handed over whole? (Its effects, its kinds of particle, its
/// materials, its bodies: what a row may name without there being a row
/// of it.)
fn handed_over(built: &Prebuilt, kind: &str, name: &str) -> bool {
    handed_over_names(built, kind).iter().any(|known| known == name)
}

fn handed_over_names(built: &Prebuilt, kind: &str) -> Vec<String> {
    use crate::effects::{EffectDef, ParticleDef};
    use crate::kinds::{BodyDef, MaterialDef};
    if kind == EffectDef::NAME {
        built.effects.iter().flat_map(|effects| effects.particle_effects.iter().map(|effect| effect.name.clone())).collect()
    } else if kind == ParticleDef::NAME {
        built.effects.iter().flat_map(|effects| effects.particle_kinds.iter().map(|kind| kind.name.clone())).collect()
    } else if kind == MaterialDef::NAME {
        built.materials.iter().flat_map(|table| (1..table.len()).map(|id| table.name(id as u8).to_string())).collect()
    } else if kind == BodyDef::NAME {
        built.physics.iter().flat_map(|physics| physics.bodies.keys().cloned()).collect()
    } else {
        Vec::new()
    }
}
