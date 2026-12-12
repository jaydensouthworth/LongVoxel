//! Linked groups of entities. Source rows stay separate from authored
//! scene rows. The composed stage owns the expanded rows and their bases,
//! so a normal field edit needs neither file I/O nor a full recomposition.
mod preview;
use super::{prepare, Stack, Stage};
use crate::{IdText, Layer, LayerRef, Part, Record, RefTo, Registry, Role, Scene};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    /// Relative to the layer that wrote the file field.
    pub file: PathBuf,
    /// Ordered, scene-owned layers applied after the source. Relative
    /// to the layer that supplied this field, independent of file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PathBuf>,
}

impl Template {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self {
            file: file.into(),
            patches: Vec::new(),
        }
    }

    pub(crate) fn resolved(mut self, stage: &Stage, name: &str) -> Result<Self> {
        let folder = |key| {
            stage
                .def_field_written_in(Template::NAME, name, key)
                .context("missing template source")
                .map(|file| file.parent().unwrap_or(Path::new("")))
        };
        self.file = folder("file")?.join(self.file);
        for patch in &mut self.patches {
            ensure!(
                !patch.as_os_str().is_empty(),
                "empty patch on template {name:?}"
            );
            *patch = folder("patches")?.join(&*patch);
        }
        Ok(self)
    }
}

impl Part for Template {
    const NAME: &'static str = "template";
}

/// Where an inherited entity came from. For a nested member the local
/// spelling includes every intermediate instance, e.g. "porch/torch".
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateMember {
    pub instance: IdText,
    pub local: IdText,
    pub file: Arc<PathBuf>,
    pub(crate) base: Record,
}

impl Stage {
    pub fn template_member(&self, row: usize) -> Option<&TemplateMember> {
        if self.members.is_empty() {
            return None;
        }
        self.members.get(&self.entities.get(row)?.id)
    }

    pub(crate) fn instance_base(&self, row: usize) -> Option<&Record> {
        self.template_member(row).map(|m| &m.base)
    }

    /// An authored instance and its generated rows are contiguous in the
    /// stage, even when an override reparents a member elsewhere.
    pub(crate) fn owned_rows(&self, root: usize) -> impl Iterator<Item = usize> + '_ {
        (root + 1..self.entities.len()).take_while(move |&i| self.file_rows[i] == usize::MAX)
    }
}

impl Stack {
    pub(crate) fn template_compiler<'a>(
        &'a self,
        stage: &Stage,
        reg: &'a Registry,
    ) -> Result<Compiler<'a>> {
        Compiler::new(stage, &self.templates, reg)
    }
}

/// Capture layers on first use. Restaging an unrelated edit must never
/// implicitly replace authored content, including while undoing a change.
#[derive(Default)]
pub(super) struct Sources(Mutex<HashMap<PathBuf, Arc<Layer>>>);

impl Clone for Sources {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.0.lock().expect("template cache").clone()))
    }
}

impl Sources {
    fn read(&self, file: &Path, reg: &Registry) -> Result<Arc<Layer>> {
        let mut files = self.0.lock().expect("template cache");
        if let Some(layer) = files.get(file) {
            return Ok(Arc::clone(layer));
        }
        let mut layer = Layer::read(file)?;
        prepare(&mut layer, reg)?;
        ensure!(
            layer.role == Role::Layer && layer.region.is_none(),
            "{} needs an entity layer for a template",
            file.display()
        );
        ensure!(layer.defs.is_empty() && layer.over.defs.is_empty() && layer.over.hide.is_empty(),
            "{} defines assets inside a template. Put shared definitions in the scene or a scene dependency", file.display());
        for need in &layer.needs {
            ensure!(
                reg.packs.contains_key(need.as_str()),
                "{} needs the unregistered pack {need:?}",
                file.display()
            );
        }
        let layer = Arc::new(layer);
        files.insert(file.to_path_buf(), Arc::clone(&layer));
        Ok(layer)
    }
}

impl Scene {
    pub(crate) fn instance_defaults(&self, record: &Record) -> Result<HashMap<IdText, Record>> {
        let name = record.from.as_deref().context("missing template link")?;
        let mut compiler = Compiler::new(self.stage(), &self.stack.templates, self.registry())?;
        let mut source = HashMap::new();
        compiler
            .compile(name)?
            .instantiate(&record.id, self.registry(), |r, _, _| {
                source.insert(r.id.clone(), r);
                Ok(())
            })?;
        Ok(source)
    }

    /// Inspect the source after resolving variants and nested instances.
    /// IDs are relative to the future instance.
    pub fn template_entities(&self, name: &str) -> Result<Vec<Record>> {
        let mut compiler = Compiler::new(self.stage(), &self.stack.templates, self.registry())?;
        Ok(compiler
            .compile(name)?
            .rows
            .iter()
            .map(|(r, _)| r.clone())
            .collect())
    }

