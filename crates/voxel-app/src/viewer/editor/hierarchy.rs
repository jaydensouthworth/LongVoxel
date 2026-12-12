//! Paged access to the composed stage. Only the visible rows are copied into the panel.
mod field;
pub(super) use field::field_change;
mod create;
use super::*;
use voxel_scene::{Stage, Target};
use winit::keyboard::{KeyCode, ModifiersState};

const ROWS: usize = 6;
const FIELDS: usize = 4;
const ROW_Y: f64 = 56.;
const ROW_H: f64 = 25.;
const FIELD_Y: f64 = 118.;
const FIELD_H: f64 = 22.;
const LIGHT: [u8; 3] = [237, 242, 241];
const MUTED: [u8; 3] = [170, 187, 195];
const LINK: [u8; 3] = assets::PREVIEW_COLOR;

enum Page {
    Children { parent: Option<Id> },
    Parts { owner: Id, kind: String },
}

struct Line {
    label: String,
    value: String,
    child: bool,
    active: bool,
}

pub(super) struct Browser {
    page: Page,
    offset: usize,
    total: usize,
    revision: Option<u64>,
    heading: String,
    source: String,
    lines: Vec<Line>,
    query: Option<String>,
    missing_id: bool,
    draft: Option<field::Draft>,
    preview: Option<bool>,
    creation: Option<create::CreateMenu>,
}

fn row_of(scene: &Scene, id: Id) -> Option<usize> {
    scene.stage().row(&scene.id_text(id)?.0)
}

fn name(stage: &Stage, row: usize) -> &str {
    let entity = &stage.entities()[row];
    if entity.name.is_empty() {
        &entity.id.0
    } else {
        &entity.name
    }
}

// Avoid copying unbounded authored strings into the text cache. Panel::column
// also clips these strings to their actual width at the current DPI.
fn label(value: &str) -> String {
    value.chars().take(90).collect()
}

impl Browser {
    fn new(page: Page) -> Self {
        Self {
            page,
            offset: 0,
            total: 0,
            revision: None,
            heading: String::new(),
            source: String::new(),
            lines: Vec::with_capacity(ROWS),
            query: None,
            missing_id: false,
            draft: None,
            preview: None,
            creation: None,
        }
    }

    fn list(scene: &Scene, focus: Option<Id>) -> Self {
        let stage = scene.stage();
        let row = focus.and_then(|id| row_of(scene, id));
        let parent = row
            .and_then(|r| stage.entities()[r].parent.as_ref())
            .and_then(|id| stage.row(&id.0));
        let mut browser = Self::new(Page::Children {
            parent: parent.map(|r| stage.id(r)),
        });
        if let Some(index) = row.and_then(|r| stage.child_rows(parent).binary_search(&r).ok()) {
            browser.offset = index / ROWS * ROWS;
        }
        browser
    }

    fn parts(scene: &Scene, row: usize) -> Self {
        let parts = &scene.stage().entities()[row].parts.0;
        let kind = parts
            .iter()
            .find(|(kind, _)| kind != "Transform")
            .or(parts.first());
        Self::new(Page::Parts {
            owner: scene.stage().id(row),
            kind: kind.map_or_else(String::new, |(k, _)| k.clone()),
        })
    }

    fn page_size(&self) -> usize {
        match self.page {
            Page::Children { .. } => ROWS,
            Page::Parts { .. } => FIELDS,
        }
    }

