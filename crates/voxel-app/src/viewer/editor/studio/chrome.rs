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
        self.box_at(
            x,
            y + 25.,
            w,
            1.,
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
            self.label(x + 27., y + 13., w - 52., Mono, 15., label, MUTED);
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
        self.input_text(x, cy, width, &i.line, px);
    }

    pub(super) fn input_text(
        &mut self,
        x: f32,
        cy: f32,
        width: f32,
        line: &super::EditLine,
        px: f32,
    ) {
        use unicode_segmentation::UnicodeSegmentation;
        let cell = self.width(Mono, px, " ");
        if width < cell {
            return;
        }
        // Walk back only as far as the field can show. Long import paths can
        // be thousands of characters and only the visible glyphs need targets.
        let mut start = line.cursor;
        let mut before = 0.;
        for (byte, g) in line.text[..line.cursor].grapheme_indices(true).rev() {
            let w = self.width(Mono, px, g);
            if before + w + cell > width {
                break;
            }
            start = byte;
            before += w;
        }
        let selection = line.selection();
        let mut end = start;
        let mut dx = 0.;
        let mut prev = 0.;
        for (index, g) in line.text[start..].grapheme_indices(true) {
            let w = self.width(Mono, px, g);
            let pos = start + index;
            let mid = (dx + w * 0.5).min(width);
            self.target(x + prev, cy - 11., mid - prev, 22., Action::Caret(pos));
            prev = mid;
            end = pos + g.len();
            if selection.contains(&pos) {
                self.box_at(x + dx, cy - 9., w.min(width - dx), 18., ACTIVE);
            }
            dx += w;
            if dx >= width {
                break;
            }
        }
        self.target(x + prev, cy - 11., width - prev, 22., Action::Caret(end));
        self.label(x, cy, width, Mono, px, &line.text[start..end], WHITE);
        let caret = x + before;
        self.box_at(caret, cy - 9., cell, 18., ACCENT);
        if let Some(g) = line.text[line.cursor..].graphemes(true).next() {
            self.label(caret, cy, cell, Mono, px, g, BASE);
        }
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
    let mid = w * 0.5;
    let hot = state.playing.is_none()
        && ui.target(
            4.,
            4.,
            151.,
            ui.h - 8.,
            Action::Menu(super::menu::Tab::File),
        );
    ui.label(
        49.,
        y,
        96.,
        Bold,
        19.,
        "LongVoxel",
        if hot { ACCENT } else { WHITE },
    );
    if state.playing.is_none() && w > 494. {
        ui.icon(Icon::Down, 148., y, 12., if hot { ACCENT } else { DIM });
        super::menu::title(ui, state);
    }
    super::menu::path(ui, state, scene);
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
            ui.label(x + 27., y, 59., Mono, 16., label, WHITE);
            ui.label(x + 85., y, 21., Mono, 13., hint, MUTED);
        }
        if let Some((x, wide)) = super::diagnostics::title_tabs(w, state) {
            super::diagnostics::tabs(ui, x, state, wide);
        }
        return;
    }
    if w >= 530. {
        let x = mid - 60.;
        let hot = ui.target(x, y - 16., 120., 32., Action::Play);
        ui.box_at(x, y - 14., 120., 28., if hot { ACCENT } else { ACTIVE });
        ui.label(
            x + 10.,
            y,
            38.,
            Bold,
            14.,
            "[F5]",
            if hot { BASE } else { ACCENT },
        );
        ui.icon(Icon::Play, x + 58., y, 13., if hot { BASE } else { ACCENT });
        ui.label(
            x + 72.,
            y,
            41.,
            Bold,
            16.,
            "play",
            if hot { BASE } else { ACCENT },
        );
    }
    if let Some((x, wide)) = super::diagnostics::title_tabs(w, state) {
        super::diagnostics::tabs(ui, x, state, wide);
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
        ui.label(w - 184., y, 48., Mono, 16., "save", TEXT);
        ui.label(w - 141., y, 34., Mono, 13., "^S", MUTED);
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
        ui.label(40., 20., 62., Mono, 18., "Game", WHITE);
        ui.label(
            109.,
            20.,
            w - 115.,
            Mono,
            14.,
            if paused { "Paused" } else { "Playing" },
            if paused { GOLD } else { ACCENT },
        );
        if w > 514. {
            let hint = if paused {
                "click entity to inspect"
            } else if state.play_captured {
                "Esc  release game"
            } else {
                "click to capture game"
            };
            ui.label(w - 238., 20., 228., Mono, 14., hint, MUTED);
        }
        ui.box_at(0., ui.h - 2., w, 2., if paused { GOLD } else { ACCENT });
        return;
    }
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Viewport));
    let mut x = 10.;
    if w > 560. {
        if state.preview.is_some() {
            let hot = ui.target(
                2.,
                0.,
                108.,
                ui.h,
                Action::Camera(super::cameras::Command::Pilot),
            );
            ui.box_at(2., 1., 108., ui.h - 2., if hot { HOVER } else { ACTIVE });
            ui.pane(
                true,
                "v",
                Icon::Eye,
                if hot { "exit" } else { "pilot" },
                112.,
            );
        } else {
            ui.pane(focus, "^2", Icon::World, "scene", 112.);
        }
        ui.box_at(111., 10., 1., 20., EDGE);
        x = 122.;
    }
    let words = w >= 962.;
    let labels = w > 468.;
    for (icon, key, letter, word, active) in [
        (
            Icon::Move,
            KeyCode::KeyW,
            "w",
            "move",
            tool == Tool::Move && !brush,
        ),
        (
            Icon::Rotate,
            KeyCode::KeyE,
            "e",
            "rotate",
            tool == Tool::Rotate && !brush,
        ),
        (
            Icon::Scale,
            KeyCode::KeyR,
            "r",
            "scale",
            tool == Tool::Scale && !brush,
        ),
        (Icon::Brush, KeyCode::KeyB, "b", "brush", brush),
        (Icon::Frame, KeyCode::KeyF, "f", "frame", false),
    ] {
        let width = if words {
            64. + 8. * word.len() as f32
        } else if labels {
            47.
        } else {
            30.
        };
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
        if words {
            ui.label(
                x + 29.,
                20.,
                width - 50.,
                Mono,
                15.,
                word,
                if active { ACCENT } else { TEXT },
            );
        }
        if labels {
            ui.center(
                x + width - 24.,
                20.,
                20.,
                Bold,
                14.,
                letter,
                if active { ACCENT } else { DIM },
            );
        }
        x += width + 2.;
    }
    if w > x + 90. {
        let room = if w > x + 236. {
            w - x - 193.
        } else {
            w - x - 50.
        };
        let width = room.min(if state.grid { 122. } else { 83. });
        let hover = ui.target(x, 6., width, 28., Action::Grid);
        if state.grid || hover {
            ui.box_at(x, 6., width, 28., if state.grid { ACTIVE } else { HOVER });
        }
        let ink = if state.grid { ACCENT } else { TEXT };
        let label = if width < 63. {
            "#".into()
        } else if state.grid {
            format!("# {:?} {}", state.plane.axis, state.plane.metres())
        } else {
            "# grid".into()
        };
        ui.label(x + 7., 20., width - 25., Mono, 14., &label, ink);
        ui.center(
            x + width - 22.,
            20.,
            20.,
            Bold,
            14.,
            "\\",
            if state.grid { ACCENT } else { DIM },
        );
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
        ui.label(w - 174., 20., 64., Mono, 16., "trace", MUTED);
        ui.label(w - 108., 20., 36., Mono, 15., mode, TEXT);
        ui.icon(Icon::Down, w - 67., 20., 13., MUTED);
        ui.box_at(w - 48., 10., 1., 20., EDGE);
    }
    ui.small_button(w - 23., 20., Icon::Expand, Action::Solo);
}

