//! Review and promote the active layer's edits to the members of a link.
//! Placement stays on the root. Drafts always use the instance base and
//! the chosen layer, never the combined live record.
use super::*;
use crate::{LayerRef, OverRec, Record, RefTo};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OverrideKey {
    Name,
    Parent,
    Enabled,
    /// An added or removed component is a single operation. A partial
    /// revert of a new component could lose a required constructor field.
    Component(String),
    Field(String, String),
}

#[derive(Clone, Debug)]
pub struct TemplateChange {
    pub id: Id,
    pub member: String,
    pub key: OverrideKey,
    /// Value with the active layer's override removed, excluding stronger layers.
    pub inherited: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct TemplateDiff {
    pub root: Id,
    pub template: String,
    pub file: PathBuf,
    pub patches: Vec<PathBuf>,
    pub layer: usize,
    pub members: usize,
    pub changes: Vec<TemplateChange>,
}

fn parent_name(parent: &Option<IdText>) -> String {
    parent
        .as_ref()
        .map_or_else(|| "/".into(), ToString::to_string)
}

impl Scene {
    fn template_root(&self, id: Id) -> Result<usize> {
        let row = self.row_of(id).context("Unknown instance")?;
        let outer = match self.stage.template_member(row) {
            Some(owner) => owner.instance.id()?,
            None => id,
        };
        self.authoring_instance(outer)
    }

    fn template_spec(&self, name: &str) -> Result<Template> {
        self.stage
            .defs
            .get(Template::NAME)
            .and_then(|d| d.get(name))
            .context("Unknown template")?
            .to::<Template>()?
            .resolved(&self.stage, name)
    }

    /// Show the whole linked instance, including nested members and
    /// members reparented outside it, for either a root or a member ID.
    pub fn template_diff(&self, id: Id) -> Result<TemplateDiff> {
        let root = self.template_root(id)?;
        let instance = &self.stage.entities[root];
        let template = instance.from.clone().context("Missing template")?;
        let spec = self.template_spec(&template)?;
        let layer = self.stack.target();
        let layers = self.stack.layers();
        let mut changes = Vec::new();
        let mut members = 0;
        for row in self.stage.owned_rows(root) {
            members += 1;
            let owner = self.stage.template_member(row).context("Missing member")?;
            let name = &owner.base.id.0;
            let Some(over) = layers[layer].over.entities.get(name) else {
                continue;
            };
            let mut base = owner.base.clone();
            for under in &layers[..layer] {
                if let Some(earlier) = under.over.entities.get(name) {
                    earlier.apply_to(&mut base);
                }
            }
            let id = base.id.id()?;
            let mut add = |key, inherited, value| {
                changes.push(TemplateChange {
                    id,
                    member: owner.local.0.clone(),
                    key,
                    inherited,
                    value,
                })
            };
            if let Some(value) = &over.name {
                add(OverrideKey::Name, base.name.clone(), value.clone());
            }
            if let Some(value) = &over.parent {
                add(
                    OverrideKey::Parent,
                    parent_name(&base.parent),
                    parent_name(value),
                );
            }
            if let Some(off) = over.off {
                add(
                    OverrideKey::Enabled,
                    (!base.off).to_string(),
                    (!off).to_string(),
                );
            }
            for (kind, fields) in over.parts.iter() {
                if let Some(defaults) = base.parts.get(kind).filter(|_| !fields.0.is_empty()) {
                    for (field, value) in &fields.0 {
                        let was = defaults.get(field).map_or("default", |v| v.get_ron());
                        add(
                            OverrideKey::Field(kind.into(), field.clone()),
                            was.into(),
                            value.get_ron().into(),
                        );
                    }
                } else {
                    add(
                        OverrideKey::Component(kind.into()),
                        if base.parts.get(kind).is_some() {
                            "present"
                        } else {
                            "absent"
                        }
                        .into(),
                        "added".into(),
                    );
                }
            }
            for kind in &over.without {
                add(
                    OverrideKey::Component(kind.clone()),
                    "present".into(),
                    "removed".into(),
                );
            }
        }
        Ok(TemplateDiff {
            root: instance.id.id()?,
            template,
            file: spec.file,
            patches: spec.patches,
            layer,
            members,
            changes,
        })
    }

