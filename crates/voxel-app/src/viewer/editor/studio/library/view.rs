use super::super::{draw::*, icons::Icon, scroll::Pane, Action, Focus, Prompt, State};
use super::{BatchOp, Control, Entry, Item, Library, Order, Scope};

const TOP: f32 = 46.;

pub(super) fn button(
    ui: &mut Ui,
    x: f32,
    y: f32,
    span: f32,
    text: &str,
    op: Control,
    color: Color,
    active: bool,
) {
    let hot = ui.target(x, y - 13., span, 26., Action::Project(op));
    if hot || active {
        ui.box_at(x, y - 13., span, 26., if active { ACTIVE } else { HOVER });
    }
    ui.center(
        x,
        y,
        span - 1.,
        Mono,
        15.,
        text,
        if hot { WHITE } else { color },
    );
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1048575 => format!("{:.1} KiB", bytes as f64 / 1024.),
        1048576..=1073741823 => format!("{:.1} MiB", bytes as f64 / 1048576.),
        _ => format!("{:.1} GiB", bytes as f64 / 1073741824.),
    }
}

fn age(t: std::time::SystemTime) -> String {
    let seconds = t.elapsed().unwrap_or_default().as_secs();
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

fn action(item: &Entry) -> &'static str {
    if item.missing {
        return "uses";
    }
    match &item.item {
        Item::Definition { .. } if !item.current => "open",
        Item::Definition {
            filter: Some(super::super::Filter::Materials),
            ..
        } => "paint",
        Item::Definition {
            filter: Some(_), ..
        } => "place",
        Item::Source => "import",
        Item::Scene(_) if item.current => "world",
        Item::Scene(_) => "open",
        _ => "uses",
    }
}

impl Library {
    pub(in crate::viewer::editor::studio) fn layout(&mut self, w: f32, h: f32) {
        self.side_width = if w > 445. {
            (w * 0.19).clamp(148., 292.).floor()
        } else {
            0.
        };
        self.details_width = if w > 940. && h > 152. {
            (w * 0.26).clamp(278., 396.).floor()
        } else {
            0.
        };
        let avail = (h - TOP - 6.).max(18.);
        let page = ((avail / 25.).floor() as usize).max(1);
        self.row_height = (avail / page as f32).min(29.);
        if let Some(page) = &mut self.chooser {
            page.page = (((h - TOP - 43.) / 29.).floor() as usize).max(1);
            page.step(0);
        }
        if let Some(panel) = &mut self.review {
            panel.page = (((h - TOP - 37.) / 25.).floor() as usize).max(1);
            panel.step(0);
        }
        if self.side_width == 0. {
            self.view.left = false;
        }
        if page != self.page {
            self.page = page;
            self.side_page = page;
            self.bound();
        }
    }

