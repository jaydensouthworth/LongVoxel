//! Places: layers that say where they are, and come and go.
//!
//! A layer whose header has a `region` is a place - a settlement, one
//! building site. Its rows are in the scene only while it is *resident*,
//! which is for whoever runs the scene to say as the eye comes near it
//! and leaves (`Scene::keep_resident_about`); an opened scene begins with
//! none of them resident, and none of their rows read.
//!
//! What is known of a place that is not resident is its header: its
//! name, its box, and the ids and names it defines - so that an id is
//! one thing's across the whole scene whether its place is here or not,
//! and so that a change a stronger layer makes to something of a place
//! waits for the place instead of being taken for a change to nothing.
//! The headers are kept in `places.index.ron` beside the scene's own
//! file, each with a hash of the file it was read from. The index is
//! never trusted: a place whose file is not the one its header was read
//! from is read again, the index written again, and that is said.

use crate::file::{IdText, Layer, FORMAT};
use crate::stack::Note;
use anyhow::{anyhow, Context as _, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The file the headers of a scene's places are kept in, beside the
/// scene's own.
pub const INDEX_FILE: &str = "places.index.ron";

/// A place as its header has it: what is known of it while it is not
/// resident.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlaceHead {
    pub name: String,
    /// Where it is, metres: the two corners.
    pub region: ([f64; 3], [f64; 3]),
    #[serde(default)]
    pub reach: Option<f64>,
    /// Of the file's bytes: FNV-1a, sixteen hex digits.
    pub hash: String,
    /// The ids of the entities it defines.
    pub entities: Vec<IdText>,
    /// Prefixes of generated member IDs. The full template stays unloaded
    /// until the place becomes resident.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<IdText>,
    /// The definitions it makes: (kind, name).
    pub defs: Vec<(String, String)>,
}

impl PlaceHead {
    /// The header of a place read whole.
    pub(crate) fn of(layer: &Layer, hash: u64) -> Result<PlaceHead> {
        let region = layer.region.ok_or_else(|| anyhow!("{}: a place says where it is (`region`)", layer.path.display()))?;
        Ok(PlaceHead {
            name: layer.name.clone(),
            region,
            reach: layer.reach,
            hash: format!("{hash:016x}"),
            entities: layer.entities.iter().map(|record| record.id.clone()).collect(),
            instances: layer.entities.iter().filter(|r| r.from.is_some()).map(|r| r.id.clone()).collect(),
            defs: layer.defs.iter().flat_map(|(kind, rows)| rows.iter().map(move |(name, _)| (kind.to_string(), name.to_string()))).collect(),
        })
    }

    /// How far a point is from its box, metres (0: in it).
    pub fn distance(&self, at: [f64; 3]) -> f64 {
        let (lo, hi) = self.region;
        (0..3).map(|a| (lo[a] - at[a]).max(at[a] - hi[a]).max(0.0).powi(2)).sum::<f64>().sqrt()
    }
}

/// A place of an opened scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub head: PlaceHead,
    pub file: PathBuf,
    /// Are its rows in the scene?
    pub resident: bool,
    /// What the index keeps it under: its file, from the scene's folder.
    pub(crate) key: String,
}

/// FNV-1a of a file's bytes.
pub(crate) fn hash_of(bytes: &[u8]) -> u64 {
    hash_more(0xcbf2_9ce4_8422_2325, bytes)
}

