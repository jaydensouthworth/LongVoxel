//! Numeric component fields edit a draft. Commit one field into the current authoring
//! target so stronger/weaker opinions and the normal undo stack still apply.
use super::super::{commands::pose_change, handles::Tool};
use super::*;
use voxel_scene::{file::raw_of, Change};

#[derive(Clone, Copy)]
enum Field {
    Color,
    Intensity,
    Radius,
    Fov,
    Exposure,
}

pub(in crate::viewer::editor) fn field_change(
    kind: &str,
    key: &str,
    id: voxel_scene::IdText,
    value: &str,
) -> Result<Option<Change>> {
    Field::from_key(kind, key).map(|f| f.change(id, value)).transpose()
}

impl Field {
    fn from_key(kind: &str, key: &str) -> Option<Self> {
        match (kind, key) {
            ("Light", "color") => Some(Self::Color),
            ("Light", "intensity") => Some(Self::Intensity),
            ("Light", "radius_m") => Some(Self::Radius),
            ("View", "fov_deg") => Some(Self::Fov),
            ("View", "exposure") => Some(Self::Exposure),
            _ => None,
        }
    }
    fn kind(self) -> &'static str {
        match self {
            Self::Fov | Self::Exposure => "View",
            _ => "Light",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Intensity => "intensity",
            Self::Radius => "radius_m",
            Self::Fov => "fov_deg",
            Self::Exposure => "exposure",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Color => "Colour",
            Self::Intensity => "Intensity",
            Self::Radius => "Radius (m)",
            Self::Fov => "Vertical field of view (°)",
            Self::Exposure => "Exposure",
        }
    }
    fn help(self) -> &'static str {
        match self {
            Self::Color => "Three linear RGB values or an sRGB #RRGGBB colour",
            Self::Intensity => "Linear intensity at one metre. Zero turns the light off.",
            Self::Radius => "Distance in metres at which the light fades out.",
            Self::Fov => "Vertical angle in degrees, greater than 0 and below 180.",
            Self::Exposure => "Linear brightness multiplier. 1 is neutral.",
        }
    }
    fn change(self, owner: voxel_scene::IdText, input: &str) -> Result<Change> {
        let parse = |word: &str| -> Result<f32> {
            let value: f32 = word
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite() && *v >= 0.)
                .context("Enter a finite number of zero or greater.")?;
            Ok(value)
        };
        let text = input.trim();
        let value = match self {
            Self::Color => {
                let color = if let Some(hex) = text.strip_prefix('#') {
                    anyhow::ensure!(
                        hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                        "Use six hex digits, for example #FF8844."
                    );
                    std::array::from_fn(|i| {
                        let c =
                            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap() as f32 / 255.;
                        if c <= 0.04045 {
                            c / 12.92
                        } else {
                            ((c + 0.055) / 1.055).powf(2.4)
                        }
                    })
                } else {
                    let rgb = text
                        .strip_prefix('(')
                        .and_then(|s| s.strip_suffix(')'))
                        .unwrap_or(text);
                    let mut parts = rgb
                        .split(|c: char| c == ',' || c.is_ascii_whitespace())
                        .filter(|p| !p.is_empty());
                    let mut rgb = [0.; 3];
                    for c in &mut rgb {
                        *c = parse(
                            parts
                                .next()
                                .context("Enter three RGB values, for example 1, 0.5, 0.")?,
                        )?;
                    }
                    anyhow::ensure!(parts.next().is_none(), "Enter exactly three RGB values.");
                    rgb
                };
                raw_of(&color)?
            }
            Self::Intensity | Self::Exposure => raw_of(&parse(text)?)?,
            Self::Fov => {
                let degrees = parse(text)?;
                anyhow::ensure!(
                    degrees > 0.
                        && degrees < 180.
                        && (degrees.to_radians() * 0.5).tan().recip().is_finite(),
                    "Enter an angle greater than 0 and below 180°."
                );
                raw_of(&degrees)?
            }
            Self::Radius => {
                let r = parse(text)?;
                anyhow::ensure!(r > 0., "Radius must be greater than zero metres.");
                raw_of(&r)?
            }
        };
        Ok(Change::Set {
            target: Target::Entity(owner),
            kind: self.kind().into(),
            field: self.key().into(),
            value: Some(value),
        })
    }
}

#[derive(Clone, Copy)]
enum Property {
    Component(Field),
    Pose(Tool),
}

