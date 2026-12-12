use super::{draw::*, icons::Icon, Action, Focus, KeyCode, Prompt, Scene, State, Tool, TraceRate};

impl Ui<'_> {
    pub(super) fn small_button(&mut self, x: f32, cy: f32, icon: Icon, action: Action) {
        let hot = self.target(x - 14., cy - 14., 28., 28., action);
        if hot {
            self.box_at(x - 14., cy - 14., 28., 28., HOVER);
        }
        self.icon(icon, x, cy, 16., if hot { ACCENT } else { TEXT });
    }

    pub(super) fn search(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        label: &str,
        value: &str,
        prompt: Prompt,
        state: &State,
    ) {
        let active = state.editing(prompt);
        let hot = self.target(x, y, w, 26., Action::Prompt(prompt));
        self.box_at(x, y, w, 26., BASE);
        self.border(
            x,
            y,
            w,
            26.,
            if active {
                ACCENT
            } else if hot {
                DIM
            } else {
                EDGE
            },
        );
        self.icon(
            Icon::Search,
            x + 14.,
            y + 13.,
            14.,
            if active { ACCENT } else { MUTED },
        );
        if active {
            self.editor_text(x + 27., y + 13., w - 37., state, 15.);
        } else if value.is_empty() {
            self.label(x + 27., y + 13., w - 52., Sans, 15., label, MUTED);
            self.center(x + w - 24., y + 13., 20., Mono, 15., "/", DIM);
        } else {
            self.label(x + 27., y + 13., w - 50., Mono, 15., value, TEXT);
            self.icon(Icon::Close, x + w - 13., y + 13., 12., MUTED);
            self.target(x + w - 26., y, 26., 26., Action::Clear(prompt));
        }
    }

    pub(super) fn editor_text(&mut self, x: f32, cy: f32, width: f32, state: &State, px: f32) {
        let Some(i) = state.input.as_ref() else {
            return;
        };
        let mut first = 0;
        let mut cursor = self.width(Mono, px, &i.text[..i.cursor]);
        if cursor > width - 5. {
            for (byte, c) in i.text[..i.cursor].char_indices() {
                first = byte + c.len_utf8();
                cursor -= self.width(Mono, px, &i.text[byte..first]);
                if cursor <= width - 5. {
                    break;
                }
            }
        }
        if i.replace {
            self.box_at(x - 1., cy - 9., (cursor + 2.).min(width), 18., ACTIVE);
        }
        self.label(x, cy, width, Mono, px, &i.text[first..], WHITE);
        self.box_at(x + cursor, cy - 8., 1.5, 16., ACCENT);
    }
}