    /// Prepare a linked sibling or child for the current authoring layer.
    /// The transform is local to the supplied parent.
    pub fn instantiate(
        &self,
        name: &str,
        parent: Option<crate::Id>,
        transform: crate::kinds::Transform,
    ) -> Result<(crate::Change, crate::Id)> {
        let mut compiler = Compiler::new(self.stage(), &self.stack.templates, self.registry())?;
        compiler.compile(name)?;
        let id = IdText::mint();
        let mut record = Record::new(&id.0, name)
            .instance_of(name)
            .with(&transform)?;
        record.parent = parent
            .map(|p| self.id_text(p).cloned().context("unknown instance parent"))
            .transpose()?;
        Ok((crate::Change::Add(record), id.id()?))
    }

    /// Re-read the template files used by this scene as one transaction.
    /// Keep the old sources and the last good stage if validation fails.
    pub fn reload_templates(&mut self) -> Result<()> {
        ensure!(
            !self.playing(),
            "stop play before reloading authored templates"
        );
        let old = std::mem::take(&mut self.stack.templates);
        if let Err(e) = self.restage() {
            self.stack.templates = old;
            return Err(e);
        }
        Ok(())
    }
}

/// Local references follow a record when its enclosing namespace changes.
/// A reference to an entity outside this group retains its spelling.
pub(crate) fn remap_parts(
    record: &mut Record,
    reg: &Registry,
    ids: &HashMap<IdText, IdText>,
) -> Result<()> {
    for (name, fields) in &mut record.parts.0 {
        let Some(kind) = reg.part_kind(name) else {
            continue;
        };
        if let Some(remap) = kind.remap_entities {
            remap(fields, ids)?;
        } else if let Some(refs) = kind.refs {
            let mut internal = false;
            refs(fields, &mut |r| {
                if let RefTo::Entity(id) = r {
                    internal |= ids.contains_key(&IdText(id.to_owned()));
                }
            });
            ensure!(!internal, "{name} needs an entity reference remapping function to duplicate this branch or instance a template");
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Prototype {
    pub rows: Vec<(Record, Arc<PathBuf>)>,
    pub files: BTreeSet<PathBuf>,
    pub inherits: BTreeSet<String>,
    by_id: HashMap<IdText, usize>,
}

impl Prototype {
    fn add(&mut self, row: Record, file: Arc<PathBuf>) -> Result<()> {
        ensure!(
            self.by_id.insert(row.id.clone(), self.rows.len()).is_none(),
            "{} defines template member {:?} twice",
            file.display(),
            row.id.0
        );
        self.rows.push((row, file));
        Ok(())
    }

    fn instantiate(
        &self,
        root: &IdText,
        reg: &Registry,
        mut emit: impl FnMut(Record, &IdText, Arc<PathBuf>) -> Result<()>,
    ) -> Result<()> {
        let ids: HashMap<_, _> = self
            .rows
            .iter()
            .map(|(r, _)| (r.id.clone(), IdText(format!("{root}/{}", r.id))))
            .collect();
        for (base, source) in &self.rows {
            let mut child = base.clone();
            child.id = ids[&base.id].clone();
            child.parent = Some(match &base.parent {
                None => root.clone(),
                Some(p) => ids
                    .get(p)
                    .with_context(|| {
                        format!("{} has no parent {p:?} for {}", source.display(), child.id)
                    })?
                    .clone(),
            });
            remap_parts(&mut child, reg, &ids)?;
            emit(child, &base.id, Arc::clone(source))?;
        }
        Ok(())
    }
}

/// Exercise the on-disk spelling and every game component's reference
/// remapping hook before publishing a standalone, flattened template.
pub(crate) fn validate_snapshot(path: &Path, text: &str, reg: &Registry) -> Result<()> {
    let mut layer = Layer::parse(path, text)?;
    prepare(&mut layer, reg)?;
    let path = Arc::new(path.to_owned());
    let mut prototype = Prototype::default();
    for record in layer.entities {
        prototype.add(record, Arc::clone(&path))?;
    }
    prototype.instantiate(&IdText::mint(), reg, |_, _, _| Ok(()))
}

pub(crate) struct Compiler<'a> {
    reg: &'a Registry,
    files: &'a Sources,
    paths: HashMap<String, Template>,
    compiled: HashMap<String, Arc<Prototype>>,
    visiting: Vec<String>,
    layers: Vec<PathBuf>,
}

impl<'a> Compiler<'a> {
    pub(super) fn new(stage: &Stage, files: &'a Sources, reg: &'a Registry) -> Result<Self> {
        let mut paths = HashMap::new();
        if let Some(defs) = stage.defs.get(Template::NAME) {
            for (name, fields) in defs.iter() {
                let template = fields
                    .to::<Template>()
                    .with_context(|| format!("template {name:?}"))?;
                ensure!(
                    !name.is_empty() && !template.file.as_os_str().is_empty(),
                    "template {name:?} needs a name and file"
                );
                paths.insert(name.to_owned(), template.resolved(stage, name)?);
            }
        }
        Ok(Self {
            reg,
            files,
            paths,
            compiled: HashMap::new(),
            visiting: Vec::new(),
            layers: Vec::new(),
        })
    }

    pub(crate) fn compile(&mut self, name: &str) -> Result<Arc<Prototype>> {
        if let Some(p) = self.compiled.get(name) {
            return Ok(Arc::clone(p));
        }
        let template = self
            .paths
            .get(name)
            .with_context(|| format!("unknown template {name:?}"))?
            .clone();
        ensure!(
            self.visiting.len() < 64 && !self.visiting.iter().any(|n| n == name),
            "template cycle through {:?} and {name:?}",
            self.visiting
        );
        self.visiting.push(name.to_owned());
        let mut prototype = Prototype::default();
        for path in std::iter::once(&template.file).chain(&template.patches) {
            self.layer(path, &mut prototype)
                .with_context(|| format!("template {name:?} at {}", path.display()))?;
        }
        self.visiting.pop();
        let result = Arc::new(prototype);
        self.compiled.insert(name.to_owned(), Arc::clone(&result));
        Ok(result)
    }

    fn layer(&mut self, file: &Path, prototype: &mut Prototype) -> Result<()> {
        // Also bound cycles spelled with path aliases.
        ensure!(
            self.layers.len() < 64 && !self.layers.iter().any(|f| f == file),
            "template layer cycle or nesting exceeds 64 layers at {}",
            file.display()
        );
        self.layers.push(file.to_owned());
        prototype.files.insert(file.to_owned());
        let layer = self.files.read(file, self.reg)?;
        for under in &layer.layers {
            if let LayerRef::Template(name) = under {
                let base = self.compile(name)?;
                prototype.inherits.insert(name.clone());
                prototype.files.extend(base.files.iter().cloned());
                for (row, source) in &base.rows {
                    prototype.add(row.clone(), Arc::clone(source))?;
                }
                continue;
            }
            let LayerRef::File(path) = under else {
                bail!(
                    "template {} expects File or Template layers for its variants",
                    file.display()
                )
            };
            self.layer(
                &file.parent().unwrap_or(Path::new("")).join(path),
                prototype,
            )?;
        }
        let source = Arc::new(file.to_owned());
        for record in &layer.entities {
            prototype.add(record.clone(), Arc::clone(&source))?;
        }
        for record in &layer.entities {
            if let Some(name) = &record.from {
                self.compile(name)?
                    .instantiate(&record.id, self.reg, |row, _, source| {
                        prototype.add(row, source)
                    })?;
            }
        }
        for (id, change) in layer.over.entities.iter() {
            let row = prototype
                .by_id
                .get(&IdText(id.to_owned()))
                .with_context(|| {
                    format!(
                        "template {} overrides unknown member {id:?}",
                        file.display()
                    )
                })?;
            change.apply_to(&mut prototype.rows[*row].0);
        }
        self.layers.pop();
        Ok(())
    }

    pub(crate) fn expand(
        &mut self,
        instance: &Record,
        mut emit: impl FnMut(TemplateMember) -> Result<()>,
    ) -> Result<()> {
        let name = instance.from.as_deref().context("missing template link")?;
        self.compile(name)?
            .instantiate(&instance.id, self.reg, |base, local, file| {
                emit(TemplateMember {
                    instance: instance.id.clone(),
                    local: local.clone(),
                    file,
                    base,
                })
            })
    }

    pub(super) fn expand_into(
        &mut self,
        stage: &mut Stage,
        li: usize,
        instance: &Record,
        away: &BTreeMap<IdText, usize>,
    ) -> Result<()> {
        self.expand(instance, |member| {
            let child = &member.base;
            ensure!(
                !stage.rows.contains_key(&child.id.0) && !away.contains_key(&child.id),
                "template at {} defines duplicate entity {}",
                member.file.display(),
                child.id
            );
            stage.rows.insert(child.id.0.clone(), stage.entities.len());
            stage.from.push(li);
            stage.file_rows.push(usize::MAX);
            stage.entities.push(child.clone());
            stage.members.insert(child.id.clone(), member);
            Ok(())
        })
    }
}
