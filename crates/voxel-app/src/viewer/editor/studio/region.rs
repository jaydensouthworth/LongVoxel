//! Select two voxel corners, copy, then place exact grid stamps or
//! promote the selection to a model in Assets.
use super::{
    super::brush::{region::Region, Brush},
    draw::*,
    icons::Icon,
    *,
};
use anyhow::{bail, ensure, Context};
use voxel_scene::VoxelStamp;
use winit::keyboard::ModifiersState as Mods;
use RegionOp as Op;

fn numbers<const N: usize>(arg: &str) -> Result<[i64; N]> {
    let mut out = [0i64; N];
    let mut parts = arg
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    for item in &mut out {
        *item = parts
            .next()
            .with_context(|| format!("Enter {N} voxel coordinates"))?
            .parse()
            .context("Expected integer voxel coordinates")?;
    }
    ensure!(parts.next().is_none(), "Expected {N} voxel coordinates");
    Ok(out)
}

impl Editor {
    pub(super) fn run_region(&mut self, scene: &mut Scene, op: Op) -> Result<Request> {
        self.studio.state.timeline = None;
        self.studio.state.prefab = None;
        self.focus_dock(Focus::Viewport);
        match op {
            Op::Coordinates => {
                let area = self.brush.as_ref().and_then(|b| b.region_preview());
                let command = if let Some(([x, y, z], [a, b, c])) = area {
                    format!("region {x} {y} {z} {a} {b} {c}")
                } else {
                    "region ".into()
                };
                self.prompt(Prompt::Command, &command)?;
            }
            Op::Model => self.prompt(Prompt::Command, "extract ")?,
            _ => return self.region_op(scene, op).map(Request::from),
        }
        Ok(Request::Handled)
    }

    pub(super) fn region_command(
        &mut self,
        scene: &mut Scene,
        head: &str,
        arg: &str,
    ) -> Result<Request> {
        self.studio.state.timeline = None;
        self.studio.state.prefab = None;
        self.focus_dock(Focus::Viewport);
        match head {
            "region" | "yank" | "cut" => {
                if !arg.is_empty() {
                    let [x, y, z, a, b, c] = numbers(arg)?;
                    self.select_region(scene, [x, y, z], [a, b, c])?;
                }
                match head {
                    "yank" => self.run_region(scene, Op::Copy),
                    "cut" => self.run_region(scene, Op::Cut),
                    _ if arg.is_empty() => self.run_region(scene, Op::Select),
                    _ => Ok(Request::Handled),
                }
            }
            "paste" | "paste!" => {
                if arg.is_empty() {
                    self.run_region(scene, Op::Paste)?;
                    if head == "paste!"
                        && self
                            .brush
                            .as_ref()
                            .and_then(|b| b.region.as_ref())
                            .and_then(|r| r.paste_info())
                            .is_some_and(|(_, air, _)| !air)
                    {
                        self.run_region(scene, Op::Air)?;
                    }
                    return Ok(Request::Handled);
                }
                self.paste_at(scene, numbers(arg)?, head == "paste!")?;
                Ok(Request::Changed)
            }
            "extract" if arg.is_empty() => self.run_region(scene, Op::Model),
            "extract" => {
                self.make_region_model(scene, arg)?;
                Ok(Request::Handled)
            }
            _ => bail!("Unknown region operation"),
        }
    }

