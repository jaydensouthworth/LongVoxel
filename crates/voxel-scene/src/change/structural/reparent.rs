//! Move a branch without replacing unrelated scene entities or rebuilding
//! the full placement and light lists.
use super::motion::{Motion, Updated};
use super::*;

fn root_name(change: &Change) -> Option<&str> {
    match change {
        Change::Reparent { id, .. } => Some(&id.0),
        Change::Group(items) => {
            let (Change::Reparent { id, .. }, rest) = items.split_first()? else {
                return None;
            };
            rest.iter()
                .all(|edit| {
                    matches!(edit,
                        Change::Set { target: Target::Entity(r), kind, value: Some(_), .. } |
                        Change::SetPart { target: Target::Entity(r), kind, fields: Some(_) }
                        if r == id && kind == Transform::NAME
                    )
                })
                .then_some(&id.0)
        }
        Change::Restore(saved) if saved.component.is_none() => match saved.rows.as_slice() {
            [(Slot::Entity(name), Some((_, Was::Record(_))))] | [(Slot::Over(name), _)] => {
                Some(name)
            }
            _ => None,
        },
        _ => None,
    }
}

struct Branch {
    record: Record,
    local: Option<Transform>,
    parent: Option<usize>,
    motion: Motion,
}

impl Scene {
    pub(super) fn apply_parent(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
        let Some(name) = root_name(change) else {
            return Ok(None);
        };
        let Some(row) = self.stage.row(name) else {
            return Ok(None);
        };
        if self.stage.defining_row(row).0 > layer
            || self.stack.places().any(|(_, p)| !p.resident)
            || !self.indexed_record(&self.stage.entities[row])
        {
            return Ok(None);
        }
        let [before, _] = self.component_rows(layer, row, name);
        if let Change::Restore(saved) = change {
            let (slot, old) = &saved.rows[0];
            // Out-of-order history can change the location of a definition
            // or restore components unrelated to its parent and pose.
            if *slot != before.0
                || (matches!(slot, Slot::Entity(_))
                    && before.1.as_ref().map(|v| v.0) != old.as_ref().map(|v| v.0))
                || !component::only_component(&before.1, old, Transform::NAME, true)
            {
                return Ok(None);
            }
        }
        self.stack.writable(layer)?;
        let dirty = self.stack.dirty().contains(&layer);
        let result = (|| {
            match change {
                Change::Restore(saved) => self.put_component_rows(layer, &saved.rows)?,
                _ => self.put(change, layer)?,
            }
            self.prepare_parent(row)
        })();
        let branch = match result {
            Ok(Some(branch)) => branch,
            other => {
                self.put_component_rows(layer, std::slice::from_ref(&before))?;
                self.stack.set_dirty(layer, dirty);
                return other.map(|_| None);
            }
        };
        self.publish_parent(branch);
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows: vec![before],
            component: None,
        })))
    }

    fn prepare_parent(&self, row: usize) -> Result<Option<Branch>> {
        let stage = &self.stage;
        let record = self.stack.resolve_record(stage, row);
        if record.parent == stage.entities[row].parent || !self.indexed_record(&record) {
            return Ok(None);
        }
        let parent = record
            .parent
            .as_ref()
            .map(|p| {
                stage.row(&p.0).with_context(|| {
                    format!(
                        "{} stands on \"{p}\", and there is no such entity",
                        record.id
                    )
                })
            })
            .transpose()?;
        stage.check_parent(row, parent)?;
        let local = stage.part::<Transform>(&record)?;
        let pose = WorldTransform::of(
            parent.map(|p| &stage.placed[p]),
            local.as_ref().unwrap_or(&Transform::default()),
        );
        let active = !record.off && parent.is_none_or(|p| stage.in_use[p]);
        let roots = vec![Updated { row, pose, active }];
        let Some(motion) = self.prepare_motion(roots, active, None)? else {
            return Ok(None);
        };
        Ok(Some(Branch {
            record,
            local,
            parent,
            motion,
        }))
    }

    /// All fallible work, including revoxelising models and validating
    /// newly enabled lights, has completed before any live entities move.
    fn publish_parent(&mut self, branch: Branch) {
        let Branch {
            record,
            local,
            parent,
            motion,
        } = branch;
        let root = motion.members[0];
        let row = root.row;
        let id = self.stage.id(row);
        let e = self.entities.by_id(id).expect("existing root");
        let toggled = root.active != self.stage.in_use[row];
        // A populated subtree contributes exactly one to each direct parent.
        // Transfer that contribution before changing individual memberships.
        if self.hand_targets.contains(&id) {
            if let Some(p) = self.stage.parents[row] {
                self.hand_targets.remove(&self.stage, p);
            }
            if let Some(p) = parent {
                self.hand_targets.add(&self.stage, p);
            }
        }
        self.stage.move_parent(row, parent);
        self.stage.entities[row] = record;
        if let Some(p) = parent {
            let parent = self
                .entities
                .by_id(self.stage.id(p))
                .expect("existing parent");
            self.entities.insert(e, Parent(parent));
        } else {
            self.entities.remove::<Parent>(e);
        }
        if let Some(local) = local {
            self.entities.insert(e, local);
        } else {
            self.entities.remove::<Transform>(e);
        }
        self.publish_motion(motion, toggled.then_some(root.active));
    }
}