pub(crate) fn hash_more(previous: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(previous, |h, b| (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    format: u32,
    places: BTreeMap<String, PlaceHead>,
}

/// The index of a scene's places while the scene is being opened, and
/// after: the headers it was read with, and which of them were found to
/// be of other files than the ones there are.
#[derive(Default, Clone)]
pub(crate) struct PlaceIndex {
    /// The scene's folder (none: a scene that is no file's has no
    /// index).
    dir: Option<PathBuf>,
    places: BTreeMap<String, PlaceHead>,
    /// Was there a file?
    found: bool,
    /// The places the scene lists, as each is come to.
    listed: BTreeSet<String>,
    /// The places whose headers had to be read again from their files.
    again: Vec<String>,
}

impl PlaceIndex {
    /// The index kept in `dir`, if there is one that reads. (One that
    /// does not read is one that is not there: every place is read.)
    pub(crate) fn read(dir: &Path, notes: &mut Vec<Note>) -> PlaceIndex {
        let file = dir.join(INDEX_FILE);
        let mut index = PlaceIndex { dir: Some(dir.to_path_buf()), ..Default::default() };
        let Ok(text) = std::fs::read_to_string(&file) else {
            return index;
        };
        match ron::from_str::<IndexFile>(&text) {
            Ok(read) if read.format == FORMAT => {
                index.places = read.places;
                index.found = true;
            }
            Ok(read) => notes.push(Note(format!("{}: format {}: not read; every place is read for its header", file.display(), read.format))),
            Err(e) => notes.push(Note(format!("{}:{e}: not read; every place is read for its header", file.display()))),
        }
        index
    }

    /// What the index keeps a place's file under: its path from the
    /// scene's folder, with `/` between its parts whatever the system.
    pub(crate) fn key(&self, file: &Path) -> String {
        let from = self.dir.as_deref().and_then(|dir| file.strip_prefix(dir).ok()).unwrap_or(file);
        from.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
    }

    /// The header the index has of this file, if it is of the file as it
    /// is now.
    pub(crate) fn fresh(&mut self, key: &str, hash: u64) -> Option<PlaceHead> {
        let head = self.places.get(key).filter(|head| head.hash == format!("{hash:016x}"))?.clone();
        self.listed.insert(key.to_string());
        Some(head)
    }

    /// A header read from its file: the index had none of it, or one of
    /// another file.
    pub(crate) fn put(&mut self, key: &str, head: PlaceHead) {
        self.again.push(head.name.clone());
        self.listed.insert(key.to_string());
        self.places.insert(key.to_string(), head);
    }

    /// A header made anew by whoever wrote the place's file.
    pub(crate) fn written(&mut self, key: &str, head: PlaceHead) -> Result<()> {
        self.places.insert(key.to_string(), head);
        self.write()
    }

    /// Once every layer of the scene has been come to: the index is
    /// written again if it is not what the files say - a header read
    /// again, a place that is no longer listed - and that is said.
    pub(crate) fn settle(&mut self, notes: &mut Vec<Note>) {
        let gone: Vec<String> = self.places.keys().filter(|key| !self.listed.contains(*key)).cloned().collect();
        if self.again.is_empty() && gone.is_empty() {
            return;
        }
        for key in &gone {
            self.places.remove(key);
        }
        let Some(dir) = self.dir.clone() else { return };
        let file = dir.join(INDEX_FILE);
        let mut why = Vec::new();
        if !self.again.is_empty() {
            why.push(format!("read again from their files: {}", self.again.join(", ")));
        }
        if !gone.is_empty() {
            why.push(format!("no longer listed: {}", gone.join(", ")));
        }
        let said = if self.found { "was not of the files as they are" } else { "was not there" };
        match self.write() {
            Ok(()) => notes.push(Note(format!("{} {said}: made again ({})", file.display(), why.join("; ")))),
            Err(e) => notes.push(Note(format!("{} {said}, and could not be written ({e:#}): every place will be read again ({})", file.display(), why.join("; ")))),
        }
        self.found = true;
        self.again.clear();
    }

    /// The index as its file is written: a header a line, in the order
    /// of their files' names.
    pub(crate) fn text(&self) -> Result<String> {
        let mut text = String::from(
            "// The places of this scene, each as its file's header has it: written by the engine, and made again\n// whenever a place's file is not the one its line was read from. Not to be changed by hand.\n(\n",
        );
        text.push_str(&format!("    format: {FORMAT},\n    places: {{\n"));
        for (key, head) in &self.places {
            let head = ron::to_string(head).map_err(|e| anyhow!("{e}"))?;
            text.push_str(&format!("        {}: {},\n", ron::to_string(key).map_err(|e| anyhow!("{e}"))?, crate::text::canon(&head)));
        }
        text.push_str("    },\n)\n");
        Ok(text)
    }

    fn write(&self) -> Result<()> {
        let dir = self.dir.as_deref().context("a scene that is no file's keeps no index of its places")?;
        crate::write::write_file(&dir.join(INDEX_FILE), &self.text()?)
    }
}
