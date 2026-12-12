//! One time axis for hit testing and drawing. Only visible rows and
//! distinct pixel columns of densely sampled imports need painting.
use super::super::{draw::*, icons::Icon};
use super::*;

const ROW: f32 = 22.;
const TOP: f32 = 68.;
fn details(h: f32) -> bool {
    h >= 186.
}
pub(super) fn page(h: f32) -> usize {
    let bottom = if details(h) { 29. } else { 0. };
    ((h - TOP - ROW - bottom) / ROW).floor().max(1.) as usize
}
pub(super) struct Axis {
    left: f32,
    right: f32,
}
impl Axis {
    fn new(w: f32) -> Self {
        let left = (w * 0.21).clamp(106., 196.).min(0.45 * w);
        Self {
            left,
            right: (w - 30.).max(left + 1.),
        }
    }
    pub(super) fn of(layout: Layout) -> Self {
        Self::new(layout.assets.w as f32 / layout.scale as f32)
    }
    pub(super) fn span(&self) -> f64 {
        f64::from(self.right - self.left)
    }
    fn x(&self, t: f64, duration: f64) -> f32 {
        self.left + (t / duration).clamp(0., 1.) as f32 * (self.right - self.left)
    }
    pub(super) fn time(&self, layout: Layout, x: f64, seconds: f64) -> f64 {
        let px = (x - layout.assets.x as f64) / layout.scale;
        ((px - self.left as f64) / self.span()).clamp(0., 1.) * seconds
    }
}

fn button(ui: &mut Ui, x: f32, w: f32, text: &str, op: Control, c: Color) {
    if ui.target(x, 5., w, 29., Action::Timeline(op)) {
        ui.box_at(x, 6., w, 27., HOVER);
    }
    ui.center(x, 20., w, Mono, 15., text, c);
}

fn diamond(ui: &mut Ui, x: f32, y: f32, c: Color) {
    for k in 0..5 {
        let dx = 4. - k as f32;
        ui.box_at(x - dx, y + k as f32, 2. * dx + 1., 1., c);
        if k != 0 {
            ui.box_at(x - dx, y - k as f32, 2. * dx + 1., 1., c);
        }
    }
}

impl Panel {
    fn bar(&self, ui: &mut Ui, state: &State) {
        use Control::*;
        let w = ui.w;
        let focus = state.focus == Focus::Assets;
        ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
        ui.bar(focus);
        ui.box_at(0., 0., w, 1., EDGE);
        let mut x = if w > 670. {
            ui.pane(focus, "^4", Icon::Walker, "timeline", 148.);
            148.
        } else {
            6.
        };
        let close = ui.target(w - 36., 4., 32., 32., Action::Timeline(Close));
        ui.icon(
            Icon::Close,
            w - 19.,
            20.,
            16.,
            if close { WHITE } else { MUTED },
        );
        if let Some(Prompt::Timeline(f)) = state.input.as_ref().map(|i| i.prompt) {
            let width = (ui.width(Mono, 15., f.label()) + 16.).min((w - x) * 0.46);
            ui.label(x, 20., width, Mono, 15., f.label(), GOLD);
            x += width;
            ui.box_at(x, 6., w - x - 40., 27., BASE);
            ui.box_at(x, 32., w - x - 40., 1., ACCENT);
            ui.editor_text(x + 5., 20., w - x - 52., state, 15.);
            return;
        }
        let multi = self.clip.clips.len() > 1;
        let audition = self.clip.name != self.clip.assigned;
        let can_edit = self.clip.kind == ActorKind::Voxel;
        let min_transport = if w < 510. { 108. } else { 230. };
        let room = w - x - min_transport - 40. - if multi { 54. } else { 0. };
        let title = room.clamp(0., 170.);
        if multi {
            button(ui, x, 26., "[", Clip(-1), MUTED);
            x += 26.;
        }
        if title > 24. {
            if audition {
                ui.box_at(x, 6., title, 27., [59, 45, 28]);
                button(ui, x, title, &format!("+ {}", self.clip.name), Assign, GOLD);
            } else {
                let source = if can_edit { "rig" } else { "glb" };
                if title > 150. {
                    ui.label(x + 4., 20., 35., Mono, 14., source, PURPLE);
                    ui.label(x + 38., 20., title - 42., Bold, 15., &self.clip.name, WHITE);
                } else {
                    ui.label(x + 3., 20., title - 5., Bold, 15., &self.clip.name, WHITE);
                }
            }
            x += title;
        }
        if multi {
            button(ui, x, 26., "]", Clip(1), MUTED);
            x += 26.;
        }
        x += 5.;
        let wide = w - x > 270.;
        if wide {
            button(ui, x, 32., "|<", Jump(-1), TEXT);
            x += 33.;
        }
        let hot = ui.target(x, 5., 36., 29., Action::Timeline(Play));
        let playing = self.running.is_some();
        ui.box_at(
            x,
            6.,
            36.,
            27.,
            if playing {
                ACCENT
            } else if hot {
                HOVER
            } else {
                ACTIVE
            },
        );
        ui.icon(
            if playing { Icon::Pause } else { Icon::Play },
            x + 18.,
            20.,
            15.,
            if playing { BASE } else { ACCENT },
        );
        x += 37.;
        if wide {
            button(ui, x, 32., ">|", Jump(1), TEXT);
            x += 33.;
        }
        button(
            ui,
            x,
            74.,
            &format!("{:.3}", self.time),
            Edit(Field::Cursor),
            ACCENT,
        );
        x += 74.;
        if w - x > 120. {
            ui.label(x, 20., 11., Mono, 15., "/", DIM);
            x += 11.;
            let total = format!("{:.3}s", self.clip.seconds);
            if can_edit {
                button(ui, x, 73., &total, Edit(Field::Duration), TEXT);
            } else {
                ui.center(x, 20., 73., Mono, 15., &total, MUTED);
            }
            x += 79.;
        }
        if w - x > 186. && can_edit {
            button(
                ui,
                x,
                64.,
                if self.clip.looping {
                    "[loop]"
                } else {
                    "[once]"
                },
                Loop,
                if self.clip.looping { ACCENT } else { MUTED },
            );
            x += 70.;
        }
        let mut right = w - 42.;
        if right - x > 74. {
            right -= 74.;
            button(ui, right, 74., "+ event", Edit(Field::Marker), GOLD);
        }
        if right - x > 82. && self.event().is_ok() {
            right -= 82.;
            button(ui, right, 76., "+ sound", Cue, BLUE);
        }
        if right - x > 82. && can_edit {
            right -= 82.;
            button(ui, right, 76., "+ copy", Edit(Field::Copy), PURPLE);
        }
        if right - x > 82. && can_edit && self.row > 0 {
            right -= 82.;
            button(
                ui,
                right,
                76.,
                if self.point.is_some() {
                    "edit key"
                } else {
                    "+ key"
                },
                Edit(Field::Key),
                ACCENT,
            );
        }
        if right - x > 94. && audition {
            button(ui, x, 90., "assign", Assign, GOLD);
        }
    }