    pub(in crate::viewer::editor::studio) fn draw(&self, ui: &mut Ui, state: &State) {
        if let Some(page) = &self.chooser {
            return self.draw_sets(ui, state, page);
        }
        if let Some(review) = &self.review {
            return review.draw(ui);
        }
        let w = ui.w;
        let focused = state.focus == Focus::Assets;
        ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
        ui.bar(focused);
        if let Some(order) = self.sort_menu {
            let margin = if w > 630. { 105. } else { 6. };
            if margin > 6. {
                ui.label(14., 20., 90., Mono, 15., "sort by", ACCENT);
            }
            let width = ((w - margin - 55.) / 7.).min(112.);
            for (i, option) in Order::LIST.iter().enumerate() {
                let color = if *option == self.view.order {
                    ACCENT
                } else {
                    TEXT
                };
                button(
                    ui,
                    margin + i as f32 * width,
                    20.,
                    width - 2.,
                    option.label(),
                    Control::Sort(*option),
                    color,
                    *option == order,
                );
            }
            button(
                ui,
                w - 53.,
                20.,
                45.,
                "Esc",
                Control::SortMenu(None),
                MUTED,
                false,
            );
        } else {
            self.header(ui, focused, state);
        }
        if self.side_width > 0. {
            self.draw_side(ui, focused);
        }
        self.draw_rows(ui, focused && !self.view.left);
        if self.details_width > 0. {
            self.details(ui);
        }
    }
    fn header(&self, ui: &mut Ui, focused: bool, state: &State) {
        let w = ui.w;
        ui.pane(focused, "^4", Icon::Folder, "project", 127.);
        let mut x = 126.;
        if w > 490. {
            ui.small_button(
                x + 14.,
                20.,
                if state.sizes.wide {
                    Icon::Restore
                } else {
                    Icon::Expand
                },
                Action::Wide,
            );
            x += 34.;
        }
        if w > 384. {
            button(ui, x, 20., 83., "assets P", Control::Local, MUTED, false);
            x += 89.;
        }
        if w > 420. {
            button(
                ui,
                x,
                20.,
                80.,
                "saved b",
                Control::Sets(super::SetOp::Show),
                BLUE,
                false,
            );
            x += 83.;
        }
        for (enabled, name, op) in [
            (!self.before.is_empty(), "<", Control::Back),
            (!self.after.is_empty(), ">", Control::Forward),
            (self.folder() != 0, "..", Control::Parent),
        ] {
            if w < 610. {
                break;
            }
            if enabled {
                button(ui, x, 20., 30., name, op, TEXT, false);
            } else {
                ui.center(x, 20., 30., Mono, 15., name, EDGE);
            }
            x += 31.;
        }
        let mut end = w - 8.;
        if !self.marks.is_empty() {
            let eligible = self.importable_marks();
            let (caption, op) = if eligible == 0 {
                (
                    format!("{} marked x", self.marks.len()),
                    Control::ClearMarks,
                )
            } else {
                (format!("review {eligible} i"), Control::Review)
            };
            let width = ui.width(Mono, 15., &caption) + 19.;
            end -= width;
            button(ui, end, 20., width, &caption, op, ACCENT, true);
            end -= 5.;
        }
        if end - x > 223. {
            let caption = if self.view.order == Order::Match {
                "sort S".into()
            } else {
                format!("{} S", self.view.order.label())
            };
            let width = ui.width(Mono, 15., &caption) + 20.;
            end -= width;
            button(
                ui,
                end,
                20.,
                width - 2.,
                &caption,
                Control::SortMenu(Some(self.view.order)),
                if self.view.order == Order::Match {
                    MUTED
                } else {
                    BLUE
                },
                false,
            );
        }
        if end - x > 258. {
            end -= 91.;
            button(
                ui,
                end,
                20.,
                91.,
                "refresh R",
                Control::Refresh,
                MUTED,
                false,
            );
        }
        if (self.error.is_some() || !self.index.warnings.is_empty()) && end - x > 250. {
            end -= 84.;
            button(
                ui,
                end,
                20.,
                82.,
                "! issues",
                Control::Warnings,
                GOLD,
                false,
            );
        }
        if end - x > 300. {
            let caption = if self.worker.is_some() {
                "scanning".to_owned()
            } else {
                format!("{} found", self.result.len())
            };
            let width = ui.width(Mono, 14., &caption) + 18.;
            ui.center(
                end - width,
                20.,
                width,
                Mono,
                14.,
                &caption,
                if self.worker.is_some() { GOLD } else { MUTED },
            );
            end -= width;
        }
        let span = (end - x).min(394.);
        if end - span - x > 66. {
            let caption = match &self.view.scope {
                Scope::All => "./",
                Scope::Pinned => "pinned",
                Scope::Recent => "recent",
                Scope::Marked => "marked",
                Scope::Collection(name) => name.as_str(),
                Scope::Imported => "last import",
                Scope::Folder(path) => path.as_str(),
            };
            let width = end - span - x - 18.;
            let text = ui.compact(caption, width, 15., true);
            let hot = ui.target(x, 6., width, 27., Action::Project(Control::Parent));
            ui.label(
                x + 6.,
                20.,
                width,
                Mono,
                15.,
                &text,
                if hot { WHITE } else { BLUE },
            );
        }
        if span > 64. {
            ui.search(
                end - span,
                7.,
                span,
                if span > 288. {
                    "find  t:  path:  ext:  is:"
                } else {
                    "find"
                },
                self.query(),
                Prompt::Project,
                state,
            );
        }
    }

