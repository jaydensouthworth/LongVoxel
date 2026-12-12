//! A live dependency list below the viewport, with the active revision
//! and differing source (including an indirect MTL) on the same row.
use super::super::{draw::*, icons::Icon};
use super::*;
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, PartialEq, Eq)]
pub(in crate::viewer::editor::studio) enum Control {
    Open,
    Close,
    Auto,
    Filter,
    Scan,
    Refresh,
    Relink,
    Reveal,
    Select(usize),
    Handled,
}

#[derive(Default)]
pub(in crate::viewer::editor::studio) struct Panel {
    changed_only: bool,
    matches: Vec<usize>,
    cursor: usize,
    offset: usize,
    lines: usize,
}

impl Panel {
    pub(super) fn update(&mut self, watch: &Watch) {
        self.matches = watch
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !self.changed_only || r.check.changed())
            .map(|(i, _)| i)
            .collect();
        self.scroll(0);
    }
    pub(in crate::viewer::editor::studio) fn layout(&mut self, h: f32) {
        self.lines = ((h - 77.) / 27.).max(1.) as usize;
        self.scroll(0);
    }
    pub(in crate::viewer::editor::studio) fn scroll(&mut self, by: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(by)
            .min(self.matches.len().saturating_sub(1));
        self.offset = self
            .offset
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.lines.max(1)))
            .min(self.matches.len().saturating_sub(self.lines));
    }
    pub(in crate::viewer::editor::studio) fn draw(&self, ui: &mut Ui, state: &State, _: &Scene) {
        let watch = &state.watch;
        let focus = state.focus == Focus::Assets;
        let w = ui.w;
        let h = ui.h;
        ui.target(0., 0., w, h, Action::Focus(Focus::Assets));
        ui.bar(focus);
        ui.box_at(0., 0., w, 1., EDGE);
        ui.pane(focus, "^4", Icon::Link, "sources", 125.);
        let mut x = 134.;
        let dirty = watch.count();
        let auto = watch.mode == Mode::Auto;
        let filtering = self.changed_only;
        let n = self.matches.len();
        let selected = self
            .matches
            .get(self.cursor)
            .and_then(|i| watch.rows.get(*i));
        for (width, text, op, active, color) in [
            (
                106.,
                format!("changes {dirty}"),
                Control::Filter,
                filtering,
                if dirty > 0 { GOLD } else { TEXT },
            ),
            (
                73.,
                if auto { "auto" } else { "notify" }.into(),
                Control::Auto,
                auto,
                ACCENT,
            ),
            (76., "check".to_string(), Control::Scan, false, BLUE),
            (100., "reimport".to_string(), Control::Refresh, false, TEXT),
            (83., "relink".to_string(), Control::Relink, false, TEXT),
            (83., "reveal".to_string(), Control::Reveal, false, TEXT),
        ] {
            if w - x < width + 44. {
                break;
            }
            let hot = ui.target(x, 5., width, 30., Action::Sources(op));
            if hot || active {
                ui.box_at(x, 7., width, 26., if active { ACTIVE } else { HOVER });
            }
            ui.center(
                x,
                20.,
                width,
                Mono,
                15.,
                &text,
                if hot { WHITE } else { color },
            );
            x += width + 3.;
        }
        if w - x > 146. {
            let status = if let Some(job) = &watch.refresh {
                format!("converting {}", job.check.file.name)
            } else if n == 0 {
                "0 files".into()
            } else {
                format!("{} / {n}", self.cursor + 1)
            };
            ui.label(x + 11., 20., w - x - 59., Mono, 14., &status, MUTED);
        }
        let hot = ui.target(w - 38., 4., 34., 32., Action::Sources(Control::Close));
        ui.icon(
            Icon::Close,
            w - 21.,
            20.,
            14.,
            if hot { WHITE } else { MUTED },
        );
        if n == 0 {
            ui.label(
                16.,
                62.,
                w - 32.,
                Mono,
                16.,
                if !watch.checked {
                    "Checking sources..."
                } else if self.changed_only {
                    "No linked imports have changed."
                } else {
                    "No file assets in this scene."
                },
                MUTED,
            );
        }
        let list = if w >= 930. && selected.is_some_and(|r| r.check.tracked()) && h >= 141. {
            let left = (w * 0.66).max(646.);
            let row = selected.unwrap();
            draw_inputs(ui, &row.check, left, w - left);
            left
        } else {
            w
        };
        let mut y = 46.;
        for (j, index) in self
            .matches
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(self.lines)
        {
            let Some(row) = watch.rows.get(*index) else {
                break;
            };
            let c = &row.check;
            let f = &c.file;
            let here = j == self.cursor;
            let hot = ui.target(0., y, list, 27., Action::Sources(Control::Select(j)));
            if here || hot {
                ui.box_at(0., y, list, 27., if here { ACTIVE } else { HOVER });
            }
            let (tag, color) = if watch
                .refresh
                .as_ref()
                .is_some_and(|job| job.check.file == *f)
            {
                ("building", BLUE)
            } else if c.error.is_some() || row.failure.is_some() {
                ("error", RED)
            } else if c.missing() {
                ("missing", RED)
            } else if row.follow != Follow::Idle {
                ("queued", PURPLE)
            } else if c.changed() {
                ("changed", GOLD)
            } else if c.tracked() {
                ("current", ACCENT)
            } else if c.link.is_some() {
                ("recipe", BLUE)
            } else {
                ("direct", MUTED)
            };
            let mid = y + 13.5;
            if here {
                ui.label(8., mid, 13., Mono, 15., ">", ACCENT);
            }
            ui.label(25., mid, 80., Mono, 15., tag, color);
            ui.label(110., mid, 58., Mono, 14., f.kind(), PURPLE);
            let name_w = (list * 0.24).clamp(110., 300.);
            ui.label(
                174.,
                mid,
                name_w - 10.,
                Mono,
                16.,
                &f.name,
                if here { WHITE } else { TEXT },
            );
            let mut at = 174. + name_w;
            if list > 680. {
                ui.label(
                    at,
                    mid,
                    67.,
                    Mono,
                    13.,
                    if f.authored_here { "here" } else { "layer" },
                    if f.authored_here { DIM } else { GOLD },
                );
                at += 72.;
            }
            let source = c
                .differences()
                .next()
                .map(|(p, _)| p)
                .or_else(|| c.link.as_ref().map(|l| l.source.as_path()))
                .unwrap_or(&f.path);
            let path = source.file_name().unwrap_or_default().to_string_lossy();
            let more = c.differences().count().saturating_sub(1);
            let label = if more > 0 {
                format!("{path}  +{more}")
            } else {
                path.into_owned()
            };
            ui.label(
                at,
                mid,
                list - at - 12.,
                Mono,
                15.,
                &label,
                if c.changed() { color } else { MUTED },
            );
            y += 27.;
        }
        if h >= 103. {
            ui.box_at(0., h - 30., w, 30., BAR);
            let text = if let Some(row) = selected {
                let c = &row.check;
                if let Some(e) = row.failure.as_ref().or(c.error.as_ref()) {
                    format!("! {e}")
                } else if let Some((path, ok)) = c.differences().next() {
                    format!("{}  {}", if ok { "~" } else { "!" }, short_path(path))
                } else if let Some(link) = &c.link {
                    format!(
                        "{}  {}",
                        if c.tracked() { "=" } else { "+" },
                        short_path(&link.source)
                    )
                } else {
                    format!("R to link   {}", short_path(&c.file.path))
                }
            } else {
                String::from("i  Import an asset to track its sources")
            };
            ui.label(
                15.,
                h - 15.,
                w - 30.,
                Mono,
                14.,
                &text,
                if text.starts_with('!') { RED } else { MUTED },
            );
        }
    }
}