    fn scroll(&mut self, delta: isize) {
        let offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.total.saturating_sub(self.page_size()));
        if offset != self.offset {
            self.offset = offset;
            self.revision = None;
        }
    }

    fn child(&self, scene: &Scene, index: usize) -> Option<usize> {
        let Page::Children { parent } = self.page else {
            return None;
        };
        let row = parent.and_then(|id| row_of(scene, id));
        scene
            .stage()
            .child_rows(row)
            .get(self.offset + index)
            .copied()
    }

    fn turn_part(&mut self, scene: &Scene, direction: isize) {
        let Page::Parts { owner, kind } = &mut self.page else {
            return;
        };
        let Some(row) = row_of(scene, *owner) else {
            return;
        };
        let parts = &scene.stage().entities()[row].parts.0;
        if parts.is_empty() {
            return;
        }
        let i = parts.iter().position(|(k, _)| k == kind).unwrap_or(0);
        let next = (i as isize + direction).rem_euclid(parts.len() as isize) as usize;
        self.preview = None;
        kind.clone_from(&parts[next].0);
        self.offset = 0;
        self.revision = None;
    }

    // False means the entity whose parts were open has been removed.
    fn refresh(&mut self, scene: &Scene) -> bool {
        let stage = scene.stage();
        self.lines.clear();
        match &mut self.page {
            Page::Children { parent } => {
                let row = parent.and_then(|id| row_of(scene, id));
                if parent.is_some() && row.is_none() {
                    *parent = None;
                    self.offset = 0;
                }
                self.heading = row.map_or_else(
                    || "Scene root".to_owned(),
                    |r| format!("Up   /   {}", label(name(stage, r))),
                );
                let rows = stage.child_rows(row);
                self.total = rows.len();
                self.offset = self.offset.min(self.total.saturating_sub(ROWS));
                for &r in rows.iter().skip(self.offset).take(ROWS) {
                    let rec = &stage.entities()[r];
                    self.lines.push(Line {
                        label: label(name(stage, r)),
                        value: label(&rec.id.0),
                        child: !stage.child_rows(Some(r)).is_empty(),
                        active: stage.in_use(r),
                    });
                }
            }
            Page::Parts { owner, kind } => {
                let Some(row) = row_of(scene, *owner) else {
                    return false;
                };
                let rec = &stage.entities()[row];
                self.heading = format!("{}   ·   {}", label(name(stage, row)), label(&rec.id.0));
                self.source = format!(
                    "Parent   {}     ·     Defined in   {}",
                    rec.parent.as_ref().map_or("root", |id| &id.0),
                    stage
                        .defined_in(row)
                        .0
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                );
                if rec.parts.get(kind).is_none() {
                    *kind = rec
                        .parts
                        .0
                        .first()
                        .map_or_else(String::new, |p| p.0.clone());
                    self.offset = 0;
                }
                self.preview = (kind == "View" && stage.in_use(row)).then(|| self.preview.unwrap_or(false));
                let fields = scene
                    .get(&Target::Entity(rec.id.clone()), kind)
                    .unwrap_or_default();
                self.total = fields.0.len();
                self.offset = self.offset.min(self.total.saturating_sub(FIELDS));
                for (field, value) in fields.0.iter().skip(self.offset).take(FIELDS) {
                    self.lines.push(Line {
                        label: label(field),
                        value: label(value.get_ron()),
                        child: false,
                        active: true,
                    });
                }
            }
        }
        self.revision = Some(scene.inspection_revision());
        true
    }

    pub(super) fn editing_text(&self) -> bool {
        self.query.is_some() || self.draft.is_some() || self.creation.is_some()
    }

    pub(super) fn shows_entity_actions(&self) -> bool {
        matches!(self.page, Page::Parts { .. }) && self.draft.is_none() && self.creation.is_none()
    }

    pub(super) fn panel(&self, scale: f64, notice: Option<&str>) -> Panel {
        let height = if self.shows_entity_actions() { 268 } else { 242 };
        let size = [WIDTH, height].map(|n| (f64::from(n) * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255u8].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        if let Some(menu) = &self.creation {
            menu.draw(&mut p, notice);
            return p;
        }
        if let Some(draft) = &self.draft {
            draft.draw(&mut p, &self.heading);
            return p;
        }
        if self.shows_entity_actions() { p.entity_actions(243.); }
        match &self.page {
            Page::Children { .. } => {
                p.text(15., 8., 18., "Scene entities", ACCENT);
                p.text(169., 10., 14., "Find ID  Ctrl+F", LINK);
                p.text(288., 10., 14., "H  Close", LINK);
                if let Some(query) = &self.query {
                    let prefix = if self.missing_id {
                        "ID not found"
                    } else {
                        "Enter ID"
                    };
                    p.text(15., 33., 14., &format!("{prefix}    {query}▏"), ACCENT);
                } else {
                    p.column(15., 248., 33., 14., &self.heading, LINK);
                    p.text(258., 33., 14., "New entity  N", LINK);
                }
                for (i, line) in self.lines.iter().enumerate() {
                    let y = (ROW_Y + i as f64 * ROW_H) as f32;
                    p.column(
                        15.,
                        177.,
                        y,
                        16.,
                        &line.label,
                        if line.active { LIGHT } else { MUTED },
                    );
                    p.column(185., 316., y + 1., 14., &line.value, MUTED);
                    if !line.active {
                        p.text(318., y + 2., 12., "off", MUTED);
                    }
                    if line.child {
                        p.text(348., y - 1., 18., "›", LINK);
                    }
                }
                if self.total == 0 {
                    p.text(15., 65., 15., "No entities here", MUTED);
                }
            }
            Page::Parts { kind, .. } => {
                p.text(15., 8., 17., "Components", ACCENT);
                p.text(146., 10., 14., "H  Entities", LINK);
                p.text(261., 10., 14., "C  Transform", LINK);
                p.text(15., 32., 17., &self.heading, LIGHT);
                p.column(15., 359., 57., 13., notice.unwrap_or(&self.source), if notice.is_some() { LINK } else { MUTED });
                p.text(15., 87., 19., "‹", LINK);
                p.column(
                    43.,
                    320.,
                    87.,
                    16.,
                    if kind.is_empty() {
                        "No components"
                    } else {
                        kind
                    },
                    LIGHT,
                );
                p.text(347., 87., 19., "›", LINK);
                for (i, line) in self.lines.iter().enumerate() {
                    let y = (FIELD_Y + i as f64 * FIELD_H) as f32;
                    p.column(15., 144., y, 14., &line.label, MUTED);
                    p.column(
                        151.,
                        362.,
                        y,
                        15.,
                        &line.value,
                        if matches!(kind.as_str(), "Light" | "View") { LINK } else { LIGHT },
                    );
                }
            }
        }
        if matches!(&self.page, Page::Parts {kind,..} if matches!(kind.as_str(), "Light" | "View")) {
            if matches!(&self.page, Page::Parts {kind,..} if kind == "View") {
                if let Some(note) = notice { p.column(15., 359., 181., 14., note, LINK); }
                p.text(15., 215., 14., "Click a value to edit", LINK);
                let (text, colour) = match self.preview {
                    Some(true) => ("V  Return to editor", LINK),
                    Some(false) => ("V  Preview camera", LINK),
                    None => ("Inactive camera", MUTED),
                };
                p.text(227., 215., 14., text, colour);
            } else {
                p.text(15., 215., 14., notice.unwrap_or("Click a value to edit"), LINK);
            }
        } else if self.total > 0 {
            let end = (self.offset + self.page_size()).min(self.total);
            p.text(
                15.,
                215.,
                14.,
                &format!("{}–{} of {}", self.offset + 1, end, self.total),
                MUTED,
            );
            if self.offset > 0 {
                p.text(217., 215., 14., "‹  Previous", LINK);
            }
            if end < self.total {
                p.text(312., 215., 14., "Next  ›", LINK);
            }
        }
        p
    }
}

impl Editor {
    pub fn end_camera_preview(&mut self) {
        self.stop_piloting();
        if let Some(preview) = self.browser.as_mut().and_then(|b| b.preview.as_mut()) {
            *preview = false;
            self.picture = None;
        }
    }

    pub fn preview_view(&self) -> Option<Id> {
        if let Some(id) = self.studio_preview() { return Some(id); }
        let b = self.browser.as_ref()?;
        match &b.page {
            Page::Parts { owner, kind } if b.preview == Some(true) && kind == "View" => Some(*owner),
            _ => None,
        }
    }

    pub(super) fn refresh_browser(&mut self, scene: &Scene) {
        let Some(b) = &mut self.browser else { return };
        if b.revision == Some(scene.inspection_revision()) {
            return;
        }
        if !b.refresh(scene) {
            self.browser = None;
        }
        self.picture = None;
    }

    fn show_browser(&mut self, scene: &Scene, browser: Browser) {
        self.cancel_drag();
        self.palette = None;
        self.handles = handles::Handles::default();
        self.notice = None;
        self.browser = Some(browser);
        self.refresh_browser(scene);
    }

    pub fn close_browser(&mut self) -> bool {
        if self.browser.take().is_none() {
            return false;
        }
        self.picture = None;
        true
    }

