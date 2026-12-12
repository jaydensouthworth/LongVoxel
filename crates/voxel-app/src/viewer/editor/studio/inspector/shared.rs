//! A shared inspector operates on explicit members of the selection.
//! Build the intersection once per inspection revision. Keep peers' own
//! values so a nudge preserves their differences and a reset can revert
//! one override while returning a local value to its component default.
use super::*;
use std::collections::HashMap;

#[derive(Clone)]
pub(super) struct Peer {
    id: Id,
    text: String,
    overridden: bool,
}

impl Inspector {
    pub(in crate::viewer::editor::studio) fn shared(&self) -> bool {
        !self.selection.is_empty()
    }

    pub(in crate::viewer::editor::studio) fn check_scope(&mut self, selection: &[Id]) {
        if self.shared() && self.selection != selection {
            self.active_only();
        }
    }

    pub(in crate::viewer::editor::studio) fn active_only(&mut self) {
        self.edit_selection(&[]);
    }

    pub(in crate::viewer::editor::studio) fn edit_selection(&mut self, selection: &[Id]) {
        self.restore = self.get(self.cursor).map(|v| v.property.clone());
        self.selection = if selection.len() > 1 {
            selection.to_vec()
        } else {
            Vec::new()
        };
        self.offset = 0;
        self.cursor = 0;
        self.revision = None;
    }

    pub(super) fn collect_peers(&mut self, scene: &Scene) {
        let indices = self
            .values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.property.field().is_some() && !v.is_patrol())
            .map(|(i, v)| (v.property.clone(), i))
            .collect::<HashMap<_, _>>();
        let mut other = Self::default();
        for &id in &self.selection {
            if Some(id) == self.owner {
                continue;
            }
            other.update(scene, Some(id), 0.);
            for value in other.values.drain(..) {
                if let Some(&i) = indices.get(&value.property) {
                    self.values[i].peers.push(Peer {
                        id,
                        text: value.text,
                        overridden: value.overridden,
                    });
                }
            }
        }
    }

    pub(super) fn common(&self, v: &Value) -> bool {
        !self.shared() || v.peers.len() + 1 == self.selection.len()
    }

    /// Resolve all values before editing. A failure while constructing
    /// any change leaves every member untouched. Scene applies the group
    /// with one validation, one inverse and one undo history entry.
    pub(super) fn across(
        &self,
        scene: &Scene,
        index: usize,
        mut make: impl FnMut(Id, &Value, &str, bool) -> Result<Option<Change>>,
    ) -> Result<Option<Change>> {
        let id = self.owner.context("Select an entity")?;
        ensure!(
            self.revision == Some(scene.inspection_revision())
                && self.layer == scene.stack().target(),
            "Scene changed during edit"
        );
        let field = self.get(index).context("Select a field")?;
        ensure!(self.common(field), "Selection changed during edit");
        let first = make(id, field, &field.text, field.overridden)?;
        if !self.shared() {
            return Ok(first);
        }
        let mut changes = Vec::with_capacity(self.selection.len());
        for peer in &field.peers {
            if let Some(c) = make(peer.id, field, &peer.text, peer.overridden)? {
                changes.push(c);
            }
        }
        changes.extend(first);
        Ok((!changes.is_empty()).then_some(Change::Group(changes)))
    }

    pub(in crate::viewer::editor::studio) fn adjust(
        &self,
        scene: &Scene,
        index: usize,
        amount: i64,
    ) -> Result<Option<Change>> {
        self.across(scene, index, |id, prop, was, _| {
            Self::write_value(scene, id, prop, was, &prop.nudge_from(was, amount)?)
        })
    }
}

impl Value {
    pub(in crate::viewer::editor::studio) fn mixed(&self) -> bool {
        self.peers.iter().any(|p| p.text != self.text)
    }
    /// The active value alone is misleading after a relative adjustment.
    /// Compute bounds only for the focused field of a group.
    pub(in crate::viewer::editor::studio) fn range(&self) -> Option<[f64; 2]> {
        let mut low = self.text.parse::<f64>().ok()?;
        let mut high = low;
        for peer in &self.peers {
            let v = peer.text.parse::<f64>().ok()?;
            low = low.min(v);
            high = high.max(v);
        }
        (low < high).then_some([low, high])
    }
    pub(super) fn any_override(&self) -> bool {
        self.overridden || self.peers.iter().any(|p| p.overridden)
    }
}

pub(super) fn header(ui: &mut Ui, inspector: &Inspector, count: usize, name: &str) {
    let shared = inspector.shared();
    let w = ui.w;
    ui.icon(Icon::Layers, 24., 59., 18., ACCENT);
    let n = format!("{count} selected");
    let span = ui.width(Mono, 14., &n);
    ui.label(43., 59., span + 2., Mono, 14., &n, TEXT);
    let range = if shared {
        inspector.get(inspector.cursor).and_then(|v| {
            let [low, high] = v.range()?;
            let columns = (((w - span - 70.) / ui.width(Mono, 14., "0")) as usize)
                .saturating_sub(v.label.chars().count() + 3)
                / 2;
            let lo = compact_number(low, columns);
            let hi = compact_number(high, columns);
            (columns >= 3 && lo != hi).then(|| format!("{} {lo}..{hi}", v.label))
        })
    } else {
        None
    };
    ui.label(
        span + 54.,
        59.,
        w - span - 70.,
        Mono,
        14.,
        range
            .as_deref()
            .unwrap_or(if shared { "local values" } else { name }),
        if range.is_some() { GOLD } else { MUTED },
    );
    let span = (w - 34.) * 0.5;
    for (i, all) in [false, true].into_iter().enumerate() {
        let start = 15. + i as f32 * (span + 4.);
        let active = all == shared;
        let hot = !active && ui.target(start, 76., span, 26., Action::EditShared);
        ui.box_at(
            start,
            76.,
            span,
            26.,
            if active {
                ACTIVE
            } else if hot {
                HOVER
            } else {
                BASE
            },
        );
        let label = match (all, active) {
            (false, true) => "active",
            (true, true) => "shared",
            (false, false) => "active  A",
            (true, false) => "shared  A",
        };
        ui.center(
            start,
            89.,
            span,
            Mono,
            15.,
            label,
            if active { ACCENT } else { TEXT },
        );
        if active {
            ui.box_at(start, 102., span, 1., ACCENT);
        }
    }
}
