//! A layer written back: the one spelling a layer's file has when a tool
//! writes it.
//!
//! The same layer is the same bytes, whoever wrote the file it was read
//! from and however: a section a line or a block of lines, a row a line,
//! an entity with more than one part a line a part; four blanks a level;
//! each value on one line in the writer's own spacing (`text::canon`).
//! So a scene opened and written with nothing changed is the file it was,
//! if a tool wrote that file - and two people's changes to it meet line
//! by line.
//!
//! What is kept is what the layer *says*, and the order it says it in:
//! sections in the format's order, and within each the rows, the parts
//! and the fields as they stand. A number is written as it was read
//! (`0.30` stays `0.30`); one that code made is the shortest that reads
//! back the same (`Fields::of`). A part of a kind this build does not
//! read is written as it was read, like any other.
//!
//! What is not kept is everything else of a file's wording: its line
//! breaks, its alignment, and its comments - but for the comments it
//! begins with, before anything it says ([`Layer::heading`]), which are
//! written back as they were. A file somebody keeps by hand, comments and
//! all, says so by its role (`Defs`), and no tool writes it.

use crate::file::{Fields, Layer, LayerRef, Over, OverRec, Record, Table};
use crate::registry::{Class, Registry};
use crate::text::canon;
use anyhow::{anyhow, Context as _, Result};
use std::path::Path;

/// A string as RON writes one.
fn quoted(text: &str) -> String {
    ron::to_string(text).unwrap_or_else(|_| format!("{text:?}"))
}

/// A row's fields, on one line.
fn row(fields: &Fields) -> String {
    let said: Vec<String> = fields.0.iter().map(|(name, value)| format!("{name}: {}", canon(value.get_ron()))).collect();
    format!("({})", said.join(", "))
}

/// A table of rows, a row a line, `pad` blanks before each.
fn rows(out: &mut String, pad: &str, table: &Table<Fields>) {
    for (name, fields) in table.iter() {
        out.push_str(&format!("{pad}{}: {},\n", quoted(name), row(fields)));
    }
}

/// A table of tables of rows: `"kind": {` and its rows under it. A kind
/// with no rows is not written.
fn tables(out: &mut String, pad: &str, defs: &Table<Table<Fields>>) {
    for (kind, table) in defs.iter().filter(|(_, table)| !table.is_empty()) {
        out.push_str(&format!("{pad}{}: {{\n", quoted(kind)));
        rows(out, &format!("{pad}    "), table);
        out.push_str(&format!("{pad}}},\n"));
    }
}

/// An entity's parts: `{}`, `{ "Kind": (..) }` for one, and for more a
/// line each.
fn parts(pad: &str, parts: &[(&str, &Fields)]) -> String {
    match parts {
        [] => "{}".to_string(),
        [(kind, fields)] => format!("{{ {}: {} }}", quoted(kind), row(fields)),
        _ => {
            let mut text = String::from("{\n");
            for (kind, fields) in parts {
                text.push_str(&format!("{pad}    {}: {},\n", quoted(kind), row(fields)));
            }
            text.push_str(&format!("{pad}}}"));
            text
        }
    }
}

fn strings(list: &[String]) -> String {
    format!("[{}]", list.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", "))
}

/// Is a part of this kind one a layer's file holds? (One that is worked
/// out as the scene runs is not; nor, until there are saves, is one that
/// only a save holds.)
fn written(reg: Option<&Registry>, kind: &str) -> bool {
    reg.and_then(|reg| reg.part_kind(kind)).is_none_or(|known| known.class == Class::Authored)
}

