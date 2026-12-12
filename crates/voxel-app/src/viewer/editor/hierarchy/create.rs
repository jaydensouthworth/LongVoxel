use super::*;
use voxel_scene::{
    effects::{EffectDef, Emitter, Light},
    kinds::{Rot, Transform, View},
    Change, Fields, IdText, Record,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Camera,
    Light,
    Emitter,
    Empty,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Camera, Self::Light, Self::Emitter, Self::Empty];

    fn name(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::Light => "Point light",
            Self::Emitter => "Particle emitter",
            Self::Empty => "Empty entity",
        }
    }
}

pub(super) struct CreateMenu {
    parent: Option<IdText>,
    file: String,
    eye: Camera,
    exposure: f32,
    kind: usize,
    name: String,
    effects: Vec<String>,
    effect: usize,
}

impl CreateMenu {
    fn kind(&self) -> Kind {
        Kind::ALL[self.kind]
    }

    pub(super) fn draw(&self, p: &mut Panel, notice: Option<&str>) {
        p.text(15., 8., 18., "New entity", ACCENT);
        p.text(286., 10., 14., "Esc  Back", LINK);
        let parent = self.parent.as_ref().map_or("Scene root", |id| &id.0);
        p.column(15., 359., 34., 14., &format!("Parent    {parent}"), LIGHT);
        p.column(15., 359., 55., 13., &self.file, MUTED);
        p.text(15., 82., 15., "Type", MUTED);
        p.text(103., 82., 17., "‹", LINK);
        p.text(137., 82., 16., self.kind().name(), LIGHT);
        p.text(340., 82., 17., "›", LINK);
        p.text(15., 112., 15., "Name", MUTED);
        let typed = if self.name.is_empty() {
            self.kind().name()
        } else {
            &self.name
        };
        p.column(103., 359., 112., 16., &format!("{typed}▏"), LINK);
        if self.kind() == Kind::Emitter {
            p.text(15., 141., 15., "Effect", MUTED);
            p.text(103., 141., 17., "‹", LINK);
            p.column(
                137.,
                328.,
                141.,
                15.,
                self.effects
                    .get(self.effect)
                    .map_or("New particle effect", String::as_str),
                LIGHT,
            );
            p.text(340., 141., 17., "›", LINK);
        }
        let location = if self.kind() == Kind::Camera {
            "Copies the current view and lens"
        } else {
            "Starts 2 m in front of the current view"
        };
        p.column(
            15.,
            359.,
            173.,
            14.,
            notice.unwrap_or(location),
            if notice.is_some() { ACCENT } else { MUTED },
        );
        p.text(15., 207., 15., "Create  Enter", LINK);
    }

    fn step(&mut self, dir: isize, effect: bool) {
        if effect {
            if !self.effects.is_empty() {
                self.effect =
                    (self.effect as isize + dir).rem_euclid(self.effects.len() as isize) as usize;
            }
        } else {
            self.kind = (self.kind as isize + dir).rem_euclid(Kind::ALL.len() as isize) as usize;
        }
    }

    fn change(&self, scene: &Scene) -> Result<(Change, Id)> {
        let parent = self
            .parent
            .as_ref()
            .map(|p| {
                scene
                    .stage()
                    .row(&p.0)
                    .map(|row| scene.stage().placed(row))
                    .context("The parent was removed.")
            })
            .transpose()?
            .unwrap_or_default();
        let kind = self.kind();
        let at = if kind == Kind::Camera {
            self.eye.pos
        } else {
            self.eye.pos + 2. * self.eye.basis().z_axis.as_dvec3()
        };
        let mut pose = Transform {
            at: parent.local_position(at.to_array())?,
            ..Default::default()
        };
        if kind == Kind::Camera {
            let world = Rot::YawPitch(self.eye.yaw.to_degrees(), self.eye.pitch.to_degrees());
            pose.rot = if self.parent.is_some() {
                parent.local_rotation(world.quat())?
            } else {
                world
            };
        }
        let id = IdText::mint();
        let name = self.name.trim();
        let mut record =
            Record::new(&id.0, if name.is_empty() { kind.name() } else { name }).with(&pose)?;
        record.parent = self.parent.clone();
        let record = match kind {
            Kind::Camera => record.with(&View {
                fov_deg: self.eye.fov_y.to_degrees(),
                exposure: self.exposure,
            })?,
            Kind::Light => record.with(&Light::default())?,
            Kind::Empty => record,
            Kind::Emitter => {
                if let Some(effect) = self.effects.get(self.effect) {
                    record.with(&Emitter {
                        effect: effect.clone(),
                        ..Default::default()
                    })?
                } else {
                    // One edit owns the new effect and the entity that references it.
                    let effect = format!("particles-{}", &id.0[1..]);
                    let fields = Fields::of(&EffectDef {
                        rate: 12.,
                        speed: [0.3, 1.],
                        spread: 0.2,
                        ..Default::default()
                    })?;
                    let define = Change::Define {
                        kind: "effect".into(),
                        name: effect.clone(),
                        fields,
                    };
                    let add = Change::Add(record.with(&Emitter {
                        effect,
                        ..Default::default()
                    })?);
                    return Ok((Change::Group(vec![define, add]), id.id()?));
                }
            }
        };
        Ok((Change::Add(record), id.id()?))
    }
}