pub(super) fn title(ui: &mut Ui, state: &State, scene: &Scene) {
    let w = ui.w;
    let y = ui.h * 0.5;
    ui.box_at(0., 0., w, ui.h, BASE);
    ui.box_at(0., ui.h - 1., w, 1., EDGE);
    // Stacked voxel mark, drawn on the window grid at every DPI.
    for (dx, dy, c) in [
        (0., 0., ACCENT),
        (0., 8., [66, 178, 139]),
        (0., 16., [48, 138, 113]),
        (8., 16., [66, 178, 139]),
        (16., 16., ACCENT),
        (8., 8., [120, 192, 176]),
        (16., 0., [199, 249, 219]),
    ] {
        ui.box_at(16. + dx, y - 11.5 + dy, 7., 7., c);
    }
    ui.label(50., y, 104., Sans, 22., "LongVoxel", WHITE);
    let mid = w * 0.5;
    if w > 730. {
        ui.icon(Icon::Chevron, 159., y, 14., DIM);
        ui.icon(Icon::Layers, 185., y, 16., MUTED);
        ui.label(201., y, mid - 305., Mono, 16., scene.name(), TEXT);
        if state.modified {
            let x = 201. + ui.width(Mono, 16., scene.name()).min(mid - 305.) + 9.;
            ui.line([x, y], [x, y], 6., GOLD);
        }
    }
    if let Some(paused) = state.playing {
        let start = (mid - 143.).max(if w > 515. { 162. } else { 12. });
        for (i, (action, icon, label, hint)) in [
            (Action::Play, Icon::Stop, "Stop", "F5"),
            if paused {
                (Action::Pause, Icon::Play, "Resume", "F6")
            } else {
                (Action::Pause, Icon::Pause, "Pause", "F6")
            },
            (Action::Step, Icon::Chevron, "Step", "F7"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = start + i as f32 * 111.;
            let hot = ui.target(x, y - 15., 106., 30., action);
            ui.box_at(
                x,
                y - 15.,
                106.,
                30.,
                if hot {
                    HOVER
                } else if i == 0 || paused && i == 1 {
                    ACTIVE
                } else {
                    BAR
                },
            );
            ui.icon(icon, x + 14., y, 14., if i == 0 { ACCENT } else { TEXT });
            ui.label(x + 27., y, 59., Sans, 16., label, WHITE);
            ui.label(x + 85., y, 21., Mono, 13., hint, MUTED);
        }
        if w > 940. {
            ui.label(w - 181., y, 158., Mono, 14., "Read-only preview", MUTED);
        }
        return;
    }
    if w >= 530. {
        let start = mid - 80.;
        let hot = ui.target(start, y - 15., 80., 30., Action::Play);
        ui.box_at(
            start,
            y - 15.,
            80.,
            30.,
            if hot { [145, 242, 207] } else { ACCENT },
        );
        ui.icon(Icon::Play, start + 20., y, 14., BASE);
        ui.label(start + 36., y, 43., Sans, 18., "Play", BASE);
        ui.label(start + 91., y, 62., Mono, 14., "F5", DIM);
    }
    if w > 725. {
        ui.small_button(w - 288., y, Icon::Undo, Action::Undo);
        ui.small_button(w - 254., y, Icon::Redo, Action::Redo);
        ui.box_at(w - 229., y - 10., 1., 20., EDGE);
        let hot = ui.target(w - 216., y - 15., 108., 30., Action::Save);
        if hot {
            ui.box_at(w - 216., y - 15., 108., 30., HOVER);
        }
        ui.icon(
            Icon::Save,
            w - 201.,
            y,
            16.,
            if state.modified { ACCENT } else { TEXT },
        );
        ui.label(w - 184., y, 48., Sans, 16., "Save", TEXT);
        ui.label(w - 143., y, 47., Mono, 13., "^S", MUTED);
    }
    if w > 275. {
        ui.small_button(w - 89., y, Icon::Command, Action::Prompt(Prompt::Command));
        ui.small_button(w - 51., y, Icon::Tune, Action::Settings);
        ui.label(w - 35., y, 30., Mono, 13., "F2", MUTED);
    }
}

pub(super) fn tools(ui: &mut Ui, state: &State, tool: Tool, brush: bool) {
    let focus = state.focus == Focus::Viewport;
    let w = ui.w;
    ui.bar(focus);
    if let Some(paused) = state.playing {
        ui.icon(Icon::Camera, 21., 20., 17., ACCENT);
        ui.label(40., 20., 62., Sans, 18., "Game", WHITE);
        ui.label(
            109.,
            20.,
            w - 115.,
            Mono,
            14.,
            if paused { "Paused" } else { "Playing" },
            if paused { GOLD } else { ACCENT },
        );
        ui.box_at(0., ui.h - 2., w, 2., if paused { GOLD } else { ACCENT });
        return;
    }
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Viewport));
    let mut x = 10.;
    if w > 560. {
        ui.icon(
            Icon::World,
            21.,
            20.,
            16.,
            if focus { ACCENT } else { MUTED },
        );
        ui.label(39., 20., 55., Sans, 18., "Scene", WHITE);
        ui.box_at(98., 10., 1., 20., EDGE);
        x = 110.;
    }
    for (icon, key, label, active) in [
        (Icon::Move, KeyCode::KeyW, "W", tool == Tool::Move && !brush),
        (
            Icon::Rotate,
            KeyCode::KeyE,
            "E",
            tool == Tool::Rotate && !brush,
        ),
        (
            Icon::Scale,
            KeyCode::KeyR,
            "R",
            tool == Tool::Scale && !brush,
        ),
        (Icon::Brush, KeyCode::KeyB, "B", brush),
        (Icon::Frame, KeyCode::KeyF, "F", false),
    ] {
        let width = if w > 450. { 47. } else { 29. };
        let action = if key == KeyCode::KeyF {
            Action::Frame
        } else {
            Action::Key(key)
        };
        let hot = ui.target(x, 6., width, 28., action);
        if active || hot {
            ui.box_at(x, 6., width, 28., if active { ACTIVE } else { HOVER });
        }
        ui.icon(icon, x + 15., 20., 16., if active { ACCENT } else { TEXT });
        if width > 30. {
            ui.label(
                x + 29.,
                20.,
                17.,
                Mono,
                14.,
                label,
                if active { ACCENT } else { MUTED },
            );
        }
        x += width + 2.;
    }
    if w > x + 190. {
        let mode = match state.rate() {
            TraceRate::Full => "1/1",
            TraceRate::Half => "1/2",
            TraceRate::Quarter => "1/4",
            TraceRate::Eighth => "1/8",
            TraceRate::Sixteenth => "1/16",
            _ => "Auto",
        };
        let hot = ui.target(w - 185., 6., 131., 28., Action::Quality);
        if hot {
            ui.box_at(w - 185., 6., 131., 28., HOVER);
        }
        ui.label(w - 174., 20., 64., Sans, 16., "Preview", MUTED);
        ui.label(w - 108., 20., 36., Mono, 15., mode, TEXT);
        ui.icon(Icon::Down, w - 67., 20., 13., MUTED);
        ui.box_at(w - 48., 10., 1., 20., EDGE);
    }
    ui.small_button(w - 23., 20., Icon::Expand, Action::Solo);
}