    pub fn id_input(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
    ) -> Result<bool> {
        let Some(b) = &mut self.browser else {
            return Ok(false);
        };
        if code == KeyCode::F11 || b.creation.is_some() || !matches!(b.page, Page::Children { .. }) {
            return Ok(false);
        }
        if code == KeyCode::KeyF && mods.control_key() {
            b.query = Some(String::new());
            b.missing_id = false;
        } else if let Some(query) = &mut b.query {
            match code {
                KeyCode::Escape => {
                    b.query = None;
                }
                KeyCode::Backspace => {
                    query.pop();
                    b.missing_id = false;
                }
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    if let Some(row) = scene.stage().row(query) {
                        self.select_row(scene, live, row)?;
                    } else {
                        b.missing_id = true;
                    }
                }
                _ if mods.control_key() || mods.super_key() || mods.alt_key() => return Ok(true),
                _ => {
                    if let Some(text) = text {
                        query.extend(text.chars().filter(|c| !c.is_control()));
                        b.missing_id = false;
                    }
                }
            }
        } else {
            return Ok(false);
        }
        self.picture = None;
        Ok(true)
    }

    pub fn scroll_browser(&mut self, scene: &Scene, delta: isize) -> bool {
        let Some(b) = &mut self.browser else {
            return false;
        };
        if b.draft.is_some() || b.creation.is_some() {
            return true;
        }
        b.scroll(delta);
        self.refresh_browser(scene);
        true
    }

    fn toggle_list(&mut self, scene: &Scene) {
        if self
            .browser
            .as_ref()
            .is_some_and(|b| matches!(b.page, Page::Children { .. }))
        {
            self.close_browser();
        } else {
            self.show_browser(scene, Browser::list(scene, self.selected_id()));
        }
    }

    fn toggle_parts(&mut self, scene: &Scene) {
        if self
            .browser
            .as_ref()
            .is_some_and(|b| matches!(b.page, Page::Parts { .. }))
        {
            self.close_browser();
        } else if let Some(r) = self.selected_id().and_then(|id| row_of(scene, id)) {
            self.show_browser(scene, Browser::parts(scene, r));
        }
    }

    pub(super) fn browse_key(
        &mut self,
        scene: &Scene,
        code: KeyCode,
        mods: ModifiersState,
    ) -> bool {
        if !self.active {
            return false;
        }
        if !mods.is_empty() {
            return self.browser.is_some() && !mods.control_key();
        }
        match code {
            KeyCode::KeyH => {
                self.toggle_list(scene);
                return true;
            }
            KeyCode::KeyC if self.palette.is_none() => {
                self.toggle_parts(scene);
                return true;
            }
            KeyCode::KeyA => return false,
            _ => {}
        }
        let Some(b) = &mut self.browser else {
            return false;
        };
        let page = b.page_size() as isize;
        match code {
            KeyCode::KeyV if matches!(&b.page, Page::Parts {kind,..} if kind == "View") => {
                b.preview = b.preview.map(|on| !on);
                self.picture = None;
            }
            KeyCode::Home => b.scroll(isize::MIN),
            KeyCode::End => b.scroll(isize::MAX),
            KeyCode::PageDown => b.scroll(page),
            KeyCode::PageUp => b.scroll(-page),
            KeyCode::ArrowDown => b.scroll(1),
            KeyCode::ArrowUp => b.scroll(-1),
            KeyCode::ArrowLeft => b.turn_part(scene, -1),
            KeyCode::ArrowRight => b.turn_part(scene, 1),
            _ => {}
        }
        self.refresh_browser(scene);
        true
    }

    pub(super) fn select_row(&mut self, scene: &Scene, live: Option<&Live>, row: usize) -> Result<()> {
        let stage = scene.stage();
        let rec = &stage.entities()[row];
        let id = stage.id(row);
        let body = if stage.in_use(row) && rec.parts.get("Body").is_some() {
            live.and_then(|l| l.editor_authored_body(id))
        } else {
            None
        };
        let bounds = if stage.in_use(row) && rec.parts.get("Placed").is_some() {
            scene.placed_bounds(id)?
        } else {
            None
        };
        let geometry = if let Some((body, _, _)) = body {
            Some(super::Geometry::Body(body))
        } else if bounds.is_some() {
            Some(super::Geometry::Placed)
        } else if stage.in_use(row) && rec.parts.get("Animated").is_some() {
            Some(super::Geometry::Animated)
        } else if stage.in_use(row) && rec.parts.get("Formation").is_some() {
            Some(super::Geometry::Formation)
        } else {
            (stage.in_use(row) && rec.parts.get("MeshActor").is_some()).then_some(super::Geometry::Mesh)
        };
        let selected = Selected {
            id,
            name: name(stage, row).to_owned(),
            text: rec.id.0.clone(),
            bounds: match geometry {
                Some(super::Geometry::Animated | super::Geometry::Mesh) => live.and_then(|l| l.animation.bounds(id)),
                Some(super::Geometry::Formation) => live.and_then(|l| l.animation.formations.bounds(id)),
                _ => body.map(|(_, b, _)| b).or(bounds),
            },
            geometry,
            transform: body.map_or_else(|| stage.placed(row), |(_, _, t)| t),
        };
        // Undo and duplication restore selection before the next pose is
        // published. An animated selection still belongs to the viewport
        // during that gap. Opening the inspector would eat movement keys.
        let awaiting_pose = live.is_none() && matches!(
            selected.geometry, Some(super::Geometry::Animated | super::Geometry::Mesh | super::Geometry::Formation));
        let component_view = selected.bounds.is_none() && !awaiting_pose;
        self.close_world();
        self.selected = Some(selected);
        self.group = Default::default();
        self.close_browser();
        if component_view && !self.docked() {
            self.show_browser(scene, Browser::parts(scene, row));
        }
        Ok(())
    }

    pub fn browse_click(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        shown: vk::Rect2D,
    ) -> Result<bool> {
        let (Some(cursor), Some(picture)) = (self.cursor, &self.picture) else {
            return Ok(false);
        };
        if !self.active || self.palette.is_some() {
            return Ok(false);
        }
        let rect = picture.rect(area(shown));
        if !rect.holds(cursor) {
            // Browser is a panel; clicking the viewport returns to ordinary picking.
            self.close_browser();
            return Ok(false);
        }
        let x = (cursor[0] - f64::from(rect.x)) / picture.scale;
        let y = (cursor[1] - f64::from(rect.y)) / picture.scale;
        let Some(b) = &mut self.browser else {
            if (10.0..364.).contains(&x) && (84.0..150.).contains(&y) && self.drag.is_none() {
                if let Some(selected) = &self.selected {
                    let tool = [handles::Tool::Move, handles::Tool::Rotate, handles::Tool::Scale]
                        [((y - 84.) / 22.) as usize];
                    if tool == handles::Tool::Move || selected.placed() {
                        if let Some(row) = row_of(scene, selected.id) {
                            let mut browser = Browser::parts(scene, row);
                            browser.draft = field::Draft::pose(scene, selected.id, tool);
                            self.show_browser(scene, browser);
                            return Ok(true);
                        }
                    }
                }
            }
            if (167.0..268.).contains(&x) && y < 29. {
                self.toggle_list(scene);
                return Ok(true);
            }
            if x >= 257. && (56.0..82.).contains(&y) && self.selected.is_some() {
                self.toggle_parts(scene);
                return Ok(true);
            }
            return Ok(false);
        };
        if y >= 206. && x >= 211. && matches!(&b.page, Page::Parts {kind,..} if kind == "View") {
            b.preview = b.preview.map(|on| !on);
            self.picture = None;
            return Ok(true);
        }
        if y >= 206. && x >= 205. {
            let step = b.page_size() as isize;
            b.scroll(if x < 300. { -step } else { step });
        } else {
            match b.page {
                Page::Children { parent } => {
                    if x > 274. && y < 30. {
                        self.close_browser();
                    } else if x >= 156. && y < 30. {
                        b.query = Some(String::new());
                        b.missing_id = false;
                        self.picture = None;
                    } else if (29.0..ROW_Y).contains(&y) {
                        if let Some(r) = parent.and_then(|id| row_of(scene, id)) {
                            self.show_browser(
                                scene,
                                Browser::list(scene, Some(scene.stage().id(r))),
                            );
                        }
                    } else if (ROW_Y..ROW_Y + ROW_H * ROWS as f64).contains(&y) {
                        if let Some(row) = b.child(scene, ((y - ROW_Y) / ROW_H) as usize) {
                            if x >= 331. && !scene.stage().child_rows(Some(row)).is_empty() {
                                self.show_browser(
                                    scene,
                                    Browser::new(Page::Children {
                                        parent: Some(scene.stage().id(row)),
                                    }),
                                );
                            } else {
                                self.select_row(scene, live, row)?;
                            }
                        }
                    }
                }
                Page::Parts { owner, ref kind } => {
                    if matches!(kind.as_str(), "Light" | "View")
                        && (FIELD_Y..FIELD_Y + FIELD_H * b.lines.len() as f64).contains(&y)
                    {
                        let field = &b.lines[((y - FIELD_Y) / FIELD_H) as usize];
                        b.draft = field::Draft::open(scene, owner, kind, &field.label);
                        self.picture = None;
                    } else if y < 29. && x >= 252. {
                        self.close_browser();
                    } else if y < 29. && x >= 133. {
                        self.toggle_list(scene);
                    } else if (80.0..113.).contains(&y) {
                        b.turn_part(scene, if x < 43. { -1 } else { 1 });
                    }
                }
            }
        }
        self.refresh_browser(scene);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fmt::Write, fs, path::Path};
    use voxel_scene::{file::raw, Change, IdText, Overrides, Project, Registry};

    const SHOWN: vk::Rect2D = vk::Rect2D {
        offset: vk::Offset2D { x: 23, y: 150 },
        extent: vk::Extent2D {
            width: 1600,
            height: 900,
        },
    };

    fn click(editor: &mut Editor, scene: &Scene, x: f64, y: f64) -> Result<()> {
        editor.update_scale(1.75);
        let panel = editor.picture.as_ref().unwrap();
        let rect = panel.rect(area(SHOWN));
        editor.cursor = Some([
            rect.x as f64 + x * panel.scale,
            rect.y as f64 + y * panel.scale,
        ]);
        assert!(editor.browse_click(scene, None, SHOWN)?);
        Ok(())
    }

    fn field<'a>(editor: &'a Editor, key: &str) -> &'a str {
        &editor
            .browser
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .find(|l| l.label == key)
            .unwrap()
            .value
    }

    #[test]
    fn hierarchy_selects_composed_non_geometry_and_geometry_and_tracks_removal() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let dir = std::env::temp_dir().join(format!("lv-browse-stage-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let path = dir.join("overlay.scene.ron");
        let base = project.scene("yard").canonicalize()?;
        fs::write(
            &path,
            format!(
                r#"(format:1, name:"overlay",role:Scene,layers:[File({base:?})],
            entities:[(id:"stand",name:"Upper room"),(id:"lamp",name:"North light",parent:Some("stand"),parts:{{"Light":(intensity:10.0)}})],
            over:(entities:{{"lantern":(name:Some("Gate light"),parts:{{"Light":(intensity:21.0)}})}}))"#
            ),
        )?;
        let mut scene = Scene::read(&path, &Registry::core(), &Overrides::default())?;
        let mut editor = Editor::default();
        editor.toggle(true);
        click(&mut editor, &scene, 197., 12.)?;
        let roots = &editor.browser.as_ref().unwrap().lines;
        let post = roots.iter().position(|l| l.value == "post").unwrap();
        assert!(roots[post].child);
        click(&mut editor, &scene, 350., ROW_Y + ROW_H * post as f64 + 6.)?;
        assert_eq!(
            editor.browser.as_ref().unwrap().lines[0].label,
            "Gate light"
        );
        click(&mut editor, &scene, 32., ROW_Y + 4.)?;
        assert_eq!(editor.selected_id(), scene.id("lantern"));
        assert!(editor.selected.as_ref().unwrap().bounds.is_none());
        assert!(editor.browser.as_ref().unwrap().source.contains("post"));
        assert!(editor
            .browser
            .as_ref()
            .unwrap()
            .source
            .contains("yard.scene.ron"));
        assert_eq!(field(&editor, "intensity"), "21.0");
        assert!(editor.browse_key(&scene, KeyCode::ArrowDown, ModifiersState::SHIFT));
        assert!(!editor.browse_key(&scene, KeyCode::KeyS, ModifiersState::CONTROL));
        let lamp = Target::Entity(IdText("lantern".into()));
        let undo = scene.apply(Change::Set {
            target: lamp,
            kind: "Light".into(),
            field: "intensity".into(),
            value: Some(raw("39.0")?),
        })?;
        editor.refresh(&scene, None)?;
        assert_eq!(field(&editor, "intensity"), "39.0");
        scene.apply(undo)?;
        editor.refresh(&scene, None)?;
        assert_eq!(field(&editor, "intensity"), "21.0");
        click(&mut editor, &scene, 350., 94.)?;
        assert_eq!(field(&editor, "effect"), "\"embers\"");
        click(&mut editor, &scene, 290., 14.)?;
        assert!(editor.browser.is_none());
        assert_eq!(
            editor.selected.as_ref().unwrap().transform.at,
            scene
                .stage()
                .placed(scene.stage().row("lantern").unwrap())
                .at
        );
        editor.toggle_list(&scene);
        assert_eq!(editor.browser.as_ref().unwrap().lines[0].value, "lantern");
        click(&mut editor, &scene, 35., 40.)?;
        click(&mut editor, &scene, 35., ROW_Y + ROW_H * post as f64 + 5.)?;
        assert!(editor.selected.as_ref().unwrap().placed());
        assert!(editor.browser.is_none());

        editor.toggle_list(&scene);
        let keyboard = ModifiersState::empty();
        assert!(editor.id_input(&scene, None, KeyCode::KeyF, None, ModifiersState::CONTROL)?);
        editor.id_input(&scene, None, KeyCode::KeyA, Some("not-found"), keyboard)?;
        editor.id_input(&scene, None, KeyCode::Enter, None, keyboard)?;
        assert!(editor.browser.as_ref().unwrap().missing_id);
        editor.id_input(&scene, None, KeyCode::KeyF, None, ModifiersState::CONTROL)?;
        editor.id_input(&scene, None, KeyCode::KeyA, Some("start"), keyboard)?;
        editor.id_input(&scene, None, KeyCode::Enter, None, keyboard)?;
        assert_eq!(editor.selected_id(), scene.id("start"));
        assert_eq!(field(&editor, "fov_deg"), "60.0");
        editor.select_row(&scene, None, scene.stage().row("lamp").unwrap())?;
        let stable_lamp = editor.selected_id();
        let undo_parent = scene.apply(Change::Reparent {
            id: IdText("lamp".into()),
            parent: Some(IdText("post".into())),
        })?;
        scene.apply(Change::Rename {
            id: IdText("lamp".into()),
            name: "Moved lamp".into(),
        })?;
        editor.refresh(&scene, None)?;
        assert_eq!(editor.selected_id(), stable_lamp);
        assert_eq!(editor.selected.as_ref().unwrap().name, "Moved lamp");
        assert!(editor.browser.as_ref().unwrap().source.contains("post"));
        editor.toggle_list(&scene);
        assert_eq!(
            editor.browser.as_ref().unwrap().heading,
            "Up   /   lantern post"
        );
        scene.apply(undo_parent)?;
        editor.refresh(&scene, None)?;
        assert!(editor
            .browser
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .all(|r| r.value != "lamp"));
        editor.select_row(&scene, None, scene.stage().row("lamp").unwrap())?;
        scene.apply(Change::Remove(IdText("lamp".into())))?;
        editor.refresh(&scene, None)?;
        assert!(editor.selected_id().is_none() && editor.browser.is_none());

        editor.show_browser(
            &scene,
            Browser::new(Page::Children {
                parent: scene.id("stand"),
            }),
        );
        scene.apply(Change::Remove(IdText("stand".into())))?;
        editor.refresh(&scene, None)?;
        assert_eq!(editor.browser.as_ref().unwrap().heading, "Scene root");
        // An inactive parent disables its children without removing them from the authored tree.
        scene.apply(Change::SetOff {
            target: Target::Entity(IdText("post".into())),
            off: true,
        })?;
        editor.show_browser(
            &scene,
            Browser::new(Page::Children {
                parent: scene.id("post"),
            }),
        );
        assert!(!editor.browser.as_ref().unwrap().lines[0].active);
        click(&mut editor, &scene, 35., ROW_Y + 5.)?;
        assert_eq!(editor.selected_id(), scene.id("lantern"));
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    fn draft_field(editor: &mut Editor, scene: &mut Scene, index: usize, text: &str) -> Result<()> {
        click(editor, scene, 201., FIELD_Y + index as f64 * FIELD_H + 4.)?;
        assert_eq!(
            editor.field_key(scene, KeyCode::Digit1, Some(text), ModifiersState::empty()),
            Some(false)
        );
        Ok(())
    }

    #[test]
    fn numeric_placement_preserves_a_distant_imports_pivot_parent_and_history() -> Result<()> {
        use voxel_scene::kinds::Transform;
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let base = project.scene("yard-import").canonicalize()?;
        let file = std::env::temp_dir().join(format!("lv-numeric-pose-{}.ron", std::process::id()));
        let weak = fs::read(&base)?;
        fs::write(&file, format!(r#"(format:1,name:"precision",role:Scene,layers:[File({base:?})],
            entities:[(id:"parent",parts:{{"Transform":(at:(-2000000.125,10.1,2000000.375),rot:YawPitch(43,12),scale:1.25)}})],
            over:(entities:{{"imported.arch":(parent:Some(Some("parent")),parts:{{"Transform":(at:(1,2,3))}})}}))"#))?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let arch = scene.id("imported.arch").unwrap();
        let row = scene.stage().row("imported.arch").unwrap();
        let grid = scene.placed_model_grid(arch)?.unwrap();
        assert_ne!(grid.pivot, [f64::from(grid.size[0]) / 2., 0., f64::from(grid.size[2]) / 2.]);
        let pose = |s: &Scene| s.stage().placed(s.stage().row("imported.arch").unwrap());
        let mut ed = Editor::default();
        ed.toggle(true);
        ed.select_row(&scene, None, row)?;
        let plain = ModifiersState::empty();
        let ctrl = ModifiersState::CONTROL;
        let edit = |ed: &mut Editor, s: &mut Scene, y, value: &str, accept| -> Result<Option<bool>> {
            click(ed, s, 127., y)?;
            assert!(ed.browser.as_ref().unwrap().draft.is_some());
            assert_eq!(ed.field_key(s, KeyCode::Digit1, Some(value), plain), Some(false));
            Ok(ed.field_key(s, if accept { KeyCode::Enter } else { KeyCode::Escape }, None, plain))
        };
        let initial = pose(&scene);
        assert_eq!(edit(&mut ed, &mut scene, 94., "1, 2", true)?, Some(false));
        assert!(ed.browser.as_ref().unwrap().draft.is_some());
        ed.field_key(&mut scene, KeyCode::Escape, None, plain);
        assert_eq!(edit(&mut ed, &mut scene, 94., "0 0 0", false)?, Some(false));
        assert_eq!(pose(&scene), initial);
        let target = [2000000.15625, 11.09375, -2000000.28125];
        assert_eq!(edit(&mut ed, &mut scene, 94., "2000000.15625, 11.09375, -2000000.28125", true)?, Some(true));
        assert!(DVec3::from(pose(&scene).at).abs_diff_eq(target.into(), 2e-9));
        assert_eq!(pose(&scene).rot, initial.rot);
        assert!(ed.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(pose(&scene), initial);
        assert!(ed.key(&mut scene, KeyCode::KeyY, ctrl)?);
        let local = scene.typed::<Transform>(arch).unwrap().at;
        assert_eq!(edit(&mut ed, &mut scene, 117., "24.5 -38.75 81.25", true)?, Some(true));
        let q = glam::Quat::from_euler(EulerRot::XYZ, 24.5f32.to_radians(), -38.75f32.to_radians(), 81.25f32.to_radians());
        assert!(pose(&scene).rot.dot(q).abs() > 1. - 1e-6);
        assert_eq!(pose(&scene).scale, initial.scale);
        assert_eq!(edit(&mut ed, &mut scene, 137., "-2", true)?, Some(false));
        ed.field_key(&mut scene, KeyCode::Escape, None, plain);
        let rotated = pose(&scene);
        assert_eq!(edit(&mut ed, &mut scene, 137., "1.875", true)?, Some(true));
        assert_eq!(pose(&scene).scale, 1.875);
        assert_eq!(scene.typed::<Transform>(arch).unwrap().scale, 1.5);
        assert_eq!(scene.typed::<Transform>(arch).unwrap().at, local);
        assert!(ed.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(pose(&scene), rotated);
        assert!(ed.key(&mut scene, KeyCode::KeyY, ctrl)?);
        let bounds = scene.placed_bounds(arch)?;
        ed.key(&mut scene, KeyCode::KeyS, ctrl)?;
        let reopened = open()?;
        assert_eq!(pose(&reopened), pose(&scene));
        assert_eq!(bounds, reopened.placed_bounds(arch)?);
        assert_eq!(ed.selected_id(), Some(arch));
        assert_eq!(fs::read(&base)?, weak);
        fs::remove_file(file)?;
        Ok(())
    }

    #[test]
    fn camera_fields_preview_the_composed_view_and_persist_independent_layer_opinions() -> Result<()> {
        use crate::viewer::camera::CameraPreview;
        const PLAIN: ModifiersState = ModifiersState::empty();
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/camera-preview.layer.ron");
        let original = fs::read(&base)?;
        let dir = std::env::temp_dir().join(format!("lv-view-fields-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let top = dir.join("camera.scene.ron");
        let lower = dir.join("production.layer.ron");
        fs::write(&lower, format!(r#"(format:1,name:"Production",role:Layer,layers:[File({base:?})])"#))?;
        fs::write(&top, r#"(format:1,name:"Camera",role:Scene,layers:[File("production.layer.ron")])"#)?;
        let open = || Scene::read(&top, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let mut editor = Editor::default();
        editor.toggle(true);
        let row = scene.stage().row("shot").unwrap();
        editor.select_row(&scene, None, row)?;
        let owner = scene.stage().id(row);
        editor.show_browser(&scene, Browser::new(Page::Parts { owner, kind: "View".into() }));
        click(&mut editor, &scene, 282., 215.)?;
        assert_eq!(editor.preview_view(), Some(owner));
        let mut preview = CameraPreview::default();
        let mut spawn = scene.start().fov_deg.to_radians();
        let mut camera = Camera { pos: DVec3::new(-70., 7., 21.), yaw: 2., pitch: 0.3, fov_y: spawn };
        let free = camera;
        preview.update(&scene, editor.preview_view(), &mut camera, &mut spawn)?;
        assert_eq!(camera.pos.to_array(), [24., 9.1, 32.]);
        assert!(camera.yaw.abs() < 1e-5);
        assert_eq!(camera.fov_y, 55f32.to_radians());
        assert_eq!(preview.environment(&scene).exposure, 0.5);
        for (name, input) in [("fov_deg", "28"), ("exposure", "3")] {
            let index = editor.browser.as_ref().unwrap().lines.iter().position(|l| l.label == name).unwrap();
            draft_field(&mut editor, &mut scene, index, input)?;
            assert_eq!(editor.field_key(&mut scene, KeyCode::Enter, None, PLAIN), Some(true));
        }
        preview.update(&scene, editor.preview_view(), &mut camera, &mut spawn)?;
        assert_eq!(camera.fov_y, 28f32.to_radians());
        assert_eq!(preview.environment(&scene).exposure, 3.);
        assert_eq!(scene.env().exposure, 1.);
        editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        preview.update(&scene, editor.preview_view(), &mut camera, &mut spawn)?;
        assert_eq!(preview.environment(&scene).exposure, 0.5);
        assert_eq!(camera.fov_y, 28f32.to_radians());
        editor.key(&mut scene, KeyCode::KeyY, ModifiersState::CONTROL)?;
        let index = editor.browser.as_ref().unwrap().lines.iter().position(|l| l.label == "fov_deg").unwrap();
        for invalid in ["0", "180", "1e-45", "NaN"] {
            draft_field(&mut editor, &mut scene, index, invalid)?;
            assert_eq!(editor.field_key(&mut scene, KeyCode::Enter, None, PLAIN), Some(false));
            assert!(editor.cancel_field());
        }
        editor.key(&mut scene, KeyCode::KeyS, ModifiersState::CONTROL)?;
        assert_eq!(fs::read(&base)?, original);
        let saved = fs::read_to_string(&top)?;
        assert!(saved.contains("shot") && !saved.contains("Transform") && !saved.contains("Spawn"));
        let reopened = open()?;
        assert_eq!(reopened.view("shot")?.unwrap().fov_deg, 28.);
        assert_eq!(reopened.typed::<voxel_scene::kinds::View>(owner).unwrap().exposure, 3.);
        let stronger = scene.stack().target();
        let weaker = scene.stack().layers().iter().position(|l| l.path == lower).unwrap();
        scene.set_target(weaker)?;
        draft_field(&mut editor, &mut scene, index, "45")?;
        assert_eq!(editor.field_key(&mut scene, KeyCode::Enter, None, PLAIN), Some(true));
        editor.key(&mut scene, KeyCode::KeyS, ModifiersState::CONTROL)?;
        assert!(fs::read_to_string(&lower)?.contains("45.0"));
        assert_eq!(fs::read_to_string(&top)?, saved);
        assert_eq!(open()?.view("shot")?.unwrap().fov_deg, 28.);
        scene.set_target(stronger)?;
        editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        editor.key(&mut scene, KeyCode::KeyS, ModifiersState::CONTROL)?;
        assert!(!fs::read_to_string(&lower)?.contains("45.0"));
        editor.browse_key(&scene, KeyCode::KeyV, PLAIN);
        preview.update(&scene, editor.preview_view(), &mut camera, &mut spawn)?;
        assert_eq!((camera.pos, camera.yaw, camera.pitch, camera.fov_y), (free.pos, free.yaw, free.pitch, free.fov_y));
        assert_eq!(preview.environment(&scene).exposure, 1.);
        scene.apply(Change::Set {target: Target::Entity(IdText("start".into())), kind:"View".into(), field:"fov_deg".into(), value:Some(raw("40.0")?)})?;
        preview.update(&scene, None, &mut camera, &mut spawn)?;
        assert_eq!(camera.fov_y, 40f32.to_radians());
        assert_eq!(camera.pos, free.pos);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn edit_light_fields_in_the_target_layer_and_preserve_history_and_reopen() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let dir = std::env::temp_dir().join(format!("lv-light-field-test-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let base = project.scene("yard").canonicalize()?;
        let base_source = fs::read(&base)?;
        let middle = dir.join("lighting.layer.ron");
        fs::write(
            &middle,
            format!(r#"(format:1,name:"lighting",role:Layer,layers:[File({base:?})])"#),
        )?;
        let file = dir.join("test.scene.ron");
        fs::write(
            &file,
            r#"(format:1,name:"test",role:Scene,layers:[File("lighting.layer.ron")])"#,
        )?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let lamp = scene.id("lantern").unwrap();
        let mut e = Editor::default();
        e.toggle(true);
        e.select_row(&scene, None, scene.stage().row("lantern").unwrap())?;
        let original = scene.local_lights().1[0];
        let version = scene.local_lights().0;
        let plain = ModifiersState::empty();
        let control = ModifiersState::CONTROL;
        for (index, text) in [(0, "#3366FF"), (1, "90"), (2, "18.5")] {
            draft_field(&mut e, &mut scene, index, text)?;
            assert_eq!(
                e.field_key(&mut scene, KeyCode::Enter, None, plain),
                Some(true)
            );
        }
        let edited = scene.local_lights().1[0];
        assert_eq!(edited.position, original.position);
        assert_eq!((edited.intensity, edited.radius_m), (90., 18.5));
        assert!(edited.color[2] == 1. && (edited.color[0] - 0.03310477).abs() < 1e-6);
        assert_eq!(scene.local_lights().0, version + 3);
        draft_field(&mut e, &mut scene, 1, "5")?;
        e.field_key(&mut scene, KeyCode::Escape, None, plain);
        assert_eq!(scene.local_lights().1[0], edited);
        draft_field(&mut e, &mut scene, 2, "-2")?;
        assert_eq!(
            e.field_key(&mut scene, KeyCode::Enter, None, plain),
            Some(false)
        );
        e.field_key(&mut scene, KeyCode::KeyA, None, control);
        e.field_key(&mut scene, KeyCode::Digit0, Some("0"), plain);
        assert_eq!(
            e.field_key(&mut scene, KeyCode::Enter, None, plain),
            Some(false)
        );
        assert!(e.cancel_field());
        assert_eq!(scene.local_lights().0, version + 3);
        for _ in 0..3 {
            assert!(e.key(&mut scene, KeyCode::KeyZ, control)?);
        }
        assert_eq!(scene.local_lights().1[0], original);
        assert!(!e.key(&mut scene, KeyCode::KeyZ, control)?);
        for _ in 0..3 {
            assert!(e.key(&mut scene, KeyCode::KeyY, control)?);
        }
        e.key(&mut scene, KeyCode::KeyS, control)?;
        let saved = fs::read_to_string(&file)?;
        assert!(saved.contains("lantern") && saved.contains("90.0") && !saved.contains("embers"));
        assert_eq!(open()?.local_lights().1[0], edited);
        assert_eq!(fs::read(&base)?, base_source);
        let top = scene.stack().target();
        let lower = scene
            .stack()
            .layers()
            .iter()
            .position(|l| l.path == middle)
            .unwrap();
        scene.set_target(lower)?;
        draft_field(&mut e, &mut scene, 1, "30")?;
        assert_eq!(
            e.field_key(&mut scene, KeyCode::Enter, None, plain),
            Some(true)
        );
        assert!(e.notice.as_ref().unwrap().contains("stronger"));
        assert_eq!(scene.local_lights().1[0].intensity, 90.);
        e.key(&mut scene, KeyCode::KeyS, control)?;
        assert!(fs::read_to_string(&middle)?.contains("30.0"));
        assert_eq!(fs::read_to_string(&file)?, saved);
        scene.set_target(top)?;
        e.key(&mut scene, KeyCode::KeyZ, control)?;
        e.key(&mut scene, KeyCode::KeyS, control)?;
        assert!(!fs::read_to_string(&middle)?.contains("30.0"));
        assert_eq!(scene.local_lights().1[0], edited);
        // A draft is tied to the active layer and fails without publishing on a target change.
        draft_field(&mut e, &mut scene, 0, "1,2,3")?;
        scene.set_target(lower)?;
        assert_eq!(
            e.field_key(&mut scene, KeyCode::Enter, None, plain),
            Some(false)
        );
        assert_eq!(e.selected_id(), Some(lamp));
        assert!(e.cancel_field());
        scene.set_target(top)?;
        // Even individually finite values cannot overflow the submitted light colour.
        draft_field(&mut e, &mut scene, 0, "3e38,0,0")?;
        assert_eq!(
            e.field_key(&mut scene, KeyCode::Enter, None, plain),
            Some(false)
        );
        assert!(e.cancel_field());
        assert_eq!(scene.local_lights().1[0], edited);
        assert!(scene.save()?.is_empty());
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    #[ignore = "profile a 100,000-row authored hierarchy"]
    fn hierarchy_100k_profile() -> Result<()> {
        use std::{hint::black_box, time::Instant};
        let mut text = String::from(
            r#"(format:1,name:"many",role:Scene,
            defs:{"world":{"frame":(depth:6,block:16,voxel_m:0.0625)},"material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))) }},
            entities:[(id:"start",parts:{"Spawn":(),"View":()}),"#,
        );
        let dense = std::env::var_os("LV_HIERARCHY_LIGHTS").is_some();
        for n in 1..99998 {
            let parts = match (dense, n) {
                (true, 49999) => r#",parts:{"Transform":(),"Light":()}"#,
                (true, 99997) => r#",parent:Some("item.049999"),parts:{"Light":()}"#,
                (true, _) => r#",parts:{"Light":()}"#,
                _ => "",
            };
            writeln!(text, r#"(id:"item.{n:06}",name:"Item {n}"{parts}),"#)?;
        }
        text.push_str(r#"(id:"item.099998",parts:{"View":(fov_deg:55.,exposure:0.75)}),"#);
        text.push_str(r#"(id:"item.099999",name:"Item 99999",parts:{"Light":(intensity:7.0)})])"#);
        let file =
            std::env::temp_dir().join(format!("lv-browse-large-{}.scene.ron", std::process::id()));
        fs::write(&file, text)?;
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let lamps = scene.local_lights().1.len();
        assert_eq!(lamps, if dense { 99_998 } else { 1 });
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.toggle_list(&scene);
        editor.update_scale(1.);
        let initial = editor.revision;
        let start = Instant::now();
        for _ in 0..100_000 {
            black_box(&mut editor).refresh(black_box(&scene), None)?;
            editor.update_scale(1.);
        }
        let idle = start.elapsed();
        assert_eq!(editor.revision, initial);
        let roots = 100_000 - usize::from(dense);
        assert_eq!(editor.browser.as_ref().unwrap().total, roots);
        editor.scroll_browser(&scene, isize::MAX);
        assert_eq!(
            editor.browser.as_ref().unwrap().lines.last().unwrap().value,
            "item.099999"
        );
        let mut pages = Vec::new();
        for n in 0..128 {
            let start = Instant::now();
            editor.scroll_browser(&scene, if n % 2 == 0 { isize::MIN } else { isize::MAX });
            editor.update_scale(1.);
            pages.push(start.elapsed());
        }
        pages.sort();
        eprintln!("100000 entities, 6 visible, idle {:.1} ns/frame across 100000 frames; 128 CPU page changes including raster p50 {:?} p99 {:?}",idle.as_nanos() as f64/100_000.,pages[64],pages[126]);
        editor.select_row(&scene, None, scene.stage().row("item.099999").unwrap())?;
        editor.toggle_list(&scene);
        assert_eq!(editor.browser.as_ref().unwrap().offset, roots - 6);
        editor.toggle_parts(&scene);
        let mut edits = Vec::new();
        for _ in 0..256 {
            draft_field(&mut editor, &mut scene, 1, "15.25")?;
            let tick = Instant::now();
            assert_eq!(
                editor.field_key(&mut scene, KeyCode::Enter, None, ModifiersState::empty()),
                Some(true)
            );
            assert_eq!(scene.local_lights().1[lamps - 1].intensity, 15.25);
            assert!(editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?);
            assert_eq!(scene.local_lights().1[lamps - 1].intensity, 7.);
            edits.push(tick.elapsed());
        }
        edits.sort();
        eprintln!("100000 entities, {lamps} lights, 256 authored light commit+undo pairs including composed inspector refresh: p50 {:?} p99 {:?}",edits[128],edits[253]);
        if dense {
            let root = scene.id("item.049999").unwrap();
            let mut moves = Vec::with_capacity(256);
            for i in 0..256 {
                let at = [2_000_000.125 + i as f64, 0., -2_000_000.25];
                let tick = Instant::now();
                scene.set(root, &voxel_scene::kinds::Transform { at, ..Default::default() })?;
                moves.push(tick.elapsed());
                let lights = scene.local_lights().1;
                assert_eq!(lights[49_998].position, at);
                assert_eq!(lights[lamps - 2].position, at);
                assert_eq!(lights[49_999].position, [0.; 3]);
            }
            moves.sort();
            eprintln!("{lamps} lights, 256 live parent moves: p50 {:?} p99 {:?}", moves[128], moves[253]);
        }
        let pairs = 128;
        for name in ["start", "item.099998"] {
            let row = scene.stage().row(name).unwrap();
            let id = scene.stage().id(row);
            for (field, input) in [("fov_deg", "43.5"), ("exposure", "2.25")] {
                editor.select_row(&scene, None, row)?;
                editor.show_browser(&scene, Browser::new(Page::Parts { owner: id, kind: "View".into() }));
                let index = editor.browser.as_ref().unwrap().lines.iter().position(|l| l.label == field).unwrap();
                let mut times = Vec::with_capacity(pairs);
                for sample in 0..=pairs {
                    draft_field(&mut editor, &mut scene, index, input)?;
                    let tick = Instant::now();
                    assert_eq!(editor.field_key(&mut scene, KeyCode::Enter, None, ModifiersState::empty()), Some(true));
                    assert!(editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?);
                    if sample > 0 { times.push(tick.elapsed()); }
                }
                times.sort();
                eprintln!("100000 entities, {pairs} {name} View.{field} commit+undo pairs, p50 {:?} p99 {:?}",
                    times[pairs / 2], times[(pairs - 1) * 99 / 100]);
            }
        }
        fs::remove_file(file)?;
        Ok(())
    }
}