    fn draw_side(&self, ui: &mut Ui, focused: bool) {
        let w = self.side_width;
        let h = self.row_height;
        ui.box_at(0., 41., w, ui.h - 41., BASE);
        ui.box_at(w - 1., 40., 1., ui.h - 40., EDGE);
        for (row, item) in self
            .side
            .iter()
            .skip(self.view.side_offset)
            .take(self.side_page)
            .enumerate()
        {
            let i = self.view.side_offset + row;
            let y = TOP + row as f32 * h;
            let cy = y + h * 0.5;
            let (label, count) = match (i, item) {
                (0, _) => (
                    if w < 173. { "all" } else { "all items" },
                    Some(self.index.rows.len()),
                ),
                (1, _) => ("pinned", Some(self.pins.len())),
                (2, _) => ("recent", Some(self.recent.len())),
                (_, Scope::Marked) => ("marked", Some(self.marks.len())),
                (_, Scope::Collection(name)) => (
                    name.as_str(),
                    self.index.saved.get(name).map(|c| c.rows().len()),
                ),
                (_, Scope::Imported) => ("last import", None),
                (_, _)
                    if self.folder() != 0
                        && self.index.folders[self.folder()]
                            .parent
                            .map(|i| self.scope(i))
                            .as_ref()
                            == Some(item) =>
                {
                    ("../", None)
                }
                (_, Scope::Folder(path)) => (
                    path.rsplit('/').next().unwrap_or(path),
                    self.index
                        .folders
                        .get(self.index.folder(path))
                        .map(|f| f.count),
                ),
                _ => continue,
            };
            let selected = if self.view.left {
                i == self.view.side_cursor
            } else {
                *item == self.view.scope
            };
            let hot = ui.target(4., y, w - 10., h, Action::Project(Control::Folder(i)));
            if hot || selected {
                ui.box_at(
                    4.,
                    y,
                    w - 10.,
                    h - 1.,
                    if selected && focused && self.view.left {
                        ACTIVE
                    } else {
                        BAR
                    },
                );
            }
            let tint = if selected {
                ACCENT
            } else if hot {
                WHITE
            } else {
                TEXT
            };
            if i < 3 || matches!(item, Scope::Marked | Scope::Imported | Scope::Collection(_)) {
                let icon = match item {
                    Scope::Marked | Scope::Collection(_) => Icon::Frame,
                    Scope::Imported => Icon::Import,
                    _ => [Icon::Layers, Icon::Frame, Icon::Undo][i],
                };
                ui.icon(icon, 19., cy, 14., if i == 1 { GOLD } else { tint });
            } else {
                ui.icon(Icon::Folder, 19., cy, 14., BLUE);
            }
            let end = if let Some(n) = count.filter(|n| *n > 0) {
                let mut value = n.to_string();
                let available = w - 61. - ui.width(Mono, 15., label);
                if n >= 1000 && ui.width(Mono, 13., &value) > available {
                    value = if n >= 1_000_000 {
                        format!("{}M", n / 1_000_000)
                    } else {
                        format!("{}k", n / 1000)
                    };
                }
                let left = w - 17. - ui.width(Mono, 13., &value);
                ui.label(
                    left,
                    cy,
                    w - left,
                    Mono,
                    13.,
                    &value,
                    if selected { ACCENT } else { DIM },
                );
                left - 7.
            } else {
                w - 15.
            };
            let title = ui.compact(label, end - 34., 15., false);
            ui.label(34., cy, end - 34., Mono, 15., &title, tint);
            if focused && selected && self.view.left {
                ui.box_at(3., y, 2., h - 1., ACCENT);
            }
        }
        ui.rail_at(
            Pane::Folders,
            w,
            TOP,
            ui.h - TOP - 6.,
            self.view.side_offset,
            self.side.len(),
            self.side_page,
        );
    }