    pub(super) fn region_key(&self, key: KeyCode, mods: Mods) -> Option<Op> {
        use KeyCode::*;
        if key == KeyB && mods == Mods::SHIFT {
            return Some(Op::Select);
        }
        if self.studio.state.focus != Focus::Viewport {
            return None;
        }
        let b = self.brush.as_ref()?;
        if key == KeyT && mods.is_empty() {
            return Some(Op::Select);
        }
        let r = b.region.as_ref()?;
        let axis = match key {
            KeyH => Some((0, -1)),
            KeyL => Some((0, 1)),
            KeyJ => Some((2, 1)),
            KeyK => Some((2, -1)),
            BracketLeft => Some((1, -1)),
            BracketRight => Some((1, 1)),
            _ => None,
        };
        if let Some((i, d)) = axis {
            if mods.is_empty() {
                return Some(Op::Translate(i, d));
            }
            if mods == Mods::SHIFT {
                return Some(if r.paste_info().is_some() {
                    Op::Translate(i, d * 16)
                } else {
                    Op::Adjust(i, d)
                });
            }
        }
        if !mods.is_empty() {
            return None;
        }
        Some(match key {
            Enter | NumpadEnter => Op::Pick,
            KeyY => Op::Copy,
            KeyD => Op::Cut,
            KeyP => Op::Paste,
            KeyI => Op::Coordinates,
            KeyM => Op::Model,
            KeyR => Op::Turn(1),
            KeyX => Op::Turn(0),
            KeyZ => Op::Turn(2),
            KeyA => Op::Air,
            _ => return None,
        })
    }
}

fn button(ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, op: Op, enabled: bool, color: Color) {
    let hot = enabled && ui.target(x, y, w, 27., Action::Region(op));
    ui.box_at(x, y, w, 27., if hot { HOVER } else { BASE });
    ui.center(
        x,
        y + 13.,
        w,
        Mono,
        14.,
        title,
        if hot {
            WHITE
        } else if enabled {
            color
        } else {
            DIM
        },
    );
}

