//! Sort on the index worker once. A query reuses the order by passing its
//! matches through a bitset, without repeatedly comparing names or paths.
use super::super::{asset_search::Query, Action};
use super::{marks::Marks, Control, Entry, Library};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, time::SystemTime};
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(in crate::viewer::editor::studio) enum Order {
    #[default]
    Match,
    Name,
    Type,
    Folder,
    Size,
    Latest,
    Uses,
}

impl Order {
    pub const LIST: [Self; 7] = [
        Self::Match,
        Self::Name,
        Self::Type,
        Self::Folder,
        Self::Size,
        Self::Latest,
        Self::Uses,
    ];

    pub fn parse(text: &str) -> Option<Self> {
        Self::LIST
            .into_iter()
            .find(|o| o.label().eq_ignore_ascii_case(text))
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Match => "match",
            Self::Name => "name",
            Self::Type => "type",
            Self::Folder => "folder",
            Self::Size => "size",
            Self::Latest => "latest",
            Self::Uses => "uses",
        }
    }
    fn step(self, by: isize) -> Self {
        let i = Self::LIST.iter().position(|&o| o == self).unwrap();
        Self::LIST[(i as isize + by).rem_euclid(Self::LIST.len() as isize) as usize]
    }
    pub fn key(self, key: KeyCode, mods: Mods) -> Option<Action> {
        use KeyCode::*;
        if !mods.is_empty() {
            return None;
        }
        let control = match key {
            Escape => Control::SortMenu(None),
            KeyH | KeyK | ArrowLeft | ArrowUp => Control::SortMenu(Some(self.step(-1))),
            KeyL | KeyJ | ArrowRight | ArrowDown => Control::SortMenu(Some(self.step(1))),
            Home => Control::SortMenu(Some(Order::Match)),
            End => Control::SortMenu(Some(Order::Uses)),
            Enter | NumpadEnter | Space => Control::Sort(self),
            _ => return None,
        };
        Some(Action::Project(control))
    }
}

#[derive(Default)]
pub(super) struct SortIndex {
    by_type: Vec<usize>,
    by_folder: Vec<usize>,
    by_size: Vec<usize>,
    by_date: Vec<usize>,
    by_uses: Vec<usize>,
    folders: Vec<usize>,
}

impl SortIndex {
    pub fn new(rows: &[Entry]) -> Self {
        let all: Vec<_> = (0..rows.len()).collect();
        let mut by_type = all.clone();
        let mut by_folder = all.clone();
        let mut by_size = all.clone();
        let mut by_date = all.clone();
        let mut by_uses = all;
        by_type.sort_by_key(|&i| rows[i].kind.as_str());
        by_folder.sort_by_key(|&i| rows[i].folder);
        by_size.sort_by_key(|&i| Reverse(rows[i].size));
        by_date.sort_by_key(|&i| Reverse(rows[i].modified));
        by_uses.sort_by_key(|&i| Reverse(rows[i].uses));
        let folders = rows.iter().map(|r| r.folder).collect();
        Self {
            by_type,
            by_folder,
            by_size,
            by_date,
            by_uses,
            folders,
        }
    }
    pub fn folder(&self, i: usize) -> usize {
        self.folders[i]
    }

    pub fn apply(&self, order: Order, rows: &mut Vec<usize>, mask: &mut Marks) {
        if order == Order::Match || rows.len() < 2 {
            return;
        }
        if order == Order::Name {
            rows.sort_unstable();
            return;
        }
        let sorted = match order {
            Order::Type => &self.by_type,
            Order::Folder => &self.by_folder,
            Order::Size => &self.by_size,
            Order::Latest => &self.by_date,
            Order::Uses => &self.by_uses,
            _ => unreachable!(),
        };
        mask.clear();
        mask.extend(rows);
        rows.clear();
        rows.extend(sorted.iter().copied().filter(|&i| mask.contains(i)));
    }
}

impl Library {
    pub(in crate::viewer::editor::studio) fn sorting(&self) -> bool {
        self.sort_menu.is_some()
    }
    pub(super) fn order_by(&mut self, order: Order) {
        let keep = self.selected().map(Entry::id);
        self.view.order = order;
        self.view.left = false;
        self.populate(keep.as_ref());
    }
}

#[derive(Clone, Copy, Debug)]
enum Field {
    Bytes,
    Uses,
    Age,
}
#[derive(Clone, Copy, Debug)]
enum Op {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

pub(super) struct Bound {
    field: Field,
    op: Op,
    value: u64,
    exclude: bool,
}

impl Bound {
    fn parse(term: &str, exclude: bool) -> Option<Self> {
        let (field, value) = term.split_once(':')?;
        let field = match field {
            "size" => Field::Bytes,
            "uses" => Field::Uses,
            "age" => Field::Age,
            _ => return None,
        };
        let (op, num) = [
            ("<=", Op::Le),
            (">=", Op::Ge),
            (">", Op::Gt),
            ("<", Op::Lt),
            ("=", Op::Eq),
        ]
        .into_iter()
        .find_map(|(prefix, op)| value.strip_prefix(prefix).map(|v| (op, v)))
        .unwrap_or((Op::Eq, value));
        let end = num
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(num.len());
        let (digits, unit) = num.split_at(end);
        let factor = match (field, unit) {
            (_, "") | (Field::Bytes, "b") | (Field::Age, "s") => 1,
            (Field::Age, "m") => 60,
            (Field::Age, "h") => 3600,
            (Field::Age, "d") => 86400,
            (Field::Age, "w") => 604800,
            (Field::Bytes, "kb") => 1000,
            (Field::Bytes, "mb") => 1_000_000,
            (Field::Bytes, "gb") => 1_000_000_000,
            (Field::Bytes, "kib") => 1 << 10,
            (Field::Bytes, "mib") => 1 << 20,
            (Field::Bytes, "gib") => 1 << 30,
            _ => return None,
        };
        let number = digits.parse::<f64>().ok()? * factor as f64;
        if !number.is_finite() || number > u64::MAX as f64 {
            return None;
        }
        Some(Self {
            field,
            op,
            value: number.round() as u64,
            exclude,
        })
    }
    pub fn query(text: &str) -> (Query, Vec<Bound>) {
        let mut bounds = vec![];
        let q = Query::parse_with(text, |word, exclude| {
            if let Some(bound) = Self::parse(word, exclude) {
                bounds.push(bound);
                return true;
            }
            false
        });
        (q, bounds)
    }
    pub fn matches(&self, row: &Entry, now: SystemTime) -> bool {
        let n = match self.field {
            Field::Bytes => row.size,
            Field::Uses => Some(row.uses as u64),
            Field::Age => row
                .modified
                .map(|stamp| now.duration_since(stamp).unwrap_or_default().as_secs()),
        };
        n.is_some_and(|v| match self.op {
            Op::Lt => v < self.value,
            Op::Le => v <= self.value,
            Op::Eq => v == self.value,
            Op::Ge => v >= self.value,
            Op::Gt => v > self.value,
        }) != self.exclude
    }
}