    /// Drop one local override. An inverse restores its value and exact
    /// position, including when this was the member's final override.
    pub fn revert_template_change(&self, id: Id, key: &OverrideKey) -> Result<Change> {
        let row = self.row_of(id).context("Missing member")?;
        let member = self
            .stage
            .template_member(row)
            .context("Choose a linked member")?;
        let name = &member.base.id.0;
        let layer = self.stack.target();
        self.stack.writable(layer)?;
        let (at, (_, over)) = self.stack.layers()[layer]
            .over
            .entities
            .0
            .iter()
            .enumerate()
            .find(|(_, (key, _))| key == name)
            .context("Member has no overrides here")?;
        let mut edited = over.clone();
        match key {
            OverrideKey::Name => edited.name = None,
            OverrideKey::Parent => edited.parent = None,
            OverrideKey::Enabled => edited.off = None,
            OverrideKey::Component(kind) => {
                edited.parts.remove(kind);
                edited.without.retain(|i| i != kind);
            }
            OverrideKey::Field(kind, field) => {
                let fields = edited
                    .parts
                    .get_mut(kind)
                    .context("No local component changes")?;
                fields.remove(field).context("No local field change")?;
                if fields.0.is_empty() {
                    edited.parts.remove(kind);
                }
            }
        }
        ensure!(*over != edited, "No local change to revert");
        let keep = (!edited.is_empty()).then_some((at, Was::Over(edited)));
        Ok(self.template_restore(layer, vec![(Slot::Over(name.clone()), keep)]))
    }