pub(super) fn status(ui: &mut Ui, state: &State, scene: &Scene, notice: Option<&str>) {
    let w = ui.w;
    let h = ui.h;
    let y = h * 0.5;
    ui.box_at(0., 0., w, h, BASE);
    ui.box_at(0., 0., w, 1., EDGE);
    if let Some(paused) = state.playing {
        ui.box_at(0., 0., 83., h, if paused { GOLD } else { ACCENT });
        ui.center(
            0.,
            y,
            83.,
            Mono,
            15.,
            if paused { "PAUSED" } else { "PLAY" },
            BASE,
        );
        ui.label(99.,y,w-112.,Mono,14.,notice.unwrap_or(if paused {
            "F7  Step    F6  Resume    F5  Stop and restore scene"
        } else {
            "Click game to capture mouse    Esc  Release    F6  Pause    F5  Stop and restore scene"
        }), TEXT);
        return;
    }
    if state.editing(Prompt::Command) {
        ui.label(15., y, 18., Mono, 18., ":", ACCENT);
        ui.editor_text(26., y, w - 44., state, 16.);
        return;
    }
    let (mode, c) = if state.input.is_some() {
        ("INSERT", GOLD)
    } else {
        ("NORMAL", ACCENT)
    };
    ui.box_at(0., 0., 83., h, c);
    ui.center(0., y, 83., Mono, 15., mode, BASE);
    let name = match state.focus {
        Focus::Tree => "Hierarchy",
        Focus::Assets => "Assets",
        Focus::Inspector => "Inspector",
        Focus::Viewport => "Viewport",
    };
    ui.label(99., y, 82., Mono, 14., name, TEXT);
    let content = if state.chord == Some(KeyCode::KeyW) {
        "^W  h j k l  Choose panel"
    } else if state.chord == Some(KeyCode::KeyG) {
        "g  Top"
    } else if let Some(n) = notice {
        n
    } else if state.input.is_some() {
        "Enter  Apply    Esc  Cancel"
    } else {
        match state.focus {
            Focus::Tree => "j k  Move    h l  Fold    f  Frame    /  Search    :  Command",
            Focus::Inspector => "j k  Field    i  Edit    Enter  Apply    :  Command",
            Focus::Assets => "h j k l  Browse    Enter  Place    /  Search    I  Import",
            Focus::Viewport if w > 1370. => {
                "RMB  Fly    MMB  Pan    Shift+MMB  Orbit    F  Frame    ^W  Panels    :  Command"
            }
            Focus::Viewport => "RMB  Fly    F  Frame    ^W  Panels    :  Command",
        }
    };
    ui.label(
        192.,
        y,
        w - 192. - if w > 1060. { 276. } else { 12. },
        Mono,
        14.,
        content,
        if notice.is_some() { GOLD } else { MUTED },
    );
    if w > 1060. {
        ui.label(
            w - 253.,
            y,
            142.,
            Mono,
            14.,
            &format!("{:.2} cm voxels", scene.frame().voxel_m * 100.),
            MUTED,
        );
        ui.box_at(w - 112., 6., 1., h - 12., EDGE);
        ui.label(
            w - 96.,
            y,
            89.,
            Mono,
            14.,
            if state.modified { "Modified" } else { "Saved" },
            if state.modified { GOLD } else { ACCENT },
        );
    }
}