impl Layer {
    /// The layer as its file is written. `reg`: what says which kinds of
    /// part are a file's to hold (none: every part is written).
    pub fn text(&self, reg: Option<&Registry>) -> String {
        let mut out = String::new();
        if !self.heading.is_empty() {
            out.push_str(&self.heading);
            out.push('\n');
        }
        out.push_str("(\n");
        out.push_str(&format!("    format: {},\n    name: {},\n    role: {:?},\n", self.format, quoted(&self.name), self.role));
        if !self.needs.is_empty() {
            out.push_str(&format!("    needs: {},\n", strings(&self.needs)));
        }
        // A newly added part, an override or an unpacked template can be
        // the first use of a versioned kind in an existing layer. Preserve
        // unknown kinds and avoid running a legacy migration on new rows.
        let mut versions = self.kinds.clone();
        if let Some(reg) = reg {
            for (&name, part) in &reg.parts {
                if part.version > 1 && part.class == Class::Authored && !versions.contains_key(name)
                    && (self.entities.iter().any(|r| r.parts.get(name).is_some())
                        || self.over.entities.iter().any(|(_, o)| o.parts.get(name).is_some())) {
                    versions.insert(name.to_owned(), part.version);
                }
            }
            for (&name, def) in &reg.defs {
                if def.version > 1 && (self.defs.get(name).is_some() || self.over.defs.get(name).is_some()) {
                    versions.insert(name.to_owned(), def.version);
                }
            }
        }
        if !versions.is_empty() {
            let kinds: Vec<String> = versions.iter().map(|(kind, version)| format!("{}: {version}", quoted(kind))).collect();
            out.push_str(&format!("    kinds: {{{}}},\n", kinds.join(", ")));
        }
        if let Some(region) = &self.region {
            out.push_str(&format!("    region: Some({}),\n", canon(&ron::to_string(region).unwrap_or_default())));
        }
        if let Some(reach) = &self.reach {
            out.push_str(&format!("    reach: Some({}),\n", ron::to_string(reach).unwrap_or_default()));
        }
        if !self.layers.is_empty() {
            out.push_str("    layers: [\n");
            for under in &self.layers {
                let said = match under {
                    LayerRef::File(file) => format!("File({})", quoted(&file.to_string_lossy())),
                    LayerRef::Made { by, with } => format!("Made(by: {}, with: {})", quoted(by), canon(with.get_ron())),
                    LayerRef::Template(name) => format!("Template({})", quoted(name)),
                    LayerRef::Places(folder) => format!("Places({})", quoted(&folder.to_string_lossy())),
                };
                out.push_str(&format!("        {said},\n"));
            }
            out.push_str("    ],\n");
        }
        if self.defs.iter().any(|(_, table)| !table.is_empty()) {
            out.push_str("    defs: {\n");
            tables(&mut out, "        ", &self.defs);
            out.push_str("    },\n");
        }
        if !self.entities.is_empty() {
            out.push_str("    entities: [\n");
            for record in &self.entities {
                out.push_str(&format!("        {},\n", record_text(record, reg)));
            }
            out.push_str("    ],\n");
        }
        if !self.over.is_empty() {
            out.push_str("    over: (\n");
            over_text(&mut out, &self.over, reg);
            out.push_str("    ),\n");
        }
        if !self.extra.is_empty() {
            out.push_str("    extra: {\n");
            for (key, value) in &self.extra {
                out.push_str(&format!("        {}: {},\n", quoted(key), canon(value.get_ron())));
            }
            out.push_str("    },\n");
        }
        out.push_str(")\n");
        out
    }
}

pub(crate) fn record_text(record: &Record, reg: Option<&Registry>) -> String {
    let mut said = vec![format!("id: {}", quoted(&record.id.0))];
    if let Some(name) = &record.from {
        said.push(format!("from: {}", quoted(name)));
    }
    if !record.name.is_empty() {
        said.push(format!("name: {}", quoted(&record.name)));
    }
    if let Some(parent) = &record.parent {
        said.push(format!("parent: Some({})", quoted(&parent.0)));
    }
    if !record.tags.is_empty() {
        said.push(format!("tags: {}", strings(&record.tags)));
    }
    if record.off {
        said.push("off: true".to_string());
    }
    let held: Vec<(&str, &Fields)> = record.parts.iter().filter(|(kind, _)| written(reg, kind)).collect();
    said.push(format!("parts: {}", parts("        ", &held)));
    format!("({})", said.join(", "))
}

impl Over {
    /// Does it change nothing?
    pub fn is_empty(&self) -> bool {
        self.defs.iter().all(|(_, table)| table.is_empty()) && self.entities.is_empty() && self.hide.iter().all(|(_, names)| names.is_empty())
    }
}

impl OverRec {
    /// Does it change nothing of its entity?
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.parent.is_none() && self.off.is_none() && self.parts.is_empty() && self.without.is_empty()
    }
}