    fn template_restore(&self, layer: usize, rows: Vec<(Slot, Option<(usize, Was)>)>) -> Change {
        Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        })
    }

    /// Register a named, linked variant and switch this instance to it.
    /// The new source contains only this layer's member edits. Keep the
    /// returned change together so registration, switching and clearing
    /// the moved edits undo in a single step. Like an exported template,
    /// the portable source file remains available after undo.
    pub fn template_variant(&self, id: Id, name: &str) -> Result<(PathBuf, Change)> {
        ensure!(
            !self.playing(),
            "Stop play before creating a prefab variant"
        );
        let (layer, owner) = self.fresh_template(name)?;
        let root = self.template_root(id)?;
        let (origin, at) = self.stage.defining_row(root);
        ensure!(
            origin == layer,
            "Select the instance's defining layer to change its prefab"
        );
        let mut instance = owner.entities[at].clone();
        let base = instance
            .from
            .replace(name.to_owned())
            .context("Missing template")?;
        let mut source = Layer::new(name, Role::Layer);
        source.layers.push(LayerRef::Template(base));
        let relative = Path::new("templates").join(format!("{name}.layer.ron"));
        source.path = owner
            .path
            .parent()
            .context("No scene folder")?
            .join(&relative);
        let mut rows = vec![
            (
                Slot::Def(Template::NAME.into(), name.into()),
                Some((
                    usize::MAX,
                    Was::Fields(Fields::of(&Template::new(relative))?),
                )),
            ),
            (
                Slot::Entity(instance.id.0.clone()),
                Some((at, Was::Record(instance))),
            ),
        ];
        self.collect_member_changes(root, &mut source, &mut rows)?;
        self.publish_template_layer(source, rows)
    }

    /// Apply this instance's local member overrides to the named prefab
    /// in the active layer. Use a new patch so other scenes using the
    /// same source file stay unchanged. Linked variants inherit it. A
    /// successful operation writes the patch and returns a single edit
    /// for registration and removal of the promoted instance overrides.
    pub fn share_template_changes(&self, id: Id) -> Result<(PathBuf, Change)> {
        ensure!(!self.playing(), "Stop play before sharing prefab edits");
        let root = self.template_root(id)?;
        let name = self.stage.entities[root]
            .from
            .as_deref()
            .context("Missing template")?;
        let layer = self.stack.target();
        self.stack.writable(layer)?;
        let layers = self.stack.layers();
        let owner = &layers[layer];
        let folder = owner.path.parent().context("Missing template directory")?;
        let mut source = Layer::new(name, Role::Layer);
        let relative =
            Path::new("templates").join(format!("edit-{}.layer.ron", &IdText::mint().0[1..]));
        source.path = folder.join(&relative);
        let mut rows = Vec::new();
        self.collect_member_changes(root, &mut source, &mut rows)?;
        ensure!(
            !source.over.entities.is_empty(),
            "No member edits to share from this layer"
        );
        // A patch list is a normal definition field. Do not silently copy
        // stronger layer opinions into a weaker file.
        let def = |l: &Layer| {
            l.defs
                .get(Template::NAME)
                .is_some_and(|defs| defs.get(name).is_some())
        };
        ensure!(
            layers[..=layer].iter().any(def),
            "Select the defining layer or a stronger one"
        );
        ensure!(
            !layers[layer + 1..].iter().any(|l| l
                .over
                .defs
                .get(Template::NAME)
                .is_some_and(|defs| defs.get(name).is_some())),
            "A stronger layer already edits this prefab definition"
        );
        let template = self.template_spec(name)?;
        let mut patches = Vec::new();
        for file in template.patches {
            if let Ok(local) = file.strip_prefix(folder) {
                patches.push(local.to_owned());
            } else {
                patches.push(relative_path(folder, &file)?);
            }
        }
        patches.push(relative);
        let (slot, defs) = if def(owner) {
            (Slot::Def(Template::NAME.into(), name.into()), &owner.defs)
        } else {
            (
                Slot::OverDef(Template::NAME.into(), name.into()),
                &owner.over.defs,
            )
        };
        let (at, mut fields) = defs
            .get(Template::NAME)
            .and_then(|defs| defs.iter().enumerate().find(|(_, (n, _))| *n == name))
            .map(|(at, (_, f))| (at, f.clone()))
            .unwrap_or((usize::MAX, Fields::default()));
        fields.set("patches", crate::file::raw_of(&patches)?);
        rows.push((slot, Some((at, Was::Fields(fields)))));
        self.publish_template_layer(source, rows)
    }

    fn publish_template_layer(
        &self,
        source: Layer,
        rows: Vec<(Slot, Option<(usize, Was)>)>,
    ) -> Result<(PathBuf, Change)> {
        let text = source.text(Some(self.registry()));
        let copy = Layer::parse(&source.path, &text)?;
        ensure!(copy.layers == source.layers, "Invalid template links");
        std::fs::create_dir_all(source.path.parent().context("No template folder")?)?;
        crate::write::create_file(&source.path, &text)?;
        Ok((
            source.path,
            self.template_restore(self.stack.target(), rows),
        ))
    }

    fn collect_member_changes(
        &self,
        root: usize,
        source: &mut Layer,
        rows: &mut Vec<(Slot, Option<(usize, Was)>)>,
    ) -> Result<()> {
        let owner = &self.stack.layers()[self.stack.target()];
        let instance = &self.stage.entities[root].id;
        let members = self
            .stage
            .owned_rows(root)
            .filter_map(|r| self.stage.template_member(r))
            .collect::<Vec<_>>();
        let ids = members
            .iter()
            .map(|m| (m.base.id.clone(), m.local.clone()))
            .collect::<HashMap<_, _>>();
        for member in members {
            let name = &member.base.id.0;
            let Some(over) = owner.over.entities.get(name) else {
                continue;
            };
            let mut moved = over.clone();
            if let Some(parent) = &over.parent {
                let parent = parent.as_ref().context("A detached member cannot be shared. Reattach it to its instance or revert its parent")?;
                moved.parent = Some(if parent == instance {
                    None
                } else {
                    Some(
                        ids.get(parent)
                            .with_context(|| {
                                format!("The parent of {name} belongs outside this instance")
                            })?
                            .clone(),
                    )
                });
            }
            self.localize_parts(&member.base, instance, &ids, &mut moved)?;
            source.over.entities.0.push((member.local.0.clone(), moved));
            // Lower instance overrides still win over the new shared
            // value. Keep any fields needed to protect the local result.
            let mut inherited = member.base.clone();
            over.apply_to(&mut inherited);
            for lower in &self.stack.layers()[..self.stack.target()] {
                if let Some(earlier) = lower.over.entities.get(name) {
                    earlier.apply_to(&mut inherited);
                }
            }
            let mut keep = over.clone();
            keep.name = keep.name.filter(|n| n != &inherited.name);
            keep.parent = keep.parent.filter(|p| p != &inherited.parent);
            keep.off = keep.off.filter(|&b| b != inherited.off);
            keep.without
                .retain(|kind| inherited.parts.get(kind).is_some());
            keep.parts.0.retain_mut(|(kind, fields)| {
                let Some(part) = inherited.parts.get(kind) else {
                    return true;
                };
                fields.0.retain(|(k, v)| part.get(k) != Some(v.as_ref()));
                !fields.0.is_empty()
            });
            if keep == *over {
                continue;
            }
            let restore = if keep.is_empty() {
                None
            } else {
                let at = owner
                    .over
                    .entities
                    .0
                    .iter()
                    .position(|(n, _)| n == name)
                    .unwrap();
                Some((at, Was::Over(keep)))
            };
            rows.push((Slot::Over(name.clone()), restore));
        }
        Ok(())
    }

    fn localize_parts(
        &self,
        base: &Record,
        instance: &IdText,
        ids: &HashMap<IdText, IdText>,
        moved: &mut OverRec,
    ) -> Result<()> {
        // Decode complete components before calling reference hooks. Reduce
        // them back to the fields this layer actually wrote, even for edits
        // equal to inherited values. Reject an external reference whose
        // spelling would be captured by a local name on instantiation.
        let mut copy = base.clone();
        moved.apply_to(&mut copy);
        copy.parts
            .0
            .retain(|(kind, _)| moved.parts.get(kind).is_some());
        for (kind, data) in copy.parts.iter() {
            if let Some(refs) = self.registry().part_kind(kind).and_then(|p| p.refs) {
                let mut conflict = None;
                refs(data, &mut |r| {
                    if let RefTo::Entity(name) = r {
                        let id = IdText(name.to_owned());
                        if id == *instance
                            || (!ids.contains_key(&id) && ids.values().any(|v| v == &id))
                        {
                            conflict = Some(id);
                        }
                    }
                });
                if let Some(id) = conflict {
                    anyhow::bail!(
                        "{kind} on {} refers to {id}, which cannot be shared under this name",
                        base.id
                    );
                }
            }
        }
        remap_parts(&mut copy, self.registry(), ids)?;
        for (kind, edits) in &mut moved.parts.0 {
            let part = copy
                .parts
                .get(kind)
                .context("Missing overridden component")?;
            for (field, value) in &mut edits.0 {
                *value = part
                    .get(field)
                    .with_context(|| format!("Cannot localize {kind}.{field}"))?
                    .to_owned();
            }
        }
        Ok(())
    }
}

fn relative_path(folder: &Path, file: &Path) -> Result<PathBuf> {
    let source = file.canonicalize()?;
    let dest = folder.canonicalize()?;
    let mut up = PathBuf::new();
    for ancestor in dest.ancestors() {
        if let Ok(local) = source.strip_prefix(ancestor) {
            return Ok(up.join(local));
        }
        up.push("..");
    }
    anyhow::bail!("The prefab patch and target layer need a common directory")
}