pub(super) fn status(
    ui: &mut Ui,
    state: &State,
    scene: &Scene,
    notice: Option<&str>,
    group: &super::super::selection::Group,
    import: Option<&super::super::assets::Import>,
) {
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
        if let Some(panel) = state
            .monitor()
            .filter(|_| !state.play_captured && state.focus == Focus::Assets)
        {
            ui.label(
                99.,
                y,
                w - 112.,
                Mono,
                14.,
                notice.unwrap_or(panel.hint()),
                TEXT,
            );
            return;
        }
        let hint = if state.play_captured {
            "Game input captured    Esc  Release    F6  Pause    F5  Stop and restore scene"
        } else if state.focus == Focus::Tree {
            "/  Find entity    j k  Browse    h l  Fold    Enter  Inspect    F6  Pause / resume    F5  Stop"
        } else if state.focus == Focus::Inspector {
            "/  Filter    j k  Field    y  Copy    ^1  Hierarchy    F6  Pause / resume    F5  Stop"
        } else if paused {
            "Click to inspect    ^1  Hierarchy    ^3  Inspector    F7  Step    F6  Resume    F5  Stop"
        } else {
            "Click game to capture    ^1  Hierarchy    ^3  Inspector    F6  Pause    F5  Stop and restore scene"
        };
        ui.label(99., y, w - 112., Mono, 14., notice.unwrap_or(hint), TEXT);
        return;
    }
    if state.editing(Prompt::Command) {
        ui.label(15., y, 18., Mono, 18., ":", ACCENT);
        ui.editor_text(26., y, w - 44., state, 16.);
        return;
    }
    let browser = import.and_then(|input| input.picker.as_ref());
    let (mode, c) = if browser.is_some_and(|picker| picker.typing) {
        ("FILTER", GOLD)
    } else if browser.is_some() {
        ("SOURCE", ACCENT)
    } else if import.is_some() {
        ("IMPORT", GOLD)
    } else if state.menu.is_some() {
        ("MENU", ACCENT)
    } else if let Some(files) = &state.files {
        if files.confirming() {
            ("CONFIRM", GOLD)
        } else {
            ("FILES", ACCENT)
        }
    } else if state.input.is_some() {
        ("INSERT", GOLD)
    } else if state.asset_drag.as_ref().is_some_and(|d| d.moving) {
        ("DROP", ACCENT)
    } else if state.row_drag.as_ref().is_some_and(|d| d.moving) {
        ("PARENT", GOLD)
    } else if state.route.is_some() {
        ("ROUTE", GOLD)
    } else if state.placing {
        ("PLACE", ACCENT)
    } else if group.visual {
        ("VISUAL", GOLD)
    } else {
        ("NORMAL", ACCENT)
    };
    ui.box_at(0., 0., 192., h, BAR);
    ui.box_at(0., 0., 84., h, c);
    for i in 0..10 {
        let j = i as f32 * h * 0.05;
        ui.box_at(84. + i as f32, j, 1., h - 2. * j, c);
    }
    ui.center(0., y, 84., Bold, 15., mode, BASE);
    let name = match state.focus {
        Focus::Tree => "hierarchy",
        Focus::Assets if state.files.is_some() => "project",
        Focus::Assets if state.monitor().is_some() => {
            if state.monitor().unwrap().mode == super::diagnostics::Mode::Profile {
                "profiler"
            } else {
                "console"
            }
        }
        Focus::Assets if matches!(state.detail, Some(super::Detail::Sources(_))) => "sources",
        Focus::Assets if state.package_open() => "build",
        Focus::Assets if state.library_open() => "project",
        Focus::Assets if state.references().is_some() => "refs",
        Focus::Assets if state.prefab().is_some() => "prefab",
        Focus::Assets if state.timeline.is_some() => "timeline",
        Focus::Assets => "assets",
        Focus::Inspector => "inspector",
        Focus::Viewport => "viewport",
    };
    ui.center(96., y, 94., Mono, 15., name, c);
    ui.target(192., 0., w - 192., h, Action::Prompt(Prompt::Command));
    let precision = if let Some(panel) = &state.control {
        Some(panel.hint().into())
    } else if state.scrub.is_some() {
        Some("Drag horizontally to adjust    Release to apply    Esc  cancel".into())
    } else if state.route.is_some() && state.input.is_none() {
        Some(
            "Click  add    Drag  move    j k  select    i  edit    Enter  apply    Esc  cancel"
                .into(),
        )
    } else if state.material.is_some() && state.input.is_none() {
        Some("j k  move   h l  adjust   i  edit   ^Enter  apply   ^B  paint   Esc  cancel".into())
    } else if state.world.is_some() && state.focus == Focus::Inspector && state.input.is_none() {
        state.world.as_ref().and_then(|p| p.hint())
    } else if state.focus == Focus::Inspector && state.input.is_none() && state.inspector.shared() {
        state.inspector.get(state.inspector.cursor).map(|v| {
            let shown = match v.range() {
                Some([lo, hi]) => format!("{lo}..{hi}"),
                None if v.mixed() => "mixed".to_string(),
                _ => v.text.clone(),
            };
            let adjust = if v.text.parse::<f64>().is_ok() {
                "< >  Offset    "
            } else {
                ""
            };
            format!(
                "{} = {shown}    {adjust}i  Set all {}    A  Active only",
                v.label,
                group.len()
            )
        })
    } else if state.focus == Focus::Inspector && state.input.is_none() {
        state
            .inspector
            .get(state.inspector.cursor)
            .filter(|v| v.text.len() > 5 || v.label.len() > 9)
            .map(|v| {
                format!(
                    "{} = {}    i  Edit    j/k  Move    /  Fields",
                    v.label, v.text
                )
            })
    } else {
        None
    };
    let count = group.len();
    let counted = state.count.map(|n| {
        if state.chord == Some(KeyCode::KeyG) {
            format!("{n}g   g  Jump to item {n}")
        } else {
            format!("{n}   j k  Move   G  Jump to item {n}   Esc  Cancel")
        }
    });
    let preview = match state.mesh {
        super::PreviewStatus::Ready => None,
        super::PreviewStatus::Building => Some("compiling mesh"),
        super::PreviewStatus::Failed => Some("mesh error"),
    }
    .or(match state.formation {
        super::PreviewStatus::Ready => None,
        super::PreviewStatus::Building => Some("planning routes"),
        super::PreviewStatus::Failed => Some("route error"),
    });
    let content = if w <= 1060. && preview.is_some() && notice.is_none() && state.input.is_none() {
        preview.unwrap()
    } else if let Some(picker) = browser {
        if picker.typing {
            "Enter  Open   Tab  List   ^N ^P  Move   Esc  Clear"
        } else if picker.page < 6 {
            "j k  Move   h  Up   l  Open   /  Filter   .  Hidden   Tab  Path"
        } else {
            "Enter  Open or choose   /  Filter    PageUp PageDown  Scroll"
        }
    } else if let Some(input) = import {
        if input.busy() {
            "Reading source   Esc  Cancel"
        } else if input.media().is_none() {
            "Enter  Import   Tab  Browse   < >  Material   Esc  Cancel"
        } else {
            "Enter  Import   Tab  Browse   Esc  Cancel"
        }
    } else if let Some(msg) = counted.as_deref() {
        msg
    } else if state.chord == Some(KeyCode::KeyZ) {
        "z  a  Toggle   o c  Open or close   R M  All   t z b  Top, middle or bottom"
    } else if state.menu.is_some() {
        "h l  Menu    j k  Move    Enter  Run    Esc  Close"
    } else if state.chord == Some(KeyCode::KeyW) {
        "^W  h j k l  Choose panel"
    } else if state.chord == Some(KeyCode::KeyG) {
        "g  Top"
    } else if let Some(d) = state.asset_drag.as_ref().filter(|d| d.moving) {
        if d.paint {
            "Release over the scene to paint   Esc  Cancel"
        } else {
            "Release over a surface or a parent row    Esc  Cancel"
        }
    } else if state.row_drag.as_ref().is_some_and(|d| d.moving) {
        "Drop onto a parent or the scene root    Esc  Cancel"
    } else if state.editing(Prompt::Fields) {
        "Filter by component or field    Enter  Keep results    Esc  Cancel"
    } else if let Some(n) = notice {
        n
    } else if let Some(files) = &state.files {
        files.hints()
    } else if let Some(panel) = state.monitor().filter(|_| state.focus == Focus::Assets) {
        panel.hint()
    } else if matches!(state.detail, Some(super::Detail::Sources(_)))
        && state.focus == Focus::Assets
    {
        "j k  Move   Enter  Reimport   R  Relink   l  Reveal   d  Changes   c  Check   a  Auto   Esc  Assets"
    } else if state.package_open() && state.focus == Focus::Assets {
        if state.editing(Prompt::Output) {
            "Enter  Set output    Esc  Cancel"
        } else if state.package.as_ref().is_some_and(|p| p.busy()) {
            "x  Cancel build    Esc  Hide"
        } else {
            "j k  Scene   Space  Include   Enter  Entry   a  All   o  Output   p  Player   s  Sources   v  Verify   ^Enter  Build"
        }
    } else if state.library_open() && state.focus == Focus::Assets {
        if state.library.sorting() {
            "h l  Choose order   Enter  Apply   Esc  Cancel"
        } else if state.library.choosing() {
            "/  Filter   j k  Move   Enter  Open   n  New set   s  Save search   r  Rename   Esc  Back"
        } else if state.library.reviewing() {
            "j k  File   h l  Fallback   x  Exclude   Enter  Import   Esc  Back / cancel"
        } else if state.editing(Prompt::Project) {
            "Enter  Keep    Esc  Cancel    t:model   path:kits   ext:vox   is:source   -name:old"
        } else if state.library.marked() && state.library.importable_marks() == 0 {
            "v  Mark   V  Range   ^A  All results   b  Collections   Esc  Clear marks"
        } else if state.library.marked() {
            "v  Mark   V  Range   ^A  All results   b  Collections   i  Import new   Esc  Clear marks"
        } else if w > 1390. {
            "h l  Pane   j k  Move   /  Find   Enter  Open   v  Mark   S  Sort   Space  Pin   [ ]  History   U  Uses   P  Assets"
        } else {
            "h l  Pane   j k  Move   /  Find   Enter  Open   v  Mark   S  Sort   P  Assets"
        }
    } else if state.references().is_some() && state.focus == Focus::Assets {
        if state.editing(Prompt::References) {
            "Enter  Filter    Esc  Cancel"
        } else {
            "j k  Move   h l  Back / follow   /  Filter   ^A  Select all   d i p  Defs / Inputs / Problems   R  Refresh"
        }
    } else if state.prefab().is_some() && state.focus == Focus::Assets {
        "j k  Change   Enter  Inspect   Del  Revert   v  Fork   a  Share in scene   Esc  Assets"
    } else if state.timeline.is_some() && state.focus == Focus::Assets {
        if state.input.is_some() {
            "Enter  Apply    Esc  Cancel"
        } else {
            "Space  Play   h l  Step   H L  Key   j k  Track   m  Event   i  Edit   T  Move   F8  Close"
        }
    } else if state.placing {
        "Click  Place    r  Turn   y  Yaw   s  Snap   t  Repeat    Esc  Finish"
    } else if group.visual {
        "j k  Extend    v  Finish    F  Frame    ^D  Duplicate    Del  Delete"
    } else if count > 1
        && state.input.is_none()
        && matches!(state.focus, Focus::Tree | Focus::Viewport)
    {
        "F  Frame group    W E R  Transform    ^D  Duplicate    Del  Delete    Esc  Active only"
    } else if let Some(p) = &precision {
        p.as_str()
    } else if state.input.is_some() {
        "Enter  Apply    Esc  Cancel"
    } else {
        match state.focus {
            Focus::Tree => {
                "j k  Move    h l  Fold    v  Range    o  World    /  Search    :  Command"
            }
            Focus::Inspector => {
                "j k  Field   /  Find   i  Type   Enter  Edit   < >  Adjust   Backspace  Reset"
            }
            Focus::Assets => "h j k l  Browse    Enter  Place    /  Search    L  List/grid    U  Uses    I  Import",
            Focus::Viewport if w > 1370. => {
                "RMB  Fly    MMB  Pan    Shift+MMB  Orbit    F  Frame    ^W  Panels    :  Command"
            }
            Focus::Viewport => "RMB  Fly    F  Frame    ^W  Panels    :  Command",
        }
    };
    ui.label(
        208.,
        y,
        w - 208. - if w > 1060. { 276. } else { 12. },
        Mono,
        14.,
        content,
        if notice.is_some() { GOLD } else { MUTED },
    );
    if w > 1060. {
        if !state.package_open() && state.package.as_ref().is_some_and(|p| p.busy()) {
            ui.label(w - 253., y, 142., Mono, 14., "[building...]", ACCENT);
            ui.target(
                w - 253.,
                0.,
                140.,
                h,
                Action::Package(super::package::Control::Open),
            );
        } else if let Some(text) = preview {
            ui.label(w - 253., y, 142., Mono, 14., text, GOLD);
        } else {
            ui.label(
                w - 253.,
                y,
                142.,
                Mono,
                14.,
                &format!("{:.2} cm voxels", scene.frame().voxel_m * 100.),
                MUTED,
            );
        }
        ui.box_at(w - 112., 6., 1., h - 12., EDGE);
        ui.label(
            w - 96.,
            y,
            89.,
            Mono,
            14.,
            if state.modified {
                "[+] edited"
            } else {
                "written"
            },
            if state.modified { GOLD } else { ACCENT },
        );
    }
}
