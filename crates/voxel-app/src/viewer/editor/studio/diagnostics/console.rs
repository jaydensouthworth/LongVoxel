use super::super::{draw::*, Action, Prompt, State};
use super::{button, Control};
use crate::journal::{self, Entry};
use log::Level;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::viewer::editor::studio) enum Filter {
    #[default]
    All,
    Warnings,
    Errors,
}
impl Filter {
    fn accepts(self, level: Level) -> bool {
        match self {
            Self::All => true,
            Self::Warnings => level <= Level::Warn,
            Self::Errors => level == Level::Error,
        }
    }
    pub(super) fn next(self) -> Self {
        match self {
            Self::All => Self::Warnings,
            Self::Warnings => Self::Errors,
            Self::Errors => Self::All,
        }
    }
}

#[derive(Default)]
pub(in crate::viewer::editor::studio) struct Console {
    version: u64,
    rows: Vec<Arc<Entry>>,
    matching: Vec<usize>,
    counts: [usize; 3],
    pub query: String,
    pub filter: Filter,
    pub hold: bool,
    cursor: usize,
    top: usize,
    pub page: usize,
    horizontal: usize,
}

fn badge(level: Level) -> (&'static str, Color) {
    match level {
        Level::Error => ("ERR", RED),
        Level::Warn => ("WRN", GOLD),
        Level::Info => ("INF", BLUE),
        Level::Debug => ("DBG", PURPLE),
        Level::Trace => ("TRC", MUTED),
    }
}

impl Console {
    pub fn clear(&mut self) {
        journal::attach().clear();
        self.hold = false;
        self.horizontal = 0;
    }

    fn current(&self) -> Option<&Entry> {
        self.matching
            .get(self.cursor)
            .map(|&i| self.rows[i].as_ref())
    }

    pub fn copy(&self) -> Option<String> {
        let row = self.current()?;
        Some(format!(
            "{:9.3} {} {}  {}",
            row.at.as_secs_f64(),
            row.level,
            row.source,
            row.text
        ))
    }

    pub fn poll(&mut self, h: f32) -> bool {
        let journal = journal::attach();
        let vis = ((h - 78.) / 25.).floor().max(1.) as usize;
        let resize = vis != self.page;
        self.page = vis;
        if !self.hold && self.version != journal.version() {
            (self.version, self.rows) = journal.snapshot();
            self.filter();
            true
        } else {
            if resize {
                self.reveal();
            }
            resize
        }
    }