impl CreateMenu {
    fn new(scene: &Scene, eye: Camera, exposure: f32, parent: Option<Id>) -> Self {
        Self {
            parent: parent.and_then(|id| scene.id_text(id)).cloned(),
            file: format!(
                "File    {}",
                scene.stack().layers()[scene.stack().target()]
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ),
            eye,
            exposure,
            name: String::new(),
            kind: 0,
            effects: scene
                .effects()
                .particle_effects
                .iter()
                .map(|e| e.name.clone())
                .collect(),
            effect: 0,
        }
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn create_docked(
        &mut self, scene: &mut Scene, eye: Camera, child: bool, kind: &str, name: &str,
    ) -> Result<()> {
        let parent = if child { Some(self.selected_id().context("Select a parent")?) } else { None };
        let mut menu = CreateMenu::new(scene, eye, scene.env().exposure, parent);
        menu.kind = match kind {
            "camera" => 0,
            "light" => 1,
            "emitter" => 2,
            "empty" => 3,
            _ => anyhow::bail!("Choose camera, light, emitter or empty"),
        };
        menu.name = name.into();
        let (change, id) = menu.change(scene)?;
        self.apply_and_select(scene, change, Some(id))
    }

    fn begin_creation(&mut self, scene: &Scene, eye: Camera, exposure: f32) {
        let parent = match self.browser.as_ref().map(|b| &b.page) {
            Some(Page::Children { parent }) => *parent,
            _ => self.selected_id(),
        };
        let menu = CreateMenu::new(scene, eye, exposure, parent);
        if self.browser.is_none() {
            self.show_browser(scene, Browser::list(scene, self.selected_id()));
        }
        self.browser.as_mut().unwrap().creation = Some(menu);
        self.status(None);
    }

    fn create_entity(&mut self, scene: &mut Scene) -> Result<()> {
        let menu = self
            .browser
            .as_ref()
            .and_then(|b| b.creation.as_ref())
            .context("No new entity is being edited.")?;
        let (change, id) = menu.change(scene)?;
        self.apply_and_select(scene, change, Some(id))
    }

    pub fn creation_key(
        &mut self,
        scene: &mut Scene,
        eye: Camera,
        exposure: f32,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
        repeat: bool,
    ) -> Option<Result<bool>> {
        if !self.active || self.brush.is_some() || self.palette.is_some() || self.drag.is_some() || code == KeyCode::F11 {
            return None;
        }
        let Some(menu) = self.browser.as_mut().and_then(|b| b.creation.as_mut()) else {
            if code != KeyCode::KeyN
                || !mods.is_empty()
                || self
                    .browser
                    .as_ref()
                    .is_some_and(|b| b.query.is_some() || b.draft.is_some())
            {
                return None;
            }
            if !repeat {
                self.begin_creation(scene, eye, exposure);
            }
            return Some(Ok(false));
        };
        match code {
            KeyCode::Escape => self.browser.as_mut().unwrap().creation = None,
            KeyCode::Enter | KeyCode::NumpadEnter if !repeat => {
                return Some(self.create_entity(scene).map(|()| true))
            }
            KeyCode::ArrowLeft => menu.step(-1, false),
            KeyCode::ArrowRight => menu.step(1, false),
            KeyCode::ArrowUp if menu.kind() == Kind::Emitter => menu.step(-1, true),
            KeyCode::ArrowDown if menu.kind() == Kind::Emitter => menu.step(1, true),
            KeyCode::Backspace => {
                menu.name.pop();
            }
            KeyCode::KeyA if mods.control_key() => menu.name.clear(),
            _ if !mods.intersects(
                ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SUPER,
            ) =>
            {
                if let Some(text) = text {
                    menu.name.extend(text.chars().filter(|c| !c.is_control()));
                }
            }
            _ => {}
        }
        self.status(None);
        Some(Ok(false))
    }

    pub fn creation_click(
        &mut self,
        scene: &mut Scene,
        eye: Camera,
        exposure: f32,
        shown: vk::Rect2D,
    ) -> Result<Option<bool>> {
        if !self.active || self.brush.is_some() || self.palette.is_some() || self.drag.is_some() {
            return Ok(None);
        }
        let (Some(cursor), Some(panel)) = (self.cursor, self.picture.as_ref()) else {
            return Ok(None);
        };
        let rect = panel.rect(area(shown));
        let x = (cursor[0] - f64::from(rect.x)) / panel.scale;
        let y = (cursor[1] - f64::from(rect.y)) / panel.scale;
        if let Some(menu) = self.browser.as_mut().and_then(|b| b.creation.as_mut()) {
            if rect.holds(cursor) {
                if y < 30. && x >= 277. {
                    self.browser.as_mut().unwrap().creation = None;
                } else if (75. ..104.).contains(&y) && x >= 98. {
                    menu.step(if x < 135. { -1 } else { 1 }, false);
                } else if (134. ..165.).contains(&y) && x >= 98. && menu.kind() == Kind::Emitter {
                    menu.step(if x < 135. { -1 } else { 1 }, true);
                } else if (200. ..236.).contains(&y) && x < 150. {
                    self.create_entity(scene)?;
                    return Ok(Some(true));
                }
            }
            self.status(None);
            return Ok(Some(false));
        }
        let list_link = self
            .browser
            .as_ref()
            .is_some_and(|b| matches!(b.page, Page::Children { .. }) && b.query.is_none())
            && (29. ..ROW_Y).contains(&y)
            && x >= 250.;
        let child_link = self
            .entity_actions_y()
            .is_some_and(|v| (v - 4. ..v + 18.).contains(&y))
            && x >= 265.;
        if rect.holds(cursor) && (list_link || child_link) {
            self.begin_creation(scene, eye, exposure);
            return Ok(Some(false));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    use voxel_scene::{Overrides, Registry};

    #[test]
    fn create_children_from_the_view_and_recover_authored_ids_and_effects() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("lv-create-entities-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let base =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/camera-preview.layer.ron");
        let file = dir.join("new.scene.ron");
        fs::write(
            &file,
            format!(r#"(format:1,name:"New",role:Scene,layers:[File({base:?})])"#),
        )?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let mut editor = Editor::default();
        editor.toggle(true);
        let eye = Camera {
            pos: DVec3::new(-2_000_000.0625, 12., 2_000_000.375),
            yaw: -1.12,
            pitch: 0.52,
            fov_y: 47f32.to_radians(),
        };
        let key = |e: &mut Editor, s: &mut Scene, code, text| {
            e.creation_key(s, eye, 1.75, code, text, ModifiersState::empty(), false)
                .unwrap()
        };
        let mount = scene.stage().row("mount").unwrap();
        editor.select_row(&scene, None, mount)?;
        key(&mut editor, &mut scene, KeyCode::KeyN, None)?;
        key(&mut editor, &mut scene, KeyCode::Escape, None)?;
        assert!(scene.stack().dirty().is_empty());
        let mut saved = Vec::new();
        for (kind, name) in ["Far shot", "Fill", "Dust", "Group"]
            .into_iter()
            .enumerate()
        {
            editor.select_row(&scene, None, scene.stage().row("mount").unwrap())?;
            key(&mut editor, &mut scene, KeyCode::KeyN, None)?;
            for _ in 0..kind {
                key(&mut editor, &mut scene, KeyCode::ArrowRight, None)?;
            }
            key(&mut editor, &mut scene, KeyCode::KeyX, Some(name))?;
            assert!(key(&mut editor, &mut scene, KeyCode::Enter, None)?);
            let id = editor.selected_id().unwrap();
            let text = scene.id_text(id).unwrap().0.clone();
            let record = scene.stage().entity(&text).unwrap();
            assert_eq!(record.name, name);
            assert_eq!(record.parent.as_ref().unwrap().0, "mount");
            let expected = if kind == 0 {
                eye.pos
            } else {
                eye.pos + 2. * eye.basis().z_axis.as_dvec3()
            };
            let actual = scene.stage().placed(scene.stage().row(&text).unwrap()).at;
            assert!((DVec3::from(actual) - expected).length() < 1e-8);
            match kind {
                0 => {
                    let shot = scene.view(&text)?.unwrap();
                    assert!((shot.yaw_deg - eye.yaw.to_degrees()).abs() < 0.0001);
                    assert!((shot.pitch_deg - eye.pitch.to_degrees()).abs() < 0.0001);
                    assert_eq!(shot.fov_deg, eye.fov_y.to_degrees());
                    assert_eq!(scene.typed::<View>(id).unwrap().exposure, 1.75);
                }
                1 => assert_eq!(scene.local_lights().1.len(), 1),
                2 => assert_eq!(scene.effects().emitters.len(), 1),
                _ => {}
            }
            assert!(editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?);
            assert!(scene.id(&text).is_none());
            assert_eq!(editor.selected_id(), scene.id("mount"));
            if kind == 2 {
                assert!(scene.effects().particle_effects.is_empty());
            }
            assert!(editor.key(&mut scene, KeyCode::KeyY, ModifiersState::CONTROL)?);
            assert_eq!(editor.selected_id(), Some(id));
            saved.push((text, id));
        }
        scene.save()?;
        let reopened = open()?;
        for (text, id) in saved {
            assert_eq!(reopened.id(&text), Some(id));
        }
        assert_eq!(reopened.effects().particle_effects.len(), 1);
        assert!(reopened.effects().particle_effects[0].rate > 0.);
        assert_eq!(reopened.effects().emitters.len(), 1);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
