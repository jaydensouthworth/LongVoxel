//! Copy the links and authored differences of a template instance.
//! Flattening generated children would create a second copy on reopen.
use super::*;
use crate::{OverRec, Record, Table};
use std::collections::HashSet;

impl Scene {
    pub(super) fn duplicate_instances(
        &self,
        mut rows: Vec<usize>,
        roots: &[usize],
    ) -> Result<(Change, Vec<Id>)> {
        let entities = self.stage.entities();
        let instances: HashSet<_> = rows
            .iter()
            .filter_map(|&i| entities[i].from.as_ref().map(|_| entities[i].id.0.as_str()))
            .collect();
        // A member's parent can have been overridden. Its link still
        // belongs to the original instance even when parented outside it.
        // For a nested template copied on its own, choose that instance as
        // the outermost copied link. A normal member copied on its own can
        // be edited independently as an ordinary authored entity.
        let owner = |i: usize| -> Option<&str> {
            let member = self.stage.template_member(i)?;
            let id = &entities[i].id.0;
            let mut prefix = member.instance.0.len();
            while prefix < id.len() {
                if instances.contains(&id[..prefix]) {
                    return Some(&id[..prefix]);
                }
                prefix += id[prefix + 1..]
                    .find('/')
                    .map_or(id.len() - prefix, |n| n + 1);
            }
            None
        };
        let mut selected: HashSet<_> = rows.iter().copied().collect();
        let mut checked = HashSet::new();
        for at in 0..rows.len() {
            let row = rows[at];
            if entities[row].from.is_none() {
                continue;
            }
            let start = self.stage.template_member(row).map_or(row, |m| {
                self.stage.row(&m.instance.0).expect("instance owner")
            });
            if checked.insert(start) {
                for i in self.stage.owned_rows(start) {
                    if owner(i).is_some() && selected.insert(i) {
                        rows.push(i);
                    }
                }
            }
        }
        let mut ids = HashMap::new();
        for &i in &rows {
            if owner(i).is_none() {
                ids.insert(entities[i].id.clone(), IdText::mint());
            }
        }
        for &i in &rows {
            if let Some(name) = owner(i) {
                let suffix = &entities[i].id.0[name.len()..];
                let copy = &ids[&IdText(name.to_owned())];
                ids.insert(entities[i].id.clone(), IdText(format!("{copy}{suffix}")));
            }
        }

        // When lifting a nested instance out of its enclosing template,
        // compare against the inner source. The outer variant's choices
        // become explicit overrides on this independent copy.
        let mut lifted = HashMap::new();
        for &i in &rows {
            if entities[i].from.is_some()
                && self.stage.template_member(i).is_some()
                && owner(i).is_none()
            {
                lifted.extend(self.instance_defaults(&entities[i])?);
            }
        }
        let mut edits: HashMap<&str, Table<OverRec>> = HashMap::new();
        for &i in &rows {
            let Some(name) = owner(i) else { continue };
            let row = &entities[i];
            let base = lifted
                .get(&row.id)
                .or_else(|| self.stage.instance_base(i))
                .expect("linked member");
            let mut over = OverRec::default();
            // Preserve explicit edits even if equal to the current source.
            let opinions = self
                .stack
                .layers()
                .iter()
                .chain([&self.stack.live])
                .filter_map(|l| l.over.entities.get(&row.id.0))
                .collect::<Vec<_>>();
            if row.name != base.name || opinions.iter().any(|o| o.name.is_some()) {
                over.name = Some(row.name.clone());
            }
            if row.off != base.off || opinions.iter().any(|o| o.off.is_some()) {
                over.off = Some(row.off);
            }
            if row.parent != base.parent || opinions.iter().any(|o| o.parent.is_some()) {
                over.parent = Some(row.parent.as_ref().map(|p| ids.get(p).unwrap_or(p).clone()));
            }
            // Remap whole components before reducing them to sparse fields.
            // A reference hook may need other required fields to decode.
            let mut copy = row.clone();
            remap_parts(&mut copy, self.registry(), &ids)?;
            for (kind, fields) in row.parts.iter() {
                let Some(weaker) = base.parts.get(kind) else {
                    *over.parts.entry(kind) = copy.parts.get(kind).unwrap().clone();
                    continue;
                };
                let mut values = Fields::default();
                for (field, value) in &fields.0 {
                    let said = opinions
                        .iter()
                        .any(|o| o.parts.get(kind).is_some_and(|f| f.get(field).is_some()));
                    if said || weaker.get(field) != Some(value.as_ref()) {
                        let mapped = copy.parts.get(kind).unwrap().get(field).unwrap();
                        values.set(field, mapped.to_owned());
                    }
                }
                if !values.0.is_empty() {
                    *over.parts.entry(kind) = values;
                }
            }
            for (kind, _) in base.parts.iter() {
                if row.parts.get(kind).is_none() {
                    over.without.push(kind.to_owned());
                }
            }
            if !over.is_empty() {
                let local = &row.id.0[name.len() + 1..];
                edits
                    .entry(name)
                    .or_default()
                    .0
                    .push((local.to_owned(), over));
            }
        }

        let mut changes = Vec::new();
        for (at, i) in rows.into_iter().enumerate() {
            if owner(i).is_some() {
                continue;
            }
            let original = &entities[i];
            let mut record: Record = original.clone();
            if record.name.is_empty() {
                record.name.clone_from(&original.id.0);
            }
            if at < roots.len() {
                record.name.push_str(" copy");
            }
            record.id = ids[&original.id].clone();
            if let Some(p) = original.parent.as_ref().and_then(|p| ids.get(p)) {
                record.parent = Some(p.clone());
            }
            remap_parts(&mut record, self.registry(), &ids)?;
            changes.push(match edits.remove(original.id.0.as_str()) {
                Some(over) => Change::AddInstance { record, over },
                None => Change::Add(record),
            });
        }
        let copies = roots
            .iter()
            .map(|&row| ids[&entities[row].id].id())
            .collect::<Result<Vec<_>>>()?;
        Ok((Change::Group(changes), copies))
    }
}