fn over_text(out: &mut String, over: &Over, reg: Option<&Registry>) {
    if over.defs.iter().any(|(_, table)| !table.is_empty()) {
        out.push_str("        defs: {\n");
        tables(out, "            ", &over.defs);
        out.push_str("        },\n");
    }
    if !over.entities.is_empty() {
        out.push_str("        entities: {\n");
        for (id, change) in over.entities.iter() {
            let mut said = Vec::new();
            if let Some(name) = &change.name {
                said.push(format!("name: Some({})", quoted(name)));
            }
            match &change.parent {
                Some(Some(parent)) => said.push(format!("parent: Some(Some({}))", quoted(&parent.0))),
                Some(None) => said.push("parent: Some(None)".to_string()),
                None => {}
            }
            if let Some(off) = change.off {
                said.push(format!("off: Some({off})"));
            }
            let held: Vec<(&str, &Fields)> = change.parts.iter().filter(|(kind, _)| written(reg, kind)).collect();
            if !held.is_empty() {
                said.push(format!("parts: {}", parts("            ", &held)));
            }
            if !change.without.is_empty() {
                said.push(format!("without: {}", strings(&change.without)));
            }
            out.push_str(&format!("            {}: ({}),\n", quoted(id), said.join(", ")));
        }
        out.push_str("        },\n");
    }
    if over.hide.iter().any(|(_, names)| !names.is_empty()) {
        out.push_str("        hide: {\n");
        for (kind, names) in over.hide.iter().filter(|(_, names)| !names.is_empty()) {
            out.push_str(&format!("            {}: {},\n", quoted(kind), strings(names)));
        }
        out.push_str("        },\n");
    }
}

/// `text` as the file at `path`: written beside it under another name,
/// and then given its name - so that the file is the old one or the new
/// one whatever happens meanwhile, and never part of either.
pub fn write_file(path: &Path, text: &str) -> Result<()> {
    write_bytes(path, text.as_bytes())
}

/// Replace a layer or generated model with a completely written sibling.
pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    publish(path, Publish::Replace, |f| Ok(std::io::Write::write_all(f, bytes)?))
}

/// Publish a complete, new source file without clobbering an existing
/// asset, even when another author chooses the same name concurrently.
pub(crate) fn create_file(path: &Path, text: &str) -> Result<()> {
    publish(path, Publish::Create, |f| Ok(std::io::Write::write_all(f, text.as_bytes())?))
}

/// Atomic slot replacement with file and (on Unix) directory durability.
pub fn write_checkpoint(path: &Path, bytes: &[u8]) -> Result<()> {
    write_checkpoint_with(path, |f| Ok(std::io::Write::write_all(f, bytes)?))
}

pub fn write_checkpoint_with(path: &Path, write: impl FnOnce(&mut std::fs::File) -> Result<()>) -> Result<()> {
    publish(path, Publish::Checkpoint, write)
}

enum Publish {
    Replace,
    Create,
    Checkpoint,
}

fn publish(path: &Path, how: Publish, write: impl FnOnce(&mut std::fs::File) -> Result<()>) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let durable = matches!(how, Publish::Checkpoint);
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| anyhow!("{} is no file's name", path.display()))?;
    let (beside, mut file) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // A checkpoint's own basename can already fill the filesystem limit.
        // The exclusive create protects a short temporary name across processes.
        let tmp = if durable {
            path.with_file_name(format!(".lv-checkpoint.{}.{n}.writing", std::process::id()))
        } else {
            path.with_file_name(format!(".{}.{}.{n}.writing", name.to_string_lossy(), std::process::id()))
        };
        if tmp == path { continue; }
        match std::fs::File::options().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("creating {}", tmp.display())),
        }
    };
    let result = write(&mut file).and_then(|()| {
        if durable { file.sync_all()?; }
        drop(file);
        if matches!(how, Publish::Create) {
            std::fs::hard_link(&beside, path)?;
            let _ = std::fs::remove_file(&beside);
        } else {
            std::fs::rename(&beside, path)?;
        }
        #[cfg(unix)]
        if durable {
            let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            std::fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    });
    if result.is_err() { let _ = std::fs::remove_file(&beside); }
    result.with_context(|| format!("writing {}", path.display()))
}