impl Property {
    fn value(self, scene: &Scene, owner: Id) -> Result<String> {
        let id = scene.id_text(owner).context("This entity was removed.")?;
        match self {
            Self::Component(f) => scene
                .get(&Target::Entity(id.clone()), f.kind())
                .and_then(|fields| fields.get(f.key()).map(|v| v.get_ron().to_owned()))
                .context("This field was removed."),
            Self::Pose(tool) => {
                let row = scene
                    .stage()
                    .row(&id.0)
                    .context("This entity was removed.")?;
                let world = scene.stage().placed(row);
                Ok(match tool {
                    Tool::Move => world.at.map(|v| v.to_string()).join(", "),
                    Tool::Rotate => {
                        let (x, y, z) = world.rot.to_euler(EulerRot::XYZ);
                        [x, y, z].map(|v| v.to_degrees().to_string()).join(", ")
                    }
                    Tool::Scale => world.scale.to_string(),
                })
            }
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Component(f) => f.title(),
            Self::Pose(Tool::Move) => "World position (m)",
            Self::Pose(Tool::Rotate) => "World rotation (°)",
            Self::Pose(Tool::Scale) => "World scale",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Component(f) => f.help(),
            Self::Pose(Tool::Move) => "Enter X, Y, Z in world metres.",
            Self::Pose(Tool::Rotate) => "Enter Euler X, Y, Z in degrees (XYZ order).",
            Self::Pose(Tool::Scale) => "Enter a positive, uniform world scale.",
        }
    }
}

fn entered_pose(tool: Tool, input: &str, mut current: WorldTransform) -> Result<WorldTransform> {
    if tool == Tool::Scale {
        let scale: f32 = input
            .trim()
            .parse()
            .context("Enter a positive finite scale.")?;
        anyhow::ensure!(
            scale.is_finite() && scale > 0.,
            "Enter a positive finite scale."
        );
        current.scale = scale;
    } else {
        let input = input.trim();
        let input = input
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(input);
        let mut parts = input
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty());
        let mut v = [0f64; 3];
        for n in &mut v {
            *n = parts
                .next()
                .context("Enter three numbers for X, Y and Z.")?
                .parse()
                .context("Enter three finite numbers.")?;
            anyhow::ensure!(n.is_finite(), "Enter three finite numbers.");
        }
        anyhow::ensure!(parts.next().is_none(), "Enter exactly three numbers.");
        if tool == Tool::Move {
            current.at = v;
        } else {
            let [x, y, z] = v.map(|n| (n % 360.).to_radians() as f32);
            current.rot = glam::Quat::from_euler(EulerRot::XYZ, x, y, z);
        }
    }
    Ok(current)
}

pub(super) struct Draft {
    owner: Id,
    layer: usize,
    file: String,
    field: Property,
    original: String,
    input: String,
    caret: usize,
    replace: bool,
    error: Option<String>,
}

impl Draft {
    pub(super) fn open(scene: &Scene, owner: Id, kind: &str, field: &str) -> Option<Self> {
        Self::new(
            scene,
            owner,
            Property::Component(Field::from_key(kind, field)?),
        )
    }

    pub(super) fn pose(scene: &Scene, owner: Id, tool: Tool) -> Option<Self> {
        Self::new(scene, owner, Property::Pose(tool))
    }

    fn new(scene: &Scene, owner: Id, field: Property) -> Option<Self> {
        let value = field.value(scene, owner).ok()?;
        let layer = scene.stack().target();
        let file = scene
            .stack()
            .layers()
            .get(layer)?
            .path
            .file_name()?
            .to_string_lossy()
            .into_owned();
        Some(Self {
            owner,
            layer,
            file,
            field,
            original: value.clone(),
            caret: value.len(),
            input: value,
            replace: true,
            error: None,
        })
    }
    pub(super) fn draw(&self, p: &mut Panel, name: &str) {
        p.text(
            15.,
            8.,
            17.,
            match self.field {
                Property::Pose(_) => "Edit transform",
                Property::Component(f) if f.kind() == "View" => "Edit camera",
                Property::Component(_) => "Edit light",
            },
            ACCENT,
        );
        p.column(15., 359., 33., 17., name, LIGHT);
        p.column(
            15.,
            359.,
            58.,
            14.,
            &format!("Write to   {}", self.file),
            MUTED,
        );
        p.text(15., 88., 15., self.field.title(), MUTED);
        let font_px = if matches!(self.field, Property::Pose(Tool::Move | Tool::Rotate)) {
            16.
        } else {
            20.
        };
        let value = if self.replace {
            self.input.clone()
        } else {
            let (head, tail) = self.input.split_at(self.caret);
            // Leave the caret on screen even for three long world coordinates.
            let font = FONT.as_scaled(font_px);
            let mut width = 0.;
            let mut start = self.caret;
            for (i, ch) in head.char_indices().rev() {
                width += font.h_advance(font.glyph_id(ch));
                if width > 335. {
                    break;
                }
                start = i;
            }
            format!("{}|{tail}", &head[start..])
        };
        p.column(
            15.,
            362.,
            110.,
            font_px,
            &value,
            if self.replace { LINK } else { LIGHT },
        );
        p.text(15., 145., 14., self.field.help(), MUTED);
        if let Some(error) = &self.error {
            p.column(15., 363., 168., 14., error, [255, 171, 145]);
        } else if self.replace {
            p.text(
                15.,
                168.,
                14.,
                "Type to replace, or use arrows to edit.",
                MUTED,
            );
        }
        p.text(15., 211., 16., "Apply  Enter", LINK);
        p.text(228., 211., 16., "Cancel  Esc", MUTED);
    }

