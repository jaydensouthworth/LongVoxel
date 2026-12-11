//! Collect the two authored tables affected by a structural transaction.
//! An inverse restores the precise positions in both tables. Member rows
//! themselves are always derived again from the pinned template source.
use super::*;
use crate::TemplateMember;

#[derive(Default)]
pub(super) struct Insert<'a> {
    records: Vec<(usize, &'a Record)>,
    over: Vec<Override<'a>>,
}

struct Override<'a> {
    at: usize,
    name: String,
    owner: Option<&'a IdText>,
    fields: &'a OverRec,
}

pub(super) enum Batch<'a> {
    Insert(Insert<'a>),
    Remove {
        names: Vec<&'a str>,
        // A Restore must erase exactly these overrides. A normal Remove
        // also erases any overrides currently owned by the removed rows.
        history: Option<HashSet<&'a str>>,
    },
}

fn positions_fit(positions: impl Iterator<Item = usize>, current: usize) -> bool {
    let mut prev = None;
    for (i, at) in positions.enumerate() {
        if at > current + i || prev.is_some_and(|last| last >= at) {
            return false;
        }
        prev = Some(at);
    }
    true
}

pub(super) fn collect<'a>(change: &'a Change, file: &Layer) -> Option<Batch<'a>> {
    let mut add = Insert::default();
    let file_len = file.entities.len();
    let over_len = file.over.entities.len();
    if let Change::Restore(history) = change {
        if history.rows.first()?.1.is_none() {
            let mut names = Vec::with_capacity(history.rows.len());
            let mut over = HashSet::new();
            for item in &history.rows {
                match item {
                    (Slot::Entity(name), None) => names.push(name.as_str()),
                    (Slot::Over(name), None) => {
                        over.insert(name.as_str());
                    }
                    _ => return None,
                }
            }
            return (!names.is_empty()).then_some(Batch::Remove {
                names,
                history: Some(over),
            });
        }
        for item in &history.rows {
            match item {
                (Slot::Entity(id), Some((at, Was::Record(record)))) if *id == record.id.0 => {
                    add.records.push((*at, record))
                }
                (Slot::Over(id), Some((at, Was::Over(fields)))) => add.over.push(Override {
                    at: *at,
                    name: id.clone(),
                    fields,
                    owner: None,
                }),
                _ => return None,
            }
        }
        add.records.sort_unstable_by_key(|&(at, _)| at);
        add.over.sort_unstable_by_key(|r| r.at);
        if add.records.is_empty()
            || !positions_fit(add.records.iter().map(|r| r.0), file_len)
            || !positions_fit(add.over.iter().map(|r| r.at), over_len)
        {
            return None;
        }
        return Some(Batch::Insert(add));
    }

    let items = match change {
        Change::Group(group) => group.as_slice(),
        _ => std::slice::from_ref(change),
    };
    if matches!(items.first()?, Change::Remove(_)) {
        let names = items
            .iter()
            .map(|item| match item {
                Change::Remove(id) => Some(id.0.as_str()),
                _ => None,
            })
            .collect::<Option<_>>()?;
        return Some(Batch::Remove {
            names,
            history: None,
        });
    }
    add.records.reserve(items.len());
    for (i, item) in items.iter().enumerate() {
        let record = match item {
            Change::Add(record) => record,
            Change::AddInstance { record, over } if record.from.is_some() => {
                for (local, edit) in over.iter() {
                    add.over.push(Override {
                        at: over_len + add.over.len(),
                        name: format!("{}/{local}", record.id),
                        owner: Some(&record.id),
                        fields: edit,
                    });
                }
                record
            }
            _ => return None,
        };
        add.records.push((file_len + i, record));
    }
    Some(Batch::Insert(add))
}

#[derive(Default)]
pub(super) struct Expanded {
    pub members: Vec<TemplateMember>,
    rows: Vec<Record>,
    ends: Vec<usize>,
}

impl Insert<'_> {
    /// A missing override target may be a stale Restore or a malformed
    /// AddInstance. Leave either case to the general transaction path.
    pub fn expand(&self, scene: &Scene) -> Result<Option<Expanded>> {
        if self.records.iter().all(|(_, r)| r.from.is_none()) {
            return Ok(self.over.is_empty().then(Expanded::default));
        }
        let mut changes = HashMap::with_capacity(self.over.len());
        for edit in &self.over {
            let key = &edit.name;
            if changes.insert(key.as_str(), edit).is_some() {
                return Ok(None);
            }
            for (kind, fields) in edit.fields.parts.iter() {
                Scene::fields_known(
                    scene.reg.part_kind(kind),
                    format_args!("the entity {key:?}, its {kind}"),
                    fields,
                )?;
            }
        }
        let mut compiler = scene.stack.template_compiler(&scene.stage, &scene.reg)?;
        let mut result = Expanded::default();
        for &(_, record) in &self.records {
            if record.from.is_some() {
                compiler.expand(record, |member| {
                    let mut row = member.base.clone();
                    if let Some(edit) = changes.remove(row.id.0.as_str()) {
                        ensure!(
                            edit.owner.is_none_or(|owner| *owner == member.instance),
                            "override for {} belongs to a different instance",
                            edit.name
                        );
                        edit.fields.apply_to(&mut row);
                    }
                    result.rows.push(row);
                    result.members.push(member);
                    Ok(())
                })?;
            }
            result.ends.push(result.rows.len());
        }
        Ok(changes.is_empty().then_some(result))
    }

    /// File order is stable, including when undo restores scattered
    /// positions. Each authored row is followed by its generated members.
    pub fn stage_rows<'a>(
        &'a self,
        scene: &Scene,
        layer: usize,
        extra: &'a Expanded,
    ) -> (Rows, Vec<(usize, &'a Record)>) {
        let before = &scene.stack.layers()[layer].entities;
        let mut slots = Vec::with_capacity(self.records.len() + extra.rows.len());
        let mut rows = Vec::with_capacity(slots.capacity());
        let mut start = 0;
        for (i, &(at, record)) in self.records.iter().enumerate() {
            let first = scene.stage.insertion_slot(layer, before.get(at - i)) + rows.len();
            slots.push(first);
            rows.push((at, record));
            if let Some(&end) = extra.ends.get(i) {
                slots.extend(first + 1..first + 1 + (end - start));
                rows.extend(extra.rows[start..end].iter().map(|row| (usize::MAX, row)));
                start = end;
            }
        }
        (Rows::new(slots.into_iter()), rows)
    }

    pub fn publish(self, file: &mut Layer) -> Saved {
        let slots = Rows::new(self.records.iter().map(|r| r.0));
        slots.insert(
            &mut file.entities,
            self.records.iter().map(|&(_, r)| r.clone()),
        );
        let positions = Rows::new(self.over.iter().map(|r| r.at));
        positions.insert(
            &mut file.over.entities.0,
            self.over.iter().map(|r| (r.name.clone(), r.fields.clone())),
        );
        self.records
            .into_iter()
            .map(|(_, r)| (Slot::Entity(r.id.0.clone()), None))
            .chain(self.over.into_iter().map(|r| (Slot::Over(r.name), None)))
            .collect()
    }
}
