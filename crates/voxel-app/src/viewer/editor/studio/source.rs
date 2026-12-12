//! A directory listing in the Assets dock. Directory shortcuts stay
//! in the left gutter as the user navigates and narrows the results.
use super::{
    super::assets::source::{Op, Picker},
    draw::*,
    icons::Icon,
    Action,
};
use unicode_segmentation::UnicodeSegmentation;

const TOP: f32 = 43.;
const ROW: f32 = 26.;
fn footer(h: f32) -> f32 {
    if h >= 200. {
        26.
    } else {
        0.
    }
}
pub(super) fn page(h: f32) -> usize {
    (((h - TOP - footer(h) - 2.) / ROW).floor() as usize).max(1)
}
fn place(ui: &mut Ui, picker: &Picker, label: &str, key: &str, op: Op, x: f32, y: f32, w: f32) {
    let active = picker.current(op);
    let enabled = picker.available(op);
    let hot = enabled && ui.target(x, y, w, ROW, Action::Source(op));
    if hot || active {
        ui.box_at(x, y, w, ROW - 1., if hot { HOVER } else { ACTIVE });
    }
    let cy = y + ROW * 0.5;
    ui.center(
        x + 4.,
        cy,
        22.,
        Mono,
        14.,
        key,
        if !enabled { DIM } else { ACCENT },
    );
    ui.label(
        x + 32.,
        cy,
        w - 34.,
        Mono,
        15.,
        label,
        if active || hot {
            WHITE
        } else if enabled {
            TEXT
        } else {
            DIM
        },
    );
}

pub(super) fn draw(ui: &mut Ui, picker: &Picker) {
    let (w, h) = (ui.w, ui.h);
    let sidebar = if w > 485. { 144. } else { 106. };
    let q = (w * 0.29).clamp(86., 278.);
    let sx = w - q - 43.;
    ui.bar(true);
    let up = ui.target(4., 5., 31., 31., Action::Source(Op::Up));
    ui.icon(Icon::Undo, 20., 20., 17., if up { WHITE } else { ACCENT });
    let n = ((sx - 54.) / ui.width(Mono, 15., " ")).max(1.) as usize;
    let path = &picker.label;
    let tail = match path.grapheme_indices(true).rev().nth(n.saturating_sub(2)) {
        Some((i, _)) if i > 0 => format!("…{}", &path[i..]),
        _ => path.clone(),
    };
    ui.label(41., 20., sx - 46., Mono, 15., &tail, BLUE);
    let hot = ui.target(sx, 7., q, 26., Action::Source(Op::Search));
    ui.box_at(sx, 7., q, 26., BASE);
    ui.icon(Icon::Search, sx + 13., 20., 14., MUTED);
    if picker.typing {
        ui.input_text(sx + 27., 20., q - 34., &picker.search, 15.);
        ui.box_at(sx, 32., q, 1., ACCENT);
    } else if picker.search.text.is_empty() {
        ui.label(
            sx + 26.,
            20.,
            q - 32.,
            Mono,
            14.,
            "/ filter",
            if hot { WHITE } else { MUTED },
        );
    } else {
        ui.label(
            sx + 26.,
            20.,
            q - 32.,
            Mono,
            14.,
            &picker.search.text,
            ACCENT,
        );
    }
    ui.small_button(w - 20., 20., Icon::Close, Action::Source(Op::Back));
    let end = h - footer(h);
    ui.box_at(sidebar - 1., TOP - 3., 1., end - TOP + 3., EDGE);
    for (i, (key, label, op)) in [
        ("s", "scenes", Op::Scenes),
        ("a", "layer", Op::Layer),
        ("p", "project", Op::Root),
        ("H", "home", Op::Home),
        ("h", "../", Op::Up),
        ("r", "refresh", Op::Refresh),
    ]
    .into_iter()
    .enumerate()
    .take(picker.page)
    {
        place(
            ui,
            picker,
            label,
            key,
            op,
            4.,
            TOP + i as f32 * ROW,
            sidebar - 9.,
        );
    }
    let x = sidebar + 6.;
    let width = (w - x - 10.).max(0.);
    if picker.pending() || picker.len() == 0 {
        let message = if picker.pending() {
            "Reading directory…"
        } else if let Some(error) = &picker.error {
            error
        } else if picker.search.text.is_empty() {
            "No supported files   h  Parent"
        } else {
            "No matches   Esc  Clear"
        };
        ui.label(
            x + 10.,
            TOP + 16.,
            width - 16.,
            Mono,
            14.,
            message,
            if picker.error.is_some() { RED } else { MUTED },
        );
    }
    for i in picker.offset..(picker.offset + picker.page).min(picker.len()) {
        let Some(file) = picker.entry(i) else { break };
        let selected = i == picker.cursor;
        let y = TOP + ROW * (i - picker.offset) as f32;
        let cy = y + ROW / 2.;
        let hot = ui.target(x, y, width, ROW, Action::Source(Op::Select(i)));
        if hot || selected {
            ui.box_at(x, y, width, ROW - 1., if selected { ACTIVE } else { HOVER });
        }
        if selected {
            ui.box_at(x, y, 2., ROW - 1., ACCENT);
        }
        let (icon, tint) = match file.kind {
            "dir" => (Icon::Folder, BLUE),
            "WAV" => (Icon::Sound, PURPLE),
            "GLB" => (Icon::Walker, GOLD),
            "recipe" => (Icon::Tune, GOLD),
            _ => (Icon::Cube, ACCENT),
        };
        ui.icon(icon, x + 18., cy, 16., tint);
        let right = if width > 250. { 92. } else { 8. };
        ui.label(
            x + 36.,
            cy,
            width - 36. - right,
            Mono,
            15.,
            &file.name,
            if selected || hot {
                WHITE
            } else if file.directory {
                BLUE
            } else {
                TEXT
            },
        );
        if width > 250. {
            ui.label(
                x + width - 83.,
                cy,
                62.,
                Mono,
                13.,
                file.kind,
                if selected { ACCENT } else { MUTED },
            );
            if file.directory {
                ui.icon(Icon::Chevron, x + width - 16., cy, 13., MUTED);
            }
        }
    }
    ui.scroll(TOP, end - TOP, picker.offset, picker.len(), picker.page);
    if end < h {
        let cy = end + 13.;
        ui.box_at(0., end, w, 1., EDGE);
        let text = if picker.hidden {
            "[x] hidden"
        } else {
            "[ ] hidden"
        };
        let hot = ui.target(3., end, sidebar - 8., 26., Action::Source(Op::Hidden));
        ui.label(
            10.,
            cy,
            sidebar - 12.,
            Mono,
            14.,
            text,
            if hot || picker.hidden { ACCENT } else { MUTED },
        );
        let hint = if picker.typing {
            "Enter  Open   Tab  List   Esc  Clear"
        } else if w > 855. {
            "j k  Move   h  Up   l  Open   .  Hidden   Tab  Path   Esc  Back"
        } else {
            "h  Up   l  Open   Tab  Path"
        };
        ui.label(x + 8., cy, width - 94., Mono, 13., hint, MUTED);
        ui.label(
            w - 90.,
            cy,
            88.,
            Mono,
            13.,
            &format!(
                "{}/{}",
                if picker.len() == 0 {
                    0
                } else {
                    picker.cursor + 1
                },
                picker.len()
            ),
            ACCENT,
        );
    }
}