    fn info(&self, ui: &mut Ui) {
        let y = ui.h - 27.;
        ui.box_at(0., y, ui.w, 27., BASE);
        ui.box_at(0., y, ui.w, 1., EDGE);
        let shared = format!("{}/{}", self.clip.asset, self.clip.name);
        let left = (ui.w * 0.24).min(235.);
        ui.label(12., y + 14., left - 18., Mono, 14., &shared, PURPLE);
        let (msg, op) = if self.clip.name != self.clip.assigned {
            (
                "Preview only    Enter  Assign to actor".into(),
                Some(Control::Assign),
            )
        } else if self.row == 0 {
            if let Some(i) = self.point {
                (
                    format!(
                        "{}    @ {:.3}s    i  Rename    c  Cue",
                        self.clip.markers[i].name, self.time
                    ),
                    Some(Control::Edit(Field::Rename)),
                )
            } else {
                (
                    format!("{} events    m  Add event", self.clip.markers.len()),
                    Some(Control::Edit(Field::Marker)),
                )
            }
        } else {
            let channel = &self.clip.tracks[self.row - 1];
            if self.clip.kind == ActorKind::Mesh {
                (
                    format!(
                        "{}    {} keys    GLB source",
                        channel.name,
                        channel.times.len()
                    ),
                    None,
                )
            } else {
                (
                    format!(
                        "{}    {} keys    i  {}",
                        channel.name,
                        channel.times.len(),
                        if self.point.is_some() {
                            "Edit key"
                        } else {
                            "Insert interpolated key"
                        }
                    ),
                    Some(Control::Edit(Field::Key)),
                )
            }
        };
        let editable =
            self.point.is_some() && (self.row == 0 || self.clip.kind == ActorKind::Voxel);
        let end = if editable && ui.w > 580. {
            ui.w - 165.
        } else {
            ui.w
        };
        if let Some(op) = op {
            if ui.target(left, y, end - left, 27., Action::Timeline(op)) {
                ui.box_at(left, y + 1., end - left, 26., HOVER);
            }
        }
        ui.label(left + 5., y + 14., end - left - 8., Mono, 14., &msg, MUTED);
        if end < ui.w {
            for (dx, op, txt, c) in [
                (0., Control::Edit(Field::PointTime), "T move", TEXT),
                (80., Control::Remove, "delete", RED),
            ] {
                if ui.target(end + dx, y, 78., 27., Action::Timeline(op)) {
                    ui.box_at(end + dx, y + 1., 78., 26., HOVER);
                }
                ui.center(end + dx, y + 14., 78., Mono, 14., txt, c);
            }
        }
    }

