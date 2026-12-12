//! Turn a composed branch into reusable source material, or take a linked
//! instance back to ordinary scene records without changing any identities.
use super::*;
use crate::change::{Restore, Slot, Was};
use crate::{Class, Layer, Role, Template};
use std::path::{Path, PathBuf};

mod edit;
pub use edit::{OverrideKey, TemplateChange, TemplateDiff};

impl Scene {
    fn fresh_template(&self, name: &str) -> Result<(usize, &Layer)> {
        ensure!(
            !name.trim().is_empty()
                && !name.contains(['/', '\\', '\0', ':'])
                && name != "."
                && name != "..",
            "choose a template name without path separators"
        );
        let layer = self.stack.target();
        self.stack.writable(layer)?;
        let owner = &self.stack.layers()[layer];
        ensure!(
            !self.stack.layers().iter().any(|l| {
                l.defs
                    .get(Template::NAME)
                    .is_some_and(|t| t.get(name).is_some())
                    || l.over
                        .defs
                        .get(Template::NAME)
                        .is_some_and(|t| t.get(name).is_some())
                    || l.over
                        .hide
                        .get(Template::NAME)
                        .is_some_and(|n| n.iter().any(|v| v == name))
            }),
            "there is already a definition or override for template {name:?}"
        );
        Ok((layer, owner))
    }

    /// Write a new snapshot of the selected hierarchy and prepare its definition.
    /// Apply the returned change before changing authoring layer. The source
    /// file is independent of the scene and survives undoing registration.
    ///
    /// The snapshot is in the selected root's coordinate system. All links in
    /// this copy are flattened, including nested variants. Entity references
    /// to the captured rows become local. Others keep their original meaning.
    pub fn export_template(&self, root: Id, name: &str) -> Result<(PathBuf, Change)> {
        ensure!(!self.playing(), "stop play before exporting a template");
        let (_, owner) = self.fresh_template(name)?;
        let mut source = Layer::new(name, Role::Layer);
        let relative = Path::new("templates").join(format!("{name}.layer.ron"));
        source.path = owner
            .path
            .parent()
            .context("the target layer has no directory")?
            .join(&relative);
        for (i, row) in self.branch_rows(root)?.into_iter().enumerate() {
            let mut record = self.stage.entities[row].clone();
            record.from = None;
            record.parts.0.retain(|(kind, _)| {
                self.registry()
                    .part_kind(kind)
                    .is_none_or(|part| part.class == Class::Authored)
            });
            if i == 0 {
                record.parent = None;
                if let Some(fields) = record.parts.get_mut(Transform::NAME) {
                    *fields = Fields::of(&Transform::default())?;
                }
            }
            source.entities.push(record);
        }
        let text = source.text(Some(self.registry()));
        crate::stack::templates::validate_snapshot(&source.path, &text, self.registry())?;
        let change = Change::Define {
            kind: Template::NAME.into(),
            name: name.to_owned(),
            fields: Fields::of(&Template::new(relative))?,
        };
        std::fs::create_dir_all(source.path.parent().unwrap())?;
        crate::write::create_file(&source.path, &text)?;
        Ok((source.path, change))
    }

    fn authoring_instance(&self, id: Id) -> Result<usize> {
        let root = self
            .row_of(id)
            .context("selected instance no longer exists")?;
        let record = &self.stage.entities[root];
        ensure!(
            record.from.is_some(),
            "{} is not a template instance",
            record.id
        );
        if let Some(owner) = self.stage.template_member(root) {
            anyhow::bail!(
                "select the enclosing instance {} to edit the complete link",
                owner.instance
            );
        }
        Ok(root)
    }

    /// Clear this layer's overrides on one member or, given an authored root,
    /// all of its inherited members. The root's own placement, other layers
    /// and running scene's live values are untouched. Apply as a single edit.
    pub fn reset_template_overrides(&self, id: Id) -> Result<Change> {
        let layer = self.stack.target();
        self.stack.writable(layer)?;
        let row = self
            .row_of(id)
            .context("selected entity no longer exists")?;
        ensure!(
            self.stage.defining_row(row).0 <= layer,
            "select the defining layer or a stronger one"
        );
        let overrides = &self.stack.layers()[layer].over.entities;
        let mut rows = Vec::new();
        let mut reset = |i: usize| {
            let name = &self.stage.entities[i].id.0;
            if overrides.get(name).is_some() {
                rows.push((Slot::Over(name.clone()), None));
            }
        };
        if self.stage.template_member(row).is_some() {
            reset(row);
        } else {
            self.stage
                .owned_rows(self.authoring_instance(id)?)
                .for_each(reset);
        }
        ensure!(!rows.is_empty(), "no template overrides in this layer");
        Ok(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        }))
    }

    /// Prepare the conversion of a complete linked instance to ordinary
    /// records in its defining layer. Keep the same stable IDs and order,
    /// including members whose parent was overridden outside this branch.
    /// Apply before the next edit, as with other prepared hierarchy changes.
    pub fn unpack_instance(&self, id: Id) -> Result<Change> {
        let root = self.authoring_instance(id)?;
        let layer = self.stack.target();
        let (origin, at) = self.stage.defining_row(root);
        ensure!(origin == layer, "unpack the instance in its defining layer");
        self.stack.writable(layer)?;
        let target = &self.stack.layers()[layer];
        let mut instance = target.entities[at].clone();
        instance.from = None;
        let mut rows = vec![(
            Slot::Entity(instance.id.0.clone()),
            Some((at, Was::Record(instance))),
        )];
        for (i, row) in self.stage.owned_rows(root).enumerate() {
            // Start at the template, including its variants. Baking the fully
            // composed row would leak stronger layers and live poses to disk.
            let mut record = self
                .stage
                .instance_base(row)
                .context("missing template member")?
                .clone();
            record.from = None;
            if let Some(over) = target.over.entities.get(&record.id.0) {
                over.apply_to(&mut record);
                rows.push((Slot::Over(record.id.0.clone()), None));
            }
            rows.push((
                Slot::Entity(record.id.0.clone()),
                Some((at + i + 1, Was::Record(record))),
            ));
        }
        Ok(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        }))
    }
}