    fn type_text(&mut self, code: KeyCode, text: Option<&str>, mods: ModifiersState) {
        const LIMIT: usize = 192;
        if mods.control_key() || mods.super_key() {
            if code == KeyCode::KeyA {
                self.replace = true;
            }
            return;
        }
        match code {
            KeyCode::Home => {
                self.caret = 0;
                self.replace = false;
            }
            KeyCode::End => {
                self.caret = self.input.len();
                self.replace = false;
            }
            KeyCode::ArrowLeft | KeyCode::ArrowRight => {
                self.caret = match (self.replace, code == KeyCode::ArrowRight) {
                    (true, false) => 0,
                    (true, true) => self.input.len(),
                    (false, false) => self.caret.saturating_sub(1),
                    (false, true) => (self.caret + 1).min(self.input.len()),
                };
                self.replace = false;
            }
            KeyCode::Backspace | KeyCode::Delete => {
                if self.replace {
                    self.input.clear();
                    self.caret = 0;
                    self.replace = false;
                } else if code == KeyCode::Backspace && self.caret > 0 {
                    self.caret -= 1;
                    self.input.remove(self.caret);
                } else if code == KeyCode::Delete && self.caret < self.input.len() {
                    self.input.remove(self.caret);
                }
                self.error = None;
            }
            _ => {
                let Some(text) = text else { return };
                for c in text
                    .chars()
                    .filter(|ch| ch.is_ascii_graphic() || *ch == ' ')
                {
                    if self.replace {
                        self.input.clear();
                        self.caret = 0;
                        self.replace = false;
                    }
                    if self.input.len() >= LIMIT {
                        break;
                    }
                    self.input.insert(self.caret, c);
                    self.caret += 1;
                }
                self.error = None;
            }
        }
    }

    fn change(&self, scene: &Scene) -> Result<Option<Change>> {
        anyhow::ensure!(
            self.layer == scene.stack().target(),
            "The edit layer changed. Cancel and reopen this field."
        );
        let current = self.field.value(scene, self.owner)?;
        anyhow::ensure!(
            current == self.original,
            "This field changed. Cancel and reopen it."
        );
        if self.input == current {
            return Ok(None);
        }
        let change = match self.field {
            Property::Component(f) => {
                f.change(scene.id_text(self.owner).unwrap().clone(), &self.input)?
            }
            Property::Pose(tool) => {
                let row = row_of(scene, self.owner).context("This entity was removed.")?;
                let world = scene.stage().placed(row);
                let desired = entered_pose(tool, &self.input, world)?;
                if world == desired {
                    return Ok(None);
                }
                return pose_change(scene, self.owner, tool, desired).map(Some);
            }
        };
        if let Change::Set {
            value: Some(value), ..
        } = &change
        {
            if value.get_ron() == current {
                return Ok(None);
            }
        }
        Ok(Some(change))
    }
}

impl Editor {
    pub fn cancel_field(&mut self) -> bool {
        let Some(b) = &mut self.browser else {
            return false;
        };
        let Some(draft) = b.draft.take() else {
            return false;
        };
        if matches!(draft.field, Property::Pose(_)) {
            self.browser = None;
        }
        self.picture = None;
        true
    }
    fn apply_field(&mut self, scene: &mut Scene) -> bool {
        let result = self
            .browser
            .as_ref()
            .and_then(|b| b.draft.as_ref())
            .unwrap()
            .change(scene)
            .and_then(|change| match change {
                Some(change) => {
                    self.apply_edit(scene, change)?;
                    let draft = self.browser.as_ref().unwrap().draft.as_ref().unwrap();
                    if draft
                        .field
                        .value(scene, draft.owner)
                        .is_ok_and(|v| v == draft.original)
                    {
                        self.status(Some("Edited layer. A stronger value is displayed.".into()));
                    }
                    Ok(true)
                }
                None => Ok(false),
            });
        match result {
            Ok(changed) => {
                self.cancel_field();
                self.refresh_browser(scene);
                changed
            }
            Err(error) => {
                self.browser.as_mut().unwrap().draft.as_mut().unwrap().error =
                    Some(error.to_string());
                self.picture = None;
                false
            }
        }
    }

    pub fn field_key(
        &mut self,
        scene: &mut Scene,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
    ) -> Option<bool> {
        let draft = self.browser.as_mut()?.draft.as_mut()?;
        match code {
            KeyCode::F11 => return None,
            KeyCode::Escape => {
                self.cancel_field();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => return Some(self.apply_field(scene)),
            _ => {
                draft.type_text(code, text, mods);
                self.picture = None;
            }
        }
        Some(false)
    }

    pub fn field_click(&mut self, scene: &mut Scene, shown: vk::Rect2D) -> Option<bool> {
        self.browser.as_ref()?.draft.as_ref()?;
        let p = self.picture.as_ref()?;
        let cursor = self.cursor?;
        let panel = p.rect(area(shown));
        if !panel.holds(cursor) {
            self.cancel_field();
            return Some(false);
        }
        let x = (cursor[0] - f64::from(panel.x)) / p.scale;
        let y = (cursor[1] - f64::from(panel.y)) / p.scale;
        if y >= 200. && x < 137. {
            return Some(self.apply_field(scene));
        }
        if y >= 200. && x >= 214. {
            self.cancel_field();
        }
        Some(false)
    }
}
