use super::super::brush::{Brush, Form, ToolAction};
use super::{draw::*, icons::Icon, Action, Focus, Scene, State};
use ToolAction::*;

fn button(
    ui: &mut Ui,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    action: ToolAction,
    active: bool,
    tint: Color,
) {
    let hot = ui.target(x, y, w, 28., Action::Brush(action));
    ui.box_at(
        x,
        y,
        w,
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
        x + 1.,
        y + 14.,
        w - 2.,
        Mono,
        15.,
        label,
        if active || hot { tint } else { TEXT },
    );
    if active {
        ui.box_at(x, y + 26., w, 2., tint);
    }
}

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene, brush: &Brush) {
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Viewport));
    ui.bar(focus);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    ui.pane(focus, "^3", Icon::Brush, "voxel brush", w - 47.);
    ui.small_button(w - 21., 20., Icon::Close, Action::Key(super::KeyCode::KeyB));
    let (form, size, carve, sample) = brush.settings();
    let slot = (w - 22.) / 3.;
    let edge = (w - 33.).min(49.);
    let mat = brush.material_name();
    let id = scene.material(mat).unwrap_or(0);
    let color = scene.materials().albedo(id);
    let albedo = |scale| super::thumbnail::albedo(color, scale);
    ui.box_at(14., 55., edge, edge, albedo(1.));
    ui.box_at(14., 55. + edge * 0.8, edge, edge * 0.2, albedo(0.67));
    ui.label(77., 68., w - 90., Bold, 17., mat, WHITE);
    ui.label(
        77.,
        91.,
        w - 90.,
        Mono,
        14.,
        &format!("material #{id}"),
        MUTED,
    );
    for (i, (name, act, active, tint)) in [
        ("add", Carve(false), !sample && !carve, ACCENT),
        ("carve", Carve(true), !sample && carve, RED),
        ("sample", Pick, sample, BLUE),
    ]
    .into_iter()
    .enumerate()
    {
        button(
            ui,
            13. + i as f32 * slot,
            121.,
            slot - 4.,
            name,
            act,
            active,
            tint,
        );
    }
    ui.label(14., 176., w - 128., Bold, 15., "shape", BLUE);
    let hot = ui.target(
        w - 112.,
        161.,
        96.,
        28.,
        Action::Region(super::RegionOp::Select),
    );
    ui.label(
        w - 108.,
        176.,
        94.,
        Mono,
        14.,
        "region t",
        if hot { WHITE } else { ACCENT },
    );
    for (i, (name, kind)) in [
        ("box", Form::Block),
        ("ball", Form::Ball),
        ("slab", Form::Slab),
    ]
    .into_iter()
    .enumerate()
    {
        button(
            ui,
            13. + i as f32 * slot,
            194.,
            slot - 4.,
            name,
            Shape(kind),
            kind == form,
            ACCENT,
        );
    }
    let unit = scene.frame().voxel_m;
    ui.label(14., 250., 110., Bold, 15., "size", BLUE);
    let dim = unit * size as f64;
    let length = if dim < 1. {
        format!("{:.2} cm", dim * 100.)
    } else {
        format!("{:.3} m", dim)
    };
    ui.label(w - 105., 250., 94., Mono, 15., &length, MUTED);
    button(ui, 14., 268., 32., "−", Grow(-1), false, ACCENT);
    let hot = ui.target(49., 268., w - 98., 28., Action::SizePrompt);
    ui.box_at(49., 268., w - 98., 28., if hot { HOVER } else { BASE });
    ui.center(49., 282., w - 98., Mono, 15., &format!("{size} vox"), GOLD);
    button(ui, w - 46., 268., 32., "+", Grow(1), false, ACCENT);
    let preset = (w - 22.) / 6.;
    for (i, n) in [1, 3, 7, 16, 32, 64].into_iter().enumerate() {
        button(
            ui,
            14. + i as f32 * preset,
            302.,
            preset - 5.,
            &n.to_string(),
            Size(n),
            size == n,
            ACCENT,
        );
    }
    for (y, name, item, change) in [
        (
            354.,
            "write layer",
            brush.layer_name(),
            Layer as fn(isize) -> ToolAction,
        ),
        (421., "material", mat, Material),
    ] {
        let shared = name == "write layer" && scene.shared_edit_store(item);
        let label = if shared {
            "write layer  [shared]"
        } else {
            name
        };
        ui.label(
            14.,
            y,
            w - 27.,
            Bold,
            15.,
            label,
            if shared { GOLD } else { BLUE },
        );
        button(ui, 14., y + 17., 32., "<", change(-1), false, ACCENT);
        ui.center(48., y + 31., w - 96., Mono, 15., item, TEXT);
        button(ui, w - 46., y + 17., 32., ">", change(1), false, ACCENT);
    }
    ui.box_at(14., 484., w - 28., 1., EDGE);
    ui.label(
        14.,
        507.,
        w - 27.,
        Mono,
        14.,
        if sample {
            "Click a face to sample"
        } else if form == Form::Slab {
            "Drag a rectangle on a face"
        } else {
            "Click a face to stamp"
        },
        ACCENT,
    );
    for (i, (key, help)) in [
        ("[ ]", "smaller / larger"),
        ("x", "add / carve"),
        ("s", "sample material"),
        ("v", "cycle shape"),
        ("Esc", "return to selection"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 537. + i as f32 * 24.;
        ui.label(14., y, 52., Mono, 14., key, GOLD);
        ui.label(68., y, w - 85., Mono, 14., help, MUTED);
    }
}