impl Editor {
    pub(in crate::viewer::editor::studio) fn watch_command(
        &mut self,
        head: &str,
        arg: &str,
    ) -> Result<Request> {
        ensure!(!self.playing(), "Stop play before checking imports");
        let mode = match arg {
            "off" => Mode::Off,
            "auto" => Mode::Auto,
            "on" | "notify" => Mode::Notify,
            "" | "check" => match self.studio.state.watch.mode {
                Mode::Off => Mode::Notify,
                m => m,
            },
            _ => anyhow::bail!("Use :watch auto, :watch notify, :watch off or :changes"),
        };
        self.guard_material()?;
        self.check_routes("Check sources")?;
        if mode == Mode::Off {
            let state = &mut self.studio.state;
            state.watch.set_mode(mode);
            if matches!(state.detail, Some(Detail::Sources(_))) {
                state.detail = None;
            }
            state.dirty = true;
            self.status(Some("Source checks off".into()));
            return Ok(Request::Handled);
        }
        self.close_brush();
        self.cancel_assets();
        self.close_browser();
        let state = &mut self.studio.state;
        state.watch.set_mode(mode);
        state.timeline = None;
        let mut panel = Panel {
            changed_only: head == "changes",
            ..Panel::default()
        };
        panel.update(&state.watch);
        state.detail = Some(Detail::Sources(panel));
        state.dirty = true;
        self.focus_dock(Focus::Assets);
        self.status(
            (mode == Mode::Auto && arg == "auto")
                .then(|| "Auto on   future saves in the active layer   ^Z to undo".into()),
        );
        Ok(Request::Handled)
    }