    fn draw_rows(&self, ui: &mut Ui, focused: bool) {
        let left = self.side_width + 5.;
        let right = ui.w - self.details_width;
        let w = right - left;
        let h = self.row_height;
        let go = right - 86.;
        let metric =
            if w > 332. && matches!(self.view.order, Order::Size | Order::Latest | Order::Uses) {
                go - 94.
            } else {
                go
            };
        let meta_space = metric - left;
        let path_w = if meta_space > 360. {
            (meta_space * 0.35).floor()
        } else {
            0.
        };
        let path = metric - path_w;
        let class = if meta_space > 289. { path - 83. } else { path };
        let start = left + 31.;
        if self.result.is_empty() {
            let hint = if self.worker.is_some() {
                "Indexing project..."
            } else if let Some(err) = &self.error {
                err
            } else if self.view.scope == Scope::Imported && self.query().is_empty() {
                "No additions in this scene   [ back"
            } else if self.view.scope == Scope::Pinned && self.pins.is_empty() {
                "Space pins the selected item"
            } else if self.view.scope == Scope::Recent && self.recent.is_empty() {
                "Open an asset to see it here"
            } else {
                "No matches   Esc clears search"
            };
            ui.center(
                left + 8.,
                (ui.h + TOP) * 0.5,
                w - 16.,
                Mono,
                15.,
                hint,
                MUTED,
            );
        }
        for (n, &index) in self
            .result
            .iter()
            .skip(self.view.offset)
            .take(self.page)
            .enumerate()
        {
            let i = self.view.offset + n;
            let entry = &self.index.rows[index];
            let (icon, tint) = entry.icon();
            let y = TOP + n as f32 * h;
            let cy = y + h * 0.5;
            let hover = ui.target(left, y, go - left, h, Action::Project(Control::Select(i)));
            let selected = i == self.view.selected;
            let pinned = self.pins.contains(&index);
            let marked = self.marks.contains(index);
            let background = if selected && focused {
                ACTIVE
            } else if marked {
                BAR
            } else if hover || selected {
                HOVER
            } else if i % 2 == 1 {
                BASE
            } else {
                RAIL
            };
            ui.box_at(left, y, w - 14., h - 1., background);
            if selected {
                ui.box_at(left, y, 2., h - 1., if focused { ACCENT } else { DIM });
            }
            let check = ui.target(left + 2., y, 28., h, Action::Project(Control::Toggle(i)));
            if check || marked || !self.marks.is_empty() {
                ui.center(
                    left + 2.,
                    cy,
                    28.,
                    Mono,
                    14.,
                    if marked { "[x]" } else { "[ ]" },
                    if check {
                        WHITE
                    } else if marked {
                        ACCENT
                    } else {
                        DIM
                    },
                );
            } else if pinned {
                ui.center(left + 3., cy, 22., Mono, 19., "*", GOLD);
            } else {
                ui.icon(icon, left + 15., cy, 14., tint);
            }
            let width = class - start - 10.;
            let owner = match &entry.item {
                Item::Definition { owner, .. } => owner.as_str(),
                _ => &self.index.folders[entry.folder].path,
            };
            let duplicate = self.index.duplicates.contains(index);
            let qualified;
            let name = if duplicate && path_w == 0. {
                qualified = format!(
                    "{} / {}",
                    entry.name,
                    owner.rsplit('/').next().unwrap_or(owner)
                );
                &qualified
            } else {
                &entry.name
            };
            let label = ui.compact(name, width, 15., false);
            ui.label(
                start,
                cy,
                width,
                Mono,
                15.,
                &label,
                if entry.missing {
                    RED
                } else if selected {
                    WHITE
                } else {
                    TEXT
                },
            );
            if class < path {
                ui.label(class, cy, 81., Mono, 14., &entry.kind, tint);
            }
            if path_w > 0. {
                let parent = if duplicate || metric < go {
                    owner
                } else {
                    &self.index.folders[entry.folder].path
                };
                let value = ui.compact(parent, path_w - 8., 14., true);
                ui.label(
                    path,
                    cy,
                    path_w - 8.,
                    Mono,
                    14.,
                    &value,
                    if duplicate { BLUE } else { MUTED },
                );
            }
            if metric < go {
                let value = match self.view.order {
                    Order::Size => entry.size.map_or_else(|| "-".into(), file_size),
                    Order::Latest => entry.modified.map_or_else(|| "-".into(), age),
                    Order::Uses => format!("{} refs", entry.uses),
                    _ => unreachable!(),
                };
                ui.label(metric, cy, go - metric, Mono, 14., &value, MUTED);
            }
            button(
                ui,
                go,
                cy,
                70.,
                action(entry),
                Control::Choose(i),
                if selected || hover { ACCENT } else { MUTED },
                false,
            );
        }
        ui.rail_at(
            Pane::Library,
            right,
            TOP,
            ui.h - TOP - 6.,
            self.view.offset,
            self.result.len(),
            self.page,
        );
    }
}