    pub(in super::super) fn draw(&self, ui: &mut Ui, state: &State) {
        self.bar(ui, state);
        let axis = Axis::new(ui.w);
        let label = axis.left - 15.;
        let duration = self.clip.seconds;
        let end = TOP + ROW * (self.page + 1) as f32;
        ui.box_at(0., 40., ui.w, TOP - 40., BASE);
        ui.label(
            12.,
            54.,
            label - 20.,
            Mono,
            14.,
            &format!("{} tracks", self.clip.tracks.len()),
            MUTED,
        );
        ui.target(
            label,
            40.,
            ui.w - label,
            TOP - 40.,
            Action::Timeline(Control::Ruler),
        );
        for n in 0..=self.page {
            let row = if n == 0 { 0 } else { self.first + n };
            if row > self.clip.tracks.len() {
                break;
            }
            let y = TOP + n as f32 * ROW;
            let marker = row == 0;
            let active = row == self.row;
            let over = ui.target(0., y, label, ROW, Action::Timeline(Control::Row(row)))
                | ui.target(
                    label,
                    y,
                    ui.w - label,
                    ROW,
                    Action::Timeline(Control::Lane(row)),
                );
            let ink = if marker {
                GOLD
            } else if active {
                ACCENT
            } else {
                MUTED
            };
            let base = if active {
                ACTIVE
            } else if over {
                HOVER
            } else if n % 2 == 1 {
                BASE
            } else {
                RAIL
            };
            ui.box_at(0., y, ui.w, ROW, base);
            if active {
                ui.box_at(0., y, 3., ROW, ACCENT);
            }
            if marker {
                ui.label(12., y + 11., label - 15., Mono, 14., "!  events", ink);
            } else {
                ui.label(
                    9.,
                    y + 11.,
                    25.,
                    Mono,
                    13.,
                    &format!("{row:02}"),
                    if active { ACCENT } else { DIM },
                );
                ui.label(
                    36.,
                    y + 11.,
                    label - 38.,
                    Mono,
                    14.,
                    &self.clip.tracks[row - 1].name,
                    ink,
                );
            }
        }
        let divisions = (axis.span() / 88.).clamp(2., 12.) as usize;
        let divisions = if divisions >= 10 {
            10
        } else if divisions >= 8 {
            8
        } else if divisions >= 5 {
            5
        } else if divisions >= 4 {
            4
        } else {
            2
        };
        for i in 0..=divisions * 4 {
            let t = duration * (i as f64 / (divisions * 4) as f64);
            let x = axis.x(t, duration);
            if i % 4 == 0 {
                ui.box_at(x, 62., 1., end - 62., EDGE);
                ui.center(x - 26., 52., 52., Mono, 13., &format!("{t:.2}"), MUTED);
            } else {
                ui.box_at(x, 64., 1., 4., EDGE);
            }
        }
        ui.box_at(label, 40., 1., end - 40., EDGE);
        for (i, m) in self.clip.markers.iter().enumerate() {
            let x = axis.x(m.t, duration);
            let next = self
                .clip
                .markers
                .get(i + 1)
                .map_or(ui.w - 10., |n| axis.x(n.t, duration));
            let selected = self.row == 0 && self.point == Some(i);
            let c = if selected { WHITE } else { GOLD };
            ui.box_at(x - 1., TOP + 3., 2., 16., c);
            ui.box_at(x - 1., TOP + 3., 7., 5., c);
            if next - x > 32. {
                ui.label(x + 10., TOP + 11., next - x - 15., Mono, 13., &m.name, c);
            }
        }
        for (n, track) in self
            .clip
            .tracks
            .iter()
            .enumerate()
            .skip(self.first)
            .take(self.page)
        {
            let y = TOP + (n - self.first + 1) as f32 * ROW + 11.;
            let active = self.row == n + 1;
            let mut i = 0;
            while let Some(&t) = track.times.get(i) {
                let x = axis.x(t, duration);
                diamond(ui, x, y, if active { ACCENT } else { BLUE });
                // A GLB may have many samples per pixel. Skip the hidden
                // ones while retaining exact times in keyboard traversal.
                i += 1;
                if track
                    .times
                    .get(i)
                    .is_some_and(|&t2| axis.x(t2, duration) - x < 1.)
                {
                    let after = (x + 1. - axis.left) as f64 / axis.span() * duration;
                    i += track.times[i..].partition_point(|&s| s < after);
                }
            }
        }
        let cursor = axis.x(self.time, duration);
        ui.box_at(cursor, 59., 1., end - 59., ACCENT);
        for i in 0..6 {
            let k = i as f32;
            ui.box_at(cursor - 5. + k, 59. + k, 11. - 2. * k, 1., ACCENT);
        }
        if self.point.is_some() {
            let y = TOP
                + 11.
                + if self.row == 0 {
                    0.
                } else {
                    (self.row - self.first) as f32 * ROW
                };
            if self.row > 0 {
                diamond(ui, cursor, y, WHITE);
            }
            ui.border(cursor - 7., y - 7., 15., 15., WHITE);
        }
        ui.scroll(
            TOP + ROW,
            ROW * self.page as f32,
            self.first,
            self.clip.tracks.len(),
            self.page,
        );
        if details(ui.h) {
            self.info(ui);
        }
    }
}