    pub(in crate::viewer::editor::studio) fn sources_control(
        &mut self,
        scene: &mut Scene,
        op: Control,
    ) -> Result<Request> {
        use Control::*;
        if matches!(op, Open) {
            return self.watch_command("changes", "");
        }
        if matches!(op, Handled) {
            return Ok(Request::Handled);
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        let s = &mut self.studio.state;
        let Some(Detail::Sources(p)) = &mut s.detail else {
            return Ok(Request::Handled);
        };
        let watch = &mut s.watch;
        s.dirty = true;
        match op {
            Open | Handled => {}
            Close => {
                s.detail = None;
            }
            Select(i) => {
                p.cursor = i;
                p.scroll(0);
            }
            Filter => {
                p.changed_only = !p.changed_only;
                p.cursor = 0;
                p.update(watch);
            }
            Scan => watch.check_now(),
            Auto => {
                let enable = watch.mode != Mode::Auto;
                watch.set_mode(if enable { Mode::Auto } else { Mode::Notify });
                p.update(watch);
                self.status(Some(
                    if enable {
                        "Auto on   future saves in the active layer   ^Z to undo"
                    } else {
                        "Notify only"
                    }
                    .into(),
                ));
            }
            Refresh | Relink | Reveal => {
                let i = *p.matches.get(p.cursor).context("Choose an import")?;
                if matches!(op, Refresh) {
                    watch.start(scene, i, false)?;
                } else {
                    let f = watch
                        .rows
                        .get(i)
                        .context("Choose a file")?
                        .check
                        .file
                        .clone();
                    s.detail = None;
                    if matches!(op, Reveal) {
                        if let Some(kind) = f.media {
                            self.reveal_dock_media(kind, &f.name)
                        } else {
                            self.reveal_dock_model(&f.name)
                        }
                    } else if let Some(kind) = f.media {
                        self.reimport_media(scene, kind, &f.name)?;
                    } else {
                        self.dock_asset(scene, &f.name)?;
                        if let Err(e) = self.asset_key(scene, KeyCode::KeyR, Mods::empty()) {
                            self.cancel_assets();
                            return Err(e);
                        }
                    }
                }
            }
        }
        Ok(Request::Handled)
    }

    pub(in crate::viewer::editor::studio) fn sources_key(
        &mut self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        let s = &mut self.studio.state;
        if s.focus != Focus::Assets {
            return None;
        }
        let Some(Detail::Sources(p)) = &mut s.detail else {
            return None;
        };
        let n = count.unwrap_or(1) as isize;
        let movement = match key {
            KeyJ | ArrowDown if mods.is_empty() => Some(n),
            KeyK | ArrowUp if mods.is_empty() => Some(-n),
            PageUp => Some(-(p.lines as isize)),
            PageDown => Some(p.lines as isize),
            Home => Some(-(p.cursor as isize)),
            End => Some(isize::MAX),
            KeyG if first || mods.shift_key() => Some(if first || count.is_some() {
                n - 1 - p.cursor as isize
            } else {
                isize::MAX
            }),
            _ => None,
        };
        if let Some(by) = movement {
            p.scroll(by);
            s.repaint |= (1 << 4) | STATUS;
            self.status(None);
            return Some(Action::Sources(Control::Handled));
        }
        let op = match key {
            KeyR if mods == Mods::SHIFT => Control::Relink,
            _ if !mods.is_empty() => return None,
            Escape => Control::Close,
            Enter | NumpadEnter => Control::Refresh,
            KeyA => Control::Auto,
            KeyC => Control::Scan,
            KeyD => Control::Filter,
            KeyR => Control::Relink,
            KeyL | ArrowRight => Control::Reveal,
            Delete | Space => Control::Handled,
            _ => return None,
        };
        Some(Action::Sources(if repeat { Control::Handled } else { op }))
    }
}

fn short_path(path: &std::path::Path) -> String {
    let p = path.to_string_lossy();
    let assets = format!("{0}assets{0}", std::path::MAIN_SEPARATOR);
    match p.rfind(&assets) {
        Some(at) => format!("...{}", &p[at..]),
        None => p.into_owned(),
    }
}

fn draw_inputs(ui: &mut Ui, check: &ImportCheck, left: f32, w: f32) {
    let Some(link) = check.link.as_ref() else {
        return;
    };
    let n = link.inputs.len();
    let file = &check.file.path;
    let revision = file
        .parent()
        .and_then(|p| p.file_name())
        .unwrap_or_default()
        .to_string_lossy();
    ui.box_at(left, 44., 1., ui.h - 74., EDGE);
    ui.label(
        left + 14.,
        60.,
        92.,
        Mono,
        14.,
        &format!("inputs {n}"),
        BLUE,
    );
    ui.label(left + 110., 60., w - 124., Mono, 14., &revision, MUTED);
    let lines = ((ui.h - 105.) / 24.).max(1.) as usize;
    // Put changed paths first so the actionable entries remain visible
    // on a small screen, even for models with many material libraries.
    let mut paths = link.inputs.iter().zip(&check.observed).collect::<Vec<_>>();
    paths.sort_by_key(|(file, hash)| Some(file.hash) == **hash);
    for (i, (file, hash)) in paths.into_iter().take(lines).enumerate() {
        let (mark, color) = match hash {
            Some(v) if *v == file.hash => ("=", DIM),
            Some(_) => ("~", GOLD),
            None => ("!", RED),
        };
        let y = 86. + i as f32 * 24.;
        let label = file.path.file_name().unwrap_or_default().to_string_lossy();
        ui.label(left + 15., y, 19., Mono, 16., mark, color);
        ui.label(
            left + 37.,
            y,
            w - 145.,
            Mono,
            15.,
            &label,
            if mark == "=" { TEXT } else { color },
        );
        let signature = hash.map_or_else(|| "missing".into(), |v| format!("{:08x}", v as u32));
        ui.label(left + w - 92., y, 79., Mono, 14., &signature, color);
    }
}
