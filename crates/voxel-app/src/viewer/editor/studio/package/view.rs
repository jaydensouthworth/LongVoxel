use super::*;
use crate::viewer::editor::studio::{draw::*, icons::Icon};
use voxel_scene::package::Phase;
const TOP: f32 = 76.;
const ROW: f32 = 26.;
fn footer(h: f32) -> f32 {
    if h >= 134. {
        32.
    } else {
        0.
    }
}

fn button(ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, control: Control, active: bool) {
    let hot = ui.target(x, y, w, 27., Action::Package(control));
    ui.box_at(
        x,
        y,
        w,
        27.,
        if hot {
            HOVER
        } else if active {
            ACTIVE
        } else {
            BASE
        },
    );
    ui.center(
        x + 1.,
        y + 14.,
        w - 2.,
        if active { Bold } else { Mono },
        15.,
        title,
        if hot {
            WHITE
        } else if active {
            ACCENT
        } else {
            TEXT
        },
    );
}

impl Panel {
    pub(in crate::viewer::editor::studio) fn layout(&mut self, h: f32) {
        self.lines = ((h - TOP - footer(h)) / ROW).floor().max(1.) as usize;
        self.scroll(0);
    }
    pub(in crate::viewer::editor::studio) fn draw(
        &self,
        ui: &mut Ui,
        state: &State,
        scene: &Scene,
    ) {
        let w = ui.w;
        let h = ui.h;
        let focus = state.focus == Focus::Assets;
        let busy = self.job.is_some();
        let compact = w < 590.;
        let footer = footer(h);
        ui.target(0., 0., w, h, Action::Focus(Focus::Assets));
        ui.bar(focus);
        ui.small_button(w - 19., 20., Icon::Close, Action::Package(Control::Close));
        let mut right = w - 37.;
        let span = if compact { 70. } else { 132. };
        if w >= 185. {
            right -= span + 5.;
            if busy {
                button(ui, right, 6., span, "cancel", Control::Cancel, true)
            } else {
                button(
                    ui,
                    right,
                    6.,
                    span,
                    if compact { "build" } else { "build  ^Enter" },
                    Control::Run,
                    true,
                );
            }
        }
        if !busy {
            for (min, width, label, control, active) in [
                (300., 72., "verify", Control::Verify, false),
                (
                    455.,
                    105.,
                    if self.sources {
                        "[x] source"
                    } else {
                        "[ ] source"
                    },
                    Control::Sources,
                    self.sources,
                ),
                (
                    565.,
                    105.,
                    if self.player {
                        "[x] player"
                    } else {
                        "[ ] player"
                    },
                    Control::Player,
                    self.player,
                ),
            ] {
                if w < min {
                    continue;
                }
                right -= width + 6.;
                button(ui, right, 6., width, label, control, active);
            }
        }
        if right > 85. {
            let title = if compact || right < 224. {
                "build".to_owned()
            } else {
                format!("build / {}", self.project.name)
            };
            ui.pane(focus, "^4", Icon::Cube, &title, right - 5.);
        }
        let directory = if w < 350. { 50. } else { 87. };
        ui.label(
            12.,
            57.,
            directory - 15.,
            Mono,
            14.,
            if w < 350. { "out" } else { "output" },
            MUTED,
        );
        let end = w - if w >= 450. && !busy { 170. } else { 10. };
        let hot = !busy
            && ui.target(
                directory,
                44.,
                end - directory,
                26.,
                Action::Prompt(Prompt::Output),
            );
        ui.box_at(directory, 44., end - directory, 26., BASE);
        if state.editing(Prompt::Output) {
            ui.editor_text(directory + 7., 57., end - directory - 14., state, 15.);
            ui.box_at(directory, 69., end - directory, 1., ACCENT);
        } else {
            ui.label(
                directory + 7.,
                57.,
                end - directory - 28.,
                Mono,
                15.,
                &self.output,
                if hot { WHITE } else { BLUE },
            );
            if !busy {
                ui.icon(Icon::Folder, end - 15., 57., 15., MUTED);
            }
        }
        if w >= 450. && !busy {
            let count = format!("{} / {}", self.scenes.len(), self.names.len());
            ui.center(end + 2., 58., 83., Mono, 14., &count, MUTED);
            button(
                ui,
                w - 78.,
                44.,
                68.,
                if self.scenes.len() == self.names.len() {
                    "one"
                } else {
                    "all"
                },
                Control::All,
                false,
            );
        }
        ui.box_at(0., TOP - 1., w, 1., EDGE);
        let row_end = if w >= 720. && h >= 192. { w * 0.60 } else { w };
        for (i, name) in self
            .names
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.lines)
        {
            let y = TOP + (i - self.top) as f32 * ROW;
            let cy = y + ROW * 0.5;
            let checked = self.scenes.contains(name);
            let entry = name == &self.entry;
            let current = self.cursor == i;
            let hover =
                !busy && ui.target(0., y, row_end, ROW, Action::Package(Control::Highlight(i)));
            let toggle = !busy && ui.target(0., y, 47., ROW, Action::Package(Control::Toggle(i)));
            let play = row_end - 94.;
            let start = !busy
                && row_end >= 260.
                && ui.target(play, y, 90., ROW, Action::Package(Control::Entry(i)));
            if hover || toggle || start || current {
                ui.box_at(
                    0.,
                    y,
                    row_end,
                    ROW,
                    if current {
                        if focus {
                            ACTIVE
                        } else {
                            BAR
                        }
                    } else {
                        HOVER
                    },
                );
            }
            if current {
                ui.box_at(0., y, 2., ROW, if focus { ACCENT } else { DIM });
            }
            ui.label(
                13.,
                cy,
                33.,
                Mono,
                15.,
                if checked { "[x]" } else { "[ ]" },
                if checked {
                    ACCENT
                } else if toggle {
                    WHITE
                } else {
                    MUTED
                },
            );
            let limit = if row_end >= 260. { play } else { row_end - 6. };
            ui.label(
                51.,
                cy,
                limit - 54.,
                if entry { Bold } else { Mono },
                15.,
                name,
                if current {
                    WHITE
                } else if checked {
                    TEXT
                } else {
                    MUTED
                },
            );
            if row_end >= 260. && (entry || current || hover || start) {
                ui.icon(
                    Icon::Play,
                    play + 9.,
                    cy,
                    13.,
                    if entry || start { ACCENT } else { MUTED },
                );
                ui.label(
                    play + 23.,
                    cy,
                    64.,
                    Mono,
                    14.,
                    if entry { "start" } else { "entry" },
                    if entry || start { ACCENT } else { MUTED },
                );
            }
        }
        ui.scroll_at(
            row_end,
            TOP,
            h - TOP - footer,
            self.top,
            self.names.len(),
            self.lines,
        );
        if row_end < w {
            ui.box_at(row_end, TOP, 1., h - footer - TOP, EDGE);
            let x = row_end + 16.;
            let detail = w - x - 10.;
            let file = if self.player {
                if cfg!(debug_assertions) {
                    "native / dev"
                } else {
                    "native / release"
                }
            } else {
                "data only"
            };
            for (i, (field, value, color)) in [
                ("entry", self.entry.as_str(), ACCENT),
                ("target", file, TEXT),
                (
                    "assets",
                    if self.sources {
                        "authoring sources"
                    } else {
                        "runtime"
                    },
                    TEXT,
                ),
                ("system", std::env::consts::OS, MUTED),
                ("arch", std::env::consts::ARCH, MUTED),
            ]
            .into_iter()
            .enumerate()
            {
                let cy = TOP + 15. + i as f32 * 26.;
                if cy > h - footer - 10. {
                    break;
                }
                ui.label(x, cy, 69., Mono, 14., field, MUTED);
                ui.label(x + 74., cy, detail - 74., Mono, 15., value, color);
            }
        }
        if let Some(job) = &self.job {
            let step = job.current.as_ref();
            let pct = step.map_or(0., |s| s.completed as f32 / s.total.max(1) as f32);
            let msg = if job.cancelling() {
                "cancelling...".into()
            } else if let Some(s) = step {
                let label = match s.phase {
                    Phase::Collect => "collect",
                    Phase::Copy => "copy",
                    Phase::Verify => "verify",
                    Phase::Resolve => "resolve",
                    Phase::Open => "open",
                    Phase::Publish => "publish",
                };
                format!("{label}   {}/{}   {}", s.completed + 1, s.total, s.file)
            } else {
                "starting...".into()
            };
            ui.box_at(0., h - 32., w, 32., BAR);
            ui.box_at(0., h - 32., w * pct, 2., ACCENT);
            ui.label(12., h - 15., w - 18., Mono, 14., &msg, ACCENT);
        } else if footer > 0. || self.message.is_some() {
            let (msg, color) = match &self.message {
                Some((ok, msg)) => (msg.as_str(), if *ok { ACCENT } else { RED }),
                None if scene.has_unsaved_changes() => {
                    ("Unsaved edits    ^S save before building", GOLD)
                }
                None => (
                    "New folder only    Builds use the scenes saved on disk",
                    MUTED,
                ),
            };
            ui.box_at(0., h - 32., w, 32., RAIL);
            ui.box_at(0., h - 32., w, 1., EDGE);
            ui.label(12., h - 15., w - 22., Mono, 14., msg, color);
        }
    }
}
