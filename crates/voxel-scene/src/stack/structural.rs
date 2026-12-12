//! Splice a set of rows once, keeping every index in authored order.
use super::*;

/// Original positions on deletion, final positions on insertion. A copied
/// branch is contiguous. Restoring one can leave unrelated rows between
/// its members, including a parent filed after its own children.
pub(crate) struct Rows(Vec<usize>);

impl Rows {
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().copied()
    }

    pub fn new(slots: impl Iterator<Item = usize>) -> Self {
        let positions: Vec<_> = slots.collect();
        debug_assert!(positions.windows(2).all(|w| w[0] < w[1]));
        Self(positions)
    }

    fn contiguous(&self) -> bool {
        self.0
            .last()
            .is_none_or(|last| last + 1 == self.0[0] + self.0.len())
    }

    pub fn insert<T>(&self, dst: &mut Vec<T>, mut values: impl ExactSizeIterator<Item = T>) {
        assert_eq!(values.len(), self.0.len());
        let Some(&first) = self.0.first() else { return };
        if first == dst.len() {
            dst.extend(values);
        } else if self.0.len() == 1 {
            dst.insert(first, values.next().unwrap());
        } else if self.contiguous() {
            dst.splice(first..first, values);
        } else {
            let mut old = dst.split_off(first).into_iter();
            dst.reserve(old.len() + self.0.len());
            for (&slot, item) in self.0.iter().zip(values) {
                dst.extend(old.by_ref().take(slot - dst.len()));
                dst.push(item);
            }
            dst.extend(old);
        }
    }

    pub fn take<T>(&self, dst: &mut Vec<T>) -> Vec<T> {
        let Some(&first) = self.0.first() else {
            return Vec::new();
        };
        if self.contiguous() {
            return dst.drain(first..first + self.0.len()).collect();
        }
        let mut at = first;
        let mut slots = self.0.iter().copied().peekable();
        let mut result = Vec::with_capacity(self.0.len());
        result.extend(dst.extract_if(first..=*self.0.last().unwrap(), |_| {
            let remove = slots.next_if_eq(&at).is_some();
            at += 1;
            remove
        }));
        result
    }

    fn discard<T>(&self, dst: &mut Vec<T>) {
        if self.contiguous() {
            let first = self.0[0];
            dst.drain(first..first + self.0.len());
        } else {
            self.take(dst);
        }
    }
}

/// Most row changes shift a suffix by a constant offset. Only scattered
/// changes need a lookup table in the interval between the first and last
/// changed positions.
struct Shift<const ADD: bool> {
    first: usize,
    end: usize,
    count: usize,
    between: Vec<usize>,
}

impl<const ADD: bool> Shift<ADD> {
    fn new(rows: &Rows) -> Self {
        let first = rows.0[0];
        let count = rows.0.len();
        let end = rows.0.last().unwrap() + 1;
        let mut between = Vec::new();
        if !rows.contiguous() {
            between.reserve(end - first);
            let mut slots = rows.0.iter().copied().peekable();
            let mut next = first;
            for at in first..end {
                if slots.next_if_eq(&at).is_some() {
                    if !ADD {
                        between.push(usize::MAX);
                    }
                } else if ADD {
                    between.push(at);
                } else {
                    between.push(next);
                    next += 1;
                }
            }
        }
        Self {
            first,
            end: if ADD { end - count } else { end },
            count,
            between,
        }
    }

    #[inline]
    fn adjust(&self, row: &mut usize) {
        if self.between.is_empty() {
            let by = usize::from(*row >= self.first) * self.count;
            if ADD {
                *row += by;
            } else {
                *row -= by;
            }
        } else if *row >= self.end {
            if ADD {
                *row += self.count;
            } else {
                *row -= self.count;
            }
        } else if *row >= self.first {
            *row = self.between[*row - self.first];
        }
    }

