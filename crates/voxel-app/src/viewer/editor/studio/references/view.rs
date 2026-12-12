use super::*;
use crate::viewer::editor::studio::{draw::*, icons::Icon};

const TOP: f32 = 78.;
const ROW: f32 = 27.;
fn footer(height: f32) -> f32 {
    if height >= 181. {
        30.
    } else {
        0.
    }
}
impl Panel {
    pub(in crate::viewer::editor::studio) fn layout(&mut self, h: f32) {
        self.lines = ((h - TOP - footer(h)) / ROW).floor().max(1.) as usize;
        if !self.waiting {
            self.scroll(0);
        }
    }
    pub(in crate::viewer::editor::studio) fn draw(
        &self,
        ui: &mut Ui,
        state: &State,
        scene: &Scene,
    ) {
        let w = ui.w;
        let h = ui.h;
        let on = state.focus == Focus::Assets;
        let compact = w < 600.;
        let stale = self.stale(scene);
        ui.target(0., 0., w, h, Action::Focus(Focus::Assets));
        ui.bar(on);
        let act = Action::References;
        let mut end = w - 40.;
        ui.small_button(w - 20., 20., Icon::Close, act(Control::Close));
        if w >= 220. {
            end -= 36.;
            ui.small_button(end + 18., 20., Icon::Rotate, act(Control::Refresh));
        }
        let current = &self.here.query;
        for (op, title, span, show, active) in [
            (
                Control::Problems,
                if compact { "issues" } else { "problems" },
                if compact { 65. } else { 88. },
                w >= 420.,
                matches!(current, Query::Problems),
            ),
            (
                Control::Files,
                "inputs",
                72.,
                w >= 375.,
                matches!(current, Query::Files | Query::File(_)),
            ),
            (
                Control::Local,
                "defs",
                55.,
                w >= 310.,
                matches!(current, Query::Definitions(_)),
            ),
        ] {
            if !show {
                continue;
            }
            end -= span + 4.;
            let hot = ui.target(end, 6., span, 28., act(op.clone()));
            ui.box_at(
                end,
                6.,
                span,
                28.,
                if active {
                    ACTIVE
                } else if hot {
                    HOVER
                } else {
                    BASE
                },
            );
            ui.center(
                end,
                20.,
                span,
                Mono,
                15.,
                title,
                if active {
                    ACCENT
                } else if hot {
                    WHITE
                } else if op == Control::Problems && self.page.issues > 0 {
                    GOLD
                } else {
                    TEXT
                },
            );
        }
        if w >= 770.
            && !self.waiting
            && self.matched.iter().any(|&i| {
                matches!(self.page.rows[i].target, Target::Entity(_))
                    && self.page.rows[i].owner == self.page.active
            })
        {
            end -= 110.;
            let hot = ui.target(end, 6., 106., 28., act(Control::All));
            ui.center(
                end,
                20.,
                106.,
                Mono,
                15.,
                "select all",
                if hot { WHITE } else { ACCENT },
            );
        }
        let title = if stale {
            "refs  [R refresh]"
        } else if self.waiting {
            "scanning..."
        } else if w < 465. {
            "refs"
        } else {
            "references"
        };
        ui.pane(on, "^4", Icon::Link, title, end - 4.);
        let search = if w >= 288. {
            (w * 0.31).clamp(110., 245.)
        } else {
            0.
        };
        let back = ui.target(4., 44., 31., 29., act(Control::Back));
        ui.center(
            4.,
            58.,
            31.,
            Bold,
            17.,
            "<",
            if back { WHITE } else { ACCENT },
        );
        if search > 0. {
            ui.search(
                w - search - 9.,
                45.,
                search,
                "filter",
                self.search(),
                Prompt::References,
                state,
            );
        }
        ui.label(
            38.,
            58.,
            w - search - 57.,
            Mono,
            15.,
            if self.waiting {
                "reading dependencies..."
            } else {
                &self.page.title
            },
            if stale { GOLD } else { BLUE },
        );
        ui.box_at(0., TOP - 1., w, 1., EDGE);
        if self.waiting {
            return;
        }
        if let Some(e) = &self.error {
            ui.label(13., TOP + 15., w - 24., Mono, 15., e, RED);
            return;
        }
        let n = self.matched.len();
        if n == 0 {
            let text = if self.search().is_empty() && matches!(current, Query::Problems) {
                "No problems reported"
            } else {
                "No matching results"
            };
            ui.label(13., TOP + 15., w - 24., Mono, 15., text, MUTED);
        }
        let tag = (w * 0.19).clamp(62., 113.);
        let owner = if w >= 440. { (w * 0.20).min(189.) } else { 0. };
        let detail = if !compact { (w * 0.225).min(231.) } else { 0. };
        for (index, &row) in self
            .matched
            .iter()
            .enumerate()
            .skip(self.here.offset)
            .take(self.lines)
        {
            let r = &self.page.rows[row];
            let y = TOP + (index - self.here.offset) as f32 * ROW;
            let cy = y + ROW / 2.;
            let hot = ui.target(0., y, w, ROW, act(Control::Visit(index, false)));
            let selected = self.here.cursor == index;
            if selected || hot {
                ui.box_at(
                    0.,
                    y,
                    w,
                    ROW,
                    if selected {
                        if on {
                            ACTIVE
                        } else {
                            BAR
                        }
                    } else {
                        HOVER
                    },
                );
            }
            if selected {
                ui.box_at(0., y, 2., ROW, if on { ACCENT } else { DIM });
            }
            let tint = match r.kind.as_str() {
                "missing" | "error" => RED,
                "source" | "warning" | "material" => GOLD,
                "entity" => ACCENT,
                "file" | "layer" => BLUE,
                _ => PURPLE,
            };
            ui.label(13., cy, tag - 6., Mono, 14., &r.kind, tint);
            ui.label(
                13. + tag,
                cy,
                w - tag - owner - detail - 34.,
                Mono,
                15.,
                &r.label,
                if selected || hot { WHITE } else { TEXT },
            );
            if detail > 0. {
                ui.label(
                    w - owner - detail,
                    cy,
                    detail - 10.,
                    Mono,
                    14.,
                    &r.detail,
                    if r.detail == "direct" { ACCENT } else { MUTED },
                );
            }
            if owner > 0. {
                ui.label(
                    w - owner,
                    cy,
                    owner - 28.,
                    Mono,
                    14.,
                    &r.owner,
                    if self.page.active == r.owner {
                        BLUE
                    } else {
                        MUTED
                    },
                );
            }
            if matches!(r.target, Target::Page(_)) {
                ui.icon(
                    Icon::Chevron,
                    w - 16.,
                    cy,
                    12.,
                    if selected { WHITE } else { DIM },
                );
            } else if matches!(r.target, Target::Entity(_)) && r.owner == self.page.active {
                ui.small_button(w - 19., cy, Icon::Frame, act(Control::Visit(index, true)));
            }
        }
        let foot = footer(h);
        ui.scroll(TOP, h - TOP - foot, self.here.offset, n, self.lines);
        if foot > 0. {
            ui.box_at(0., h - foot, w, 1., EDGE);
            let summary = format!(
                "{n} rows   {} scenes   {} issues",
                self.page.scenes, self.page.issues
            );
            ui.label(
                13.,
                h - 15.,
                w - 24.,
                Mono,
                14.,
                &summary,
                if self.page.issues > 0 { GOLD } else { MUTED },
            );
            if w >= 545. {
                let hint = if stale {
                    "scene changed    R refresh"
                } else if let Some(i) = self.matched.get(self.here.cursor) {
                    let r = &self.page.rows[*i];
                    match r.target {
                        Target::Page(_) => "Enter follow link",
                        Target::Note => "Enter inspect",
                        _ if r.owner != self.page.active => "Enter open scene",
                        Target::Scene => "Enter inspect world",
                        Target::Entity(_) => "Enter inspect    f frame",
                    }
                } else {
                    ""
                };
                ui.label(
                    w - 229.,
                    h - 15.,
                    222.,
                    Mono,
                    14.,
                    hint,
                    if stale { GOLD } else { TEXT },
                );
            }
        }
    }
}