impl Library {
    fn details(&self, ui: &mut Ui) {
        let x = ui.w - self.details_width;
        let w = self.details_width;
        let start = x + 13.;
        ui.box_at(x, 41., w, ui.h - 41., BASE);
        ui.box_at(x, 40., 1., ui.h - 40., EDGE);
        let Some(entry) = self.selected() else {
            if self.worker.is_none() {
                ui.label(
                    start,
                    TOP + 16.,
                    w - 24.,
                    Mono,
                    15.,
                    "Select a result",
                    MUTED,
                );
            }
            return;
        };
        let (icon, tint) = entry.icon();
        let pinned = self.pins.contains(&self.result[self.view.selected]);
        ui.icon(icon, start + 9., TOP + 16., 16., tint);
        let title = ui.compact(&entry.name, w - 62., 16., false);
        ui.label(start + 26., TOP + 16., w - 62., Mono, 16., &title, WHITE);
        let mut line = TOP + 44.;
        let description = if entry.missing {
            "missing file".into()
        } else if let Item::Definition { owner, .. } = &entry.item {
            format!("{} / {} / {} direct", entry.kind, owner, entry.uses)
        } else {
            let bytes = entry.size.unwrap_or_default();
            let size = file_size(bytes);
            let label = if entry.current {
                "in scene"
            } else if entry.linked {
                "linked"
            } else {
                "source"
            };
            format!("{} / {size} / {label}", entry.kind)
        };
        ui.label(
            start,
            line,
            w - 22.,
            Mono,
            14.,
            &description,
            if entry.missing { RED } else { tint },
        );
        line += 25.;
        if line + 52. < ui.h {
            let path = ui.compact(&entry.path, w - 27., 14., true);
            let hot = ui.target(
                start,
                line - 11.,
                w - 23.,
                23.,
                Action::Project(Control::Locate),
            );
            ui.label(
                start,
                line,
                w - 24.,
                Mono,
                14.,
                &path,
                if hot { WHITE } else { MUTED },
            );
            line += 26.;
        }
        if line + 52. < ui.h {
            button(
                ui,
                start,
                line,
                115.,
                "copy path y",
                Control::Copy,
                BLUE,
                false,
            );
            button(
                ui,
                start + 121.,
                line,
                104.,
                "folder o",
                Control::Locate,
                BLUE,
                false,
            );
        }
        line += 28.;
        if line + 52. < ui.h {
            let marked = self.marks.contains(self.result[self.view.selected]);
            button(
                ui,
                start,
                line,
                114.,
                if marked { "unmark v" } else { "mark v" },
                Control::Toggle(self.view.selected),
                ACCENT,
                false,
            );
            button(
                ui,
                start + 121.,
                line,
                126.,
                "mark all ^A",
                Control::MarkAll,
                BLUE,
                false,
            );
        }
        let y = ui.h - 24.;
        ui.box_at(start, y - 21., w - 26., 1., EDGE);
        let main = action(entry);
        button(
            ui,
            start,
            y,
            119.,
            &format!("{main} Enter"),
            Control::Enter,
            ACCENT,
            true,
        );
        button(
            ui,
            start + 123.,
            y,
            62.,
            if pinned { "unpin" } else { "pin" },
            Control::Pin,
            GOLD,
            false,
        );
        if main != "uses" {
            button(
                ui,
                start + 188.,
                y,
                65.,
                "uses U",
                Control::References,
                MUTED,
                false,
            );
        }
    }
}