    fn sorted(&self, rows: &mut Vec<usize>) {
        if rows.last().is_none_or(|&r| r < self.first) {
            return;
        }
        let pivot = rows.partition_point(|&r| r < self.first);
        if self.between.is_empty() {
            if !ADD {
                let removed = rows[pivot..].partition_point(|&r| r < self.end);
                rows.drain(pivot..pivot + removed);
            }
            for r in &mut rows[pivot..] {
                if ADD {
                    *r += self.count;
                } else {
                    *r -= self.count;
                }
            }
        } else {
            rows[pivot..].iter_mut().for_each(|r| self.adjust(r));
            if !ADD {
                rows.retain(|&r| r != usize::MAX);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Added<'a> {
    pub record: &'a Record,
    pub file_row: usize,
    pub id: Id,
    pub parent: Option<Id>,
    pub pose: WorldTransform,
    pub active: bool,
}

impl Stage {
    pub(crate) fn check_parent(&self, row: usize, parent: Option<usize>) -> Result<()> {
        let mut at = parent;
        while let Some(p) = at {
            ensure!(
                p != row,
                "the entities would stand on one another in a ring at \"{}\"",
                self.entities[p].id
            );
            at = self.parents[p];
        }
        Ok(())
    }

    /// Row numbers and sibling order follow the file even after reparenting.
    pub(crate) fn move_parent(&mut self, row: usize, parent: Option<usize>) {
        if self.parents[row] == parent {
            return;
        }
        let old = self.parents[row].map(|p| self.ids[p]);
        let siblings = match old {
            Some(id) => self.children.get_mut(&id).expect("existing parent"),
            None => &mut self.roots,
        };
        siblings.remove(siblings.binary_search(&row).expect("existing child"));
        if let Some(id) = old.filter(|_| siblings.is_empty()) {
            self.children.remove(&id);
        }
        self.parents[row] = parent;
        let siblings = match parent {
            Some(p) => self.children.entry(self.ids[p]).or_default(),
            None => &mut self.roots,
        };
        siblings.insert(siblings.partition_point(|&r| r < row), row);
    }

    fn shift<const ADD: bool>(&mut self, slots: &Rows) {
        let shift = Shift::<ADD>::new(slots);
        if shift.first < self.entities.len() {
            self.rows.values_mut().for_each(|r| shift.adjust(r));
            self.number_rows.values_mut().for_each(|r| shift.adjust(r));
            self.parents
                .iter_mut()
                .flatten()
                .for_each(|r| shift.adjust(r));
        } else {
            return;
        }
        self.children.retain(|_, rows| {
            shift.sorted(rows);
            !rows.is_empty()
        });
        shift.sorted(&mut self.roots);
        shift.sorted(&mut self.effects_rows);
    }

    fn file_positions(&mut self, layer: usize, mut at: usize, first: usize) {
        let end = self.from.partition_point(|&owner| owner <= layer);
        for row in &mut self.file_rows[first..end] {
            if *row != usize::MAX {
                *row = at;
                at += 1;
            }
        }
    }

    /// Before the next authored row or after the last member of this layer.
    pub(crate) fn insertion_slot(&self, layer: usize, next: Option<&Record>) -> usize {
        match next {
            Some(row) => self.rows[&row.id.0],
            None => self.from.partition_point(|&l| l <= layer),
        }
    }

    pub(crate) fn insert_rows(
        &mut self,
        layer: usize,
        slots: &Rows,
        added: &[Added<'_>],
        members: Vec<templates::TemplateMember>,
    ) {
        self.shift::<true>(slots);
        for member in members {
            self.members.insert(member.base.id.clone(), member);
        }
        for (&row, item) in slots.0.iter().zip(added) {
            self.rows.insert(item.record.id.0.clone(), row);
            self.number_rows.insert(item.id, row);
        }
        slots.insert(
            &mut self.entities,
            added.iter().map(|item| item.record.clone()),
        );
        slots.insert(&mut self.from, std::iter::repeat_n(layer, added.len()));
        slots.insert(&mut self.file_rows, added.iter().map(|item| item.file_row));
        slots.insert(&mut self.ids, added.iter().map(|item| item.id));
        slots.insert(
            &mut self.parents,
            added
                .iter()
                .map(|item| item.parent.map(|id| self.number_rows[&id])),
        );
        slots.insert(&mut self.placed, added.iter().map(|item| item.pose));
        slots.insert(&mut self.in_use, added.iter().map(|item| item.active));
        self.file_positions(layer, added[0].file_row, slots.0[0]);
        let mut effects = Vec::new();
        for (&row, item) in slots.0.iter().zip(added) {
            let siblings = match item.parent {
                Some(id) => self.children.entry(id).or_default(),
                None => &mut self.roots,
            };
            if siblings.last().is_none_or(|&r| r < row) {
                siblings.push(row);
            } else {
                siblings.insert(siblings.partition_point(|&r| r < row), row);
            }
            if item.record.parts.get(crate::effects::Light::NAME).is_some() {
                effects.push(row);
            }
        }
        let positions = Rows::new(
            effects
                .iter()
                .enumerate()
                .map(|(i, &row)| self.effects_rows.partition_point(|&r| r < row) + i),
        );
        positions.insert(&mut self.effects_rows, effects.into_iter());
    }

    /// All descendants of each removed row must be part of the same batch.
    pub(crate) fn remove_rows(&mut self, layer: usize, slots: &Rows) {
        // Undoing an append only changes the immediate parents and roots.
        // No surviving entity gets a new row number.
        let first = slots.0[0];
        let file_start = self.file_rows[first];
        debug_assert_ne!(file_start, usize::MAX);
        let suffix = first + slots.0.len() == self.entities.len();
        if suffix {
            self.roots
                .truncate(self.roots.partition_point(|&r| r < first));
            self.effects_rows
                .truncate(self.effects_rows.partition_point(|&r| r < first));
        }
        for &row in &slots.0 {
            if suffix {
                if let Some(p) = self.parents[row].filter(|&p| p < first) {
                    let parent = self.id(p);
                    if let Some(siblings) = self.children.get_mut(&parent) {
                        siblings.truncate(siblings.partition_point(|&r| r < first));
                        if siblings.is_empty() {
                            self.children.remove(&parent);
                        }
                    }
                }
            }
            let id = self.id(row);
            if self.file_rows[row] == usize::MAX {
                self.members.remove(&self.entities[row].id);
            }
            self.children.remove(&id);
            self.rows.remove(&self.entities[row].id.0);
            self.number_rows.remove(&id);
        }
        slots.discard(&mut self.entities);
        slots.discard(&mut self.from);
        slots.discard(&mut self.file_rows);
        slots.discard(&mut self.ids);
        slots.discard(&mut self.parents);
        slots.discard(&mut self.placed);
        slots.discard(&mut self.in_use);
        self.shift::<false>(slots);
        self.file_positions(layer, file_start, first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_rows_and_parallel_columns_follow_every_gap_pattern() {
        for mask in 1..(1 << 10) {
            let slots = Rows::new((0..10).filter(|&i| mask & (1 << i) != 0));
            let mut data: Vec<_> = (0..10).collect();
            let removed = slots.take(&mut data);
            assert_eq!(removed, slots.0);
            let deleting = Shift::<false>::new(&slots);
            let inserting = Shift::<true>::new(&slots);
            for (new, &old) in data.iter().enumerate() {
                let (mut before, mut after) = (new, old);
                deleting.adjust(&mut after);
                inserting.adjust(&mut before);
                assert_eq!((before, after), (old, new));
            }
            for step in 1..=4 {
                let mut indices: Vec<_> = (0..10).step_by(step).collect();
                deleting.sorted(&mut indices);
                assert_eq!(
                    indices,
                    (0..data.len())
                        .filter(|&i| data[i] % step == 0)
                        .collect::<Vec<_>>()
                );
                inserting.sorted(&mut indices);
                assert_eq!(
                    indices,
                    data.iter()
                        .copied()
                        .filter(|r| r % step == 0)
                        .collect::<Vec<_>>()
                );
            }
            slots.insert(&mut data, removed.into_iter());
            assert_eq!(data, (0..10).collect::<Vec<_>>());
        }
    }
}