pub(super) fn draw(
    ui: &mut Ui,
    state: &State,
    scene: &Scene,
    brush: &Brush,
    region: &Region,
    clipboard: Option<&VoxelStamp>,
) {
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Viewport));
    ui.bar(focus);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    ui.pane(focus, "^3", Icon::Brush, "region", w - 46.);
    ui.small_button(w - 21., 20., Icon::Close, Action::Key(KeyCode::KeyB));
    let paste = region.paste_info();
    let picked = region.selected().is_some();
    let ready = !region.pending();
    let bounds = brush.region_preview();
    let width = w - 26.;
    let wide = (width - 6.) * 0.5;
    let col = (width - 12.) / 3.;
    let title = if !ready {
        "...  working"
    } else if paste.is_some() {
        ">  paste preview"
    } else if picked {
        "=  selected"
    } else if region.picking_end() {
        "2  opposite corner"
    } else {
        "1  first corner"
    };
    ui.label(
        14.,
        64.,
        w - 92.,
        Bold,
        15.,
        title,
        if paste.is_some() { ACCENT } else { GOLD },
    );
    button(ui, w - 80., 51., 67., "new t", Op::Select, ready, BLUE);
    let compact = ui.h < 555.;
    let line = if compact { 21. } else { 26. };
    let coord = |p: [i64; 3]| format!("{}  {}  {}", p[0], p[1], p[2]);
    if let Some((lo, hi)) = bounds {
        for (i, (key, value)) in [("lo", coord(lo)), ("hi", coord(hi))]
            .into_iter()
            .enumerate()
        {
            let y = 94. + i as f32 * line;
            ui.label(14., y, 38., Mono, 14., key, MUTED);
            ui.label(
                48.,
                y,
                w - 56.,
                Mono,
                if value.len() > 28 { 12. } else { 14. },
                &value,
                TEXT,
            );
        }
    } else {
        ui.label(
            14.,
            94.,
            width,
            Mono,
            14.,
            "Aim at a voxel or the grid",
            MUTED,
        );
        ui.label(
            14.,
            94. + line,
            width,
            Mono,
            14.,
            "Click or Enter to set",
            TEXT,
        );
    }
    let y = 86. + line * 2.;
    let dims = paste
        .map(|(s, _, _)| s.size())
        .or_else(|| bounds.and_then(|(lo, hi)| VoxelStamp::dimensions(lo, hi).ok()));
    let label = if let Some([x, y, z]) = dims {
        format!("{x} x {y} x {z} vox")
    } else if bounds.is_some() {
        "too large".to_owned()
    } else {
        "bounds".to_owned()
    };
    ui.label(
        14.,
        y + 12.,
        width - 75.,
        Bold,
        15.,
        &label,
        if dims.is_none() && bounds.is_some() {
            RED
        } else {
            BLUE
        },
    );
    button(ui, w - 80., y, 67., "edit i", Op::Coordinates, ready, BLUE);
    let y = y + 38.;
    if let Some((stamp, air, offset)) = paste {
        ui.label(
            14.,
            y + 10.,
            width,
            Mono,
            14.,
            &format!("offset  {}", coord(offset)),
            MUTED,
        );
        for (i, (label, axis)) in [("X  x", 0), ("Y  r", 1), ("Z  z", 2)]
            .into_iter()
            .enumerate()
        {
            button(
                ui,
                13. + (col + 6.) * i as f32,
                y + 28.,
                col,
                label,
                Op::Turn(axis),
                ready,
                [RED, ACCENT, BLUE][axis],
            );
        }
        button(
            ui,
            13.,
            y + 61.,
            wide,
            if air { "[x] air a" } else { "[ ] air a" },
            Op::Air,
            ready,
            if air { GOLD } else { TEXT },
        );
        button(
            ui,
            19. + wide,
            y + 61.,
            wide,
            "model m",
            Op::Model,
            ready && stamp.occupied() > 0,
            BLUE,
        );
    } else {
        ui.label(14., y + 10., width, Mono, 14., "selection", BLUE);
        button(
            ui,
            13.,
            y + 28.,
            wide,
            "copy y",
            Op::Copy,
            ready && picked,
            ACCENT,
        );
        button(
            ui,
            19. + wide,
            y + 28.,
            wide,
            "cut d",
            Op::Cut,
            ready && picked,
            RED,
        );
        button(
            ui,
            13.,
            y + 61.,
            wide,
            "paste p",
            Op::Paste,
            ready && clipboard.is_some(),
            ACCENT,
        );
        button(
            ui,
            19. + wide,
            y + 61.,
            wide,
            "model m",
            Op::Model,
            ready && picked,
            BLUE,
        );
    }
    let y = y + 101.;
    let layer = brush.layer_name();
    let shared = scene.shared_edit_store(layer);
    ui.label(
        14.,
        y + 8.,
        width,
        Bold,
        15.,
        if shared {
            "write layer  [shared]"
        } else {
            "write layer"
        },
        if shared { GOLD } else { BLUE },
    );
    button(ui, 13., y + 24., 32., "<", Op::Layer(-1), ready, ACCENT);
    button(ui, w - 45., y + 24., 32., ">", Op::Layer(1), ready, ACCENT);
    ui.center(48., y + 38., w - 96., Mono, 15., layer, TEXT);
    let y = y + 65.;
    ui.box_at(14., y, width, 1., EDGE);
    let summary = clipboard
        .map(|s| format!("{} solid   {} materials", s.occupied(), s.palette().len()))
        .unwrap_or_else(|| "empty".into());
    ui.label(14., y + 20., width, Bold, 15., "clipboard", BLUE);
    ui.label(14., y + 20. + line, width, Mono, 14., &summary, TEXT);
    for (i, msg) in [
        "h l   [ ]   k j    X Y Z",
        if paste.is_some() {
            "Shift    nudge by 16"
        } else {
            "Shift    resize high corner"
        },
        "Esc      close region",
    ]
    .into_iter()
    .enumerate()
    {
        let pos = y + 35. + line * (2 + i) as f32;
        if pos < ui.h - 49. {
            ui.label(14., pos, width, Mono, 14., msg, MUTED);
        }
    }
    if ui.h > y + 90. + line {
        button(
            ui,
            13.,
            ui.h - 42.,
            width,
            "back to brush",
            Op::Brush,
            ready,
            ACCENT,
        );
    }
}