impl super::batch::Review {
    fn draw(&self, ui: &mut Ui) {
        use BatchOp::*;
        let w = ui.w;
        let count = self.inputs.len();
        let progress = self.progress();
        let mut x = w - 12.;
        ui.bar(true);
        ui.pane(true, "^4", Icon::Import, "import", 114.);
        let busy = progress.is_some();
        x -= 94.;
        button(
            ui,
            x,
            20.,
            94.,
            if busy { "cancel" } else { "back Esc" },
            Control::Batch(Back),
            MUTED,
            false,
        );
        if !busy {
            let caption = format!("add {count} Enter");
            let width = ui.width(Mono, 15., &caption) + 25.;
            x -= width + 6.;
            button(
                ui,
                x,
                20.,
                width,
                &caption,
                Control::Batch(Run),
                ACCENT,
                true,
            );
            if x > 423. {
                x -= 270.;
                ui.label(x, 20., 86., Mono, 14., "fallback", MUTED);
                button(
                    ui,
                    x + 79.,
                    20.,
                    25.,
                    "<",
                    Control::Batch(Fallback(-1)),
                    BLUE,
                    false,
                );
                let name = ui.compact(self.fallback(), 118., 15., false);
                ui.center(x + 105., 20., 121., Mono, 15., &name, TEXT);
                button(
                    ui,
                    x + 227.,
                    20.,
                    25.,
                    ">",
                    Control::Batch(Fallback(1)),
                    BLUE,
                    false,
                );
            }
        }
        let label = if let Some((n, cancelled)) = progress {
            let state = if cancelled {
                "cancelling"
            } else {
                "converting"
            };
            ui.box_at(0., 39., w * n as f32 / count as f32, 2., ACCENT);
            format!("{state}  {n} / {count}    {}", self.target)
        } else {
            if x < 390. {
                self.target
                    .strip_suffix(".scene.ron")
                    .or_else(|| self.target.strip_suffix(".layer.ron"))
                    .unwrap_or(&self.target)
                    .to_owned()
            } else {
                format!("->  {}", self.target)
            }
        };
        let target = ui.compact(&label, x - 132., 15., true);
        ui.label(
            117.,
            20.,
            x - 132.,
            Mono,
            15.,
            &target,
            if busy { GOLD } else { TEXT },
        );
        let bottom = ui.h - 34.;
        let h = ((bottom - TOP) / self.page as f32).min(30.);
        for (n, &index) in self
            .inputs
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(self.page)
        {
            let item = &self.entries[index];
            let y = TOP + (n - self.offset) as f32 * h;
            let cy = y + h * 0.5;
            let selected = n == self.selected;
            let hot = !busy
                && ui.target(
                    4.,
                    y,
                    w - 59.,
                    h,
                    Action::Project(Control::Batch(Select(n))),
                );
            let color = if selected {
                ACTIVE
            } else if hot {
                HOVER
            } else if n % 2 == 1 {
                BASE
            } else {
                RAIL
            };
            ui.box_at(5., y, w - 10., h - 1., color);
            ui.center(
                8.,
                cy,
                60.,
                Mono,
                14.,
                &(n + 1).to_string(),
                if selected { ACCENT } else { DIM },
            );
            ui.label(78., cy, 72., Mono, 15., &item.kind, GOLD);
            let path = ui.compact(&item.path, w - 213., 15., true);
            ui.label(
                154.,
                cy,
                w - 213.,
                Mono,
                15.,
                &path,
                if selected { WHITE } else { TEXT },
            );
            if !busy {
                button(
                    ui,
                    w - 47.,
                    cy,
                    34.,
                    "x",
                    Control::Batch(Remove(n)),
                    MUTED,
                    false,
                );
            }
        }
        ui.box_at(0., bottom + 1., w, 1., EDGE);
        let mut details = String::new();
        if self.skipped > 0 {
            details.push_str(&format!("{} skipped   ", self.skipped));
        }
        for (kind, n) in &self.kinds {
            if *n > 0 {
                details.push_str(&format!("{n} {kind}   "));
            }
        }
        if w > 780. {
            details.push_str("new sources only   duplicate names get suffixes   one undo group");
        } else {
            details.push_str("auto suffix   one undo");
        }
        let message = self.error.as_deref().unwrap_or(&details);
        let message = ui.compact(message, w - 26., 14., self.error.is_some());
        ui.label(
            14.,
            bottom + 17.,
            w - 26.,
            Mono,
            14.,
            &message,
            if self.error.is_some() { GOLD } else { MUTED },
        );
    }
}