    pub fn filter(&mut self) {
        let tokens: Vec<_> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.matching.clear();
        self.counts = [0; 3];
        for (i, row) in self.rows.iter().enumerate() {
            self.counts[0] += 1;
            self.counts[1] += usize::from(row.level <= Level::Warn);
            self.counts[2] += usize::from(row.level == Level::Error);
            if !self.filter.accepts(row.level) {
                continue;
            }
            if !tokens.is_empty() {
                let text = format!("{} {} {}", row.level, row.source, row.text).to_lowercase();
                if !tokens.iter().all(|t| text.contains(t)) {
                    continue;
                }
            }
            self.matching.push(i);
        }
        self.horizontal = 0;
        self.cursor = self.matching.len().saturating_sub(1);
        self.reveal();
    }
    fn reveal(&mut self) {
        let count = self.page.max(1);
        self.top = self
            .top
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(count))
            .min(self.matching.len().saturating_sub(count));
    }
    pub fn select(&mut self, index: usize) {
        self.hold = true;
        self.cursor = index.min(self.matching.len().saturating_sub(1));
        self.horizontal = 0;
        self.reveal();
    }
    pub fn toggle(&mut self) {
        self.hold = !self.hold;
        if !self.hold {
            self.filter();
        }
    }
    pub fn step(&mut self, lines: isize) {
        self.select(self.cursor.saturating_add_signed(lines));
    }
    pub fn pan(&mut self, by: isize) {
        let len = self.current().map_or(0, |e| e.text.chars().count());
        self.hold = true;
        self.horizontal = self
            .horizontal
            .saturating_add_signed(by)
            .min(len.saturating_sub(8));
    }

    pub fn header(&self, ui: &mut Ui, x: f32, end: f32) {
        let mut x = x;
        for (i, (name, op, color)) in [
            ("all", Filter::All, TEXT),
            ("warn+", Filter::Warnings, GOLD),
            ("err", Filter::Errors, RED),
        ]
        .into_iter()
        .enumerate()
        {
            let width = if i == 1 { 99. } else { 87. };
            if end - x < width + 135. {
                break;
            }
            let text = format!("{name} {}", self.counts[i]);
            button(
                ui,
                x,
                width,
                &text,
                color,
                self.filter == op,
                Control::Filter(op),
            );
            x += width + 3.;
        }
        if end - x > 135. {
            for (op, text) in [(Control::Copy, "copy"), (Control::Clear, "clear")] {
                button(ui, x, 61., text, MUTED, false, op);
                x += 63.;
            }
        }
    }

    pub fn draw(&self, ui: &mut Ui, state: &State) {
        let (w, h) = (ui.w, ui.h);
        let rows = self
            .matching
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page);
        for (i, &at) in rows {
            let row = &self.rows[at];
            let y = 45. + (i - self.top) as f32 * 25.;
            let here = self.cursor == i;
            let hot = ui.target(0., y, w, 25., Action::Diagnostic(Control::Select(i)));
            if here || hot {
                ui.box_at(0., y, w, 25., if here { ACTIVE } else { HOVER });
            }
            if here {
                ui.box_at(0., y, 3., 25., ACCENT);
            }
            let y = y + 12.;
            let (abbr, color) = badge(row.level);
            let mut x = 13.;
            if w >= 460. {
                ui.label(
                    x,
                    y,
                    88.,
                    Mono,
                    14.,
                    &format!("{:8.3}", row.at.as_secs_f64()),
                    if here { TEXT } else { MUTED },
                );
                x += 82.;
            }
            ui.label(x, y, 36., Mono, 14., abbr, color);
            x += 44.;
            if w >= 580. {
                let module = row.source.rsplit("::").next().unwrap_or(&row.source);
                let width = if w > 960. { 137. } else { 99. };
                ui.label(
                    x,
                    y,
                    width - 9.,
                    Mono,
                    14.,
                    module,
                    if here { ACCENT } else { MUTED },
                );
                x += width;
            }
            let reserves = if row.repeats > 1 { 76. } else { 15. };
            let skip = if here { self.horizontal } else { 0 };
            let mut msg = &row.text[..];
            if skip > 0 {
                msg = &msg[msg
                    .char_indices()
                    .nth(skip)
                    .map(|p| p.0)
                    .unwrap_or(msg.len())..];
                ui.label(x, y, 13., Mono, 14., "<", GOLD);
                x += 14.;
            }
            ui.label(
                x,
                y,
                w - x - reserves,
                Mono,
                14.,
                msg,
                if row.level <= Level::Warn {
                    color
                } else if here {
                    WHITE
                } else {
                    TEXT
                },
            );
            if row.repeats > 1 {
                ui.label(
                    w - 68.,
                    y,
                    60.,
                    Mono,
                    14.,
                    &format!("x{}", row.repeats),
                    GOLD,
                );
            }
        }
        if self.matching.is_empty() {
            ui.label(
                17.,
                60.,
                w - 29.,
                Mono,
                15.,
                if self.rows.is_empty() {
                    "No messages yet"
                } else {
                    "No matching messages"
                },
                MUTED,
            );
        }
        if h < 98. {
            return;
        }
        ui.scroll(44., h - 78., self.top, self.matching.len(), self.page);
        let y = h - 16.;
        ui.box_at(0., h - 32., w, 32., BAR);
        let width = (w * 0.31).clamp(108., 367.).min(w - 12.);
        let edit = state.editing(Prompt::Log);
        let hot = ui.target(7., h - 30., width, 28., Action::Diagnostic(Control::Search));
        ui.box_at(7., h - 29., width, 26., if hot { HOVER } else { BASE });
        ui.label(
            15.,
            y,
            14.,
            Mono,
            16.,
            "/",
            if edit { ACCENT } else { BLUE },
        );
        if edit {
            ui.editor_text(33., y, width - 32., state, 15.);
        } else {
            let (q, c) = if self.query.is_empty() {
                ("filter logs", MUTED)
            } else {
                (self.query.as_str(), TEXT)
            };
            ui.label(33., y, width - 32., Mono, 14., q, c);
        }
        let x = width + 22.;
        let pos = if self.matching.is_empty() {
            0
        } else {
            self.cursor + 1
        };
        ui.label(
            x,
            y,
            96.,
            Mono,
            14.,
            &format!("{pos}/{}", self.matching.len()),
            MUTED,
        );
        if let Some(entry) = self.current() {
            ui.label(
                x + 102.,
                y,
                w - x - 114.,
                Mono,
                14.,
                &entry.source,
                if self.hold { GOLD } else { MUTED },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_matches_modules_and_text_in_any_order_and_keeps_the_last_row_visible() {
        let mut c = Console {
            page: 4,
            ..Default::default()
        };
        for id in 1..=17 {
            c.rows.push(Arc::new(Entry {
                id,
                at: Default::default(),
                level: if id % 2 == 0 {
                    Level::Warn
                } else {
                    Level::Info
                },
                source: "game::cameras".into(),
                text: format!("Bad lens {id}"),
                repeats: 1,
            }));
        }
        c.filter();
        assert_eq!(c.top, 13);
        c.step(-15);
        assert_eq!(c.top, 1);
        c.query = "LENS CaMeRa 1".into();
        c.filter = Filter::Warnings;
        c.filter();
        assert_eq!(c.matching.len(), 4);
        assert!(c.copy().unwrap().ends_with("Bad lens 16"));
        c.pan(999);
        assert_eq!(c.horizontal, 3);
        c.query = "unknown".into();
        c.filter();
        assert!(c.copy().is_none() && c.top == 0);
    }
}
