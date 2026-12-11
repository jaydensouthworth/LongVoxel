//! Numeric light fields edit a draft. Commit one field into the current authoring
//! target so stronger/weaker opinions and the normal undo stack still apply.
use super::*;
use voxel_scene::{file::raw_of, Change};

#[derive(Clone, Copy)]
enum Field {
    Color,
    Intensity,
    Radius,
}

impl Field {
    fn from_key(key: &str) -> Option<Self> {
        match key {
            "color" => Some(Self::Color),
            "intensity" => Some(Self::Intensity),
            "radius_m" => Some(Self::Radius),
            _ => None,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Intensity => "intensity",
            Self::Radius => "radius_m",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Color => "Colour",
            Self::Intensity => "Intensity",
            Self::Radius => "Radius (m)",
        }
    }
    fn help(self) -> &'static str {
        match self {
            Self::Color => "Three linear RGB values or an sRGB #RRGGBB colour",
            Self::Intensity => "Linear intensity at one metre. Zero turns the light off.",
            Self::Radius => "Distance in metres at which the light fades out.",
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
            Self::Intensity => raw_of(&parse(text)?)?,
            Self::Radius => {
                let r = parse(text)?;
                anyhow::ensure!(r > 0., "Radius must be greater than zero metres.");
                raw_of(&r)?
            }
        };
        Ok(Change::Set {
            target: Target::Entity(owner),
            kind: "Light".into(),
            field: self.key().into(),
            value: Some(value),
        })
    }
}

pub(super) struct Draft {
    owner: Id,
    layer: usize,
    file: String,
    field: Field,
    original: String,
    input: String,
    caret: usize,
    replace: bool,
    error: Option<String>,
}

impl Draft {
    pub(super) fn open(scene: &Scene, owner: Id, field: &str) -> Option<Self> {
        let id = scene.id_text(owner)?;
        let fields = scene.get(&Target::Entity(id.clone()), "Light")?;
        let value = fields.get(field)?.get_ron();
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
            field: Field::from_key(field)?,
            original: value.to_owned(),
            input: value.to_owned(),
            caret: value.len(),
            replace: true,
            error: None,
        })
    }
    pub(super) fn draw(&self, p: &mut Panel, name: &str) {
        p.text(15., 8., 17., "Edit light", ACCENT);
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
        let value = if self.replace {
            self.input.clone()
        } else {
            let (head, tail) = self.input.split_at(self.caret);
            format!("{head}|{tail}")
        };
        p.column(
            15.,
            362.,
            110.,
            20.,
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
        let id = scene
            .id_text(self.owner)
            .context("This entity was removed.")?;
        let fields = scene
            .get(&Target::Entity(id.clone()), "Light")
            .context("This light was removed.")?;
        let current = fields
            .get(self.field.key())
            .context("This field was removed.")?
            .get_ron();
        anyhow::ensure!(
            current == self.original,
            "This field changed. Cancel and reopen it."
        );
        let change = self.field.change(id.clone(), &self.input)?;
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
    pub fn cancel_light_field(&mut self) -> bool {
        let Some(b) = &mut self.browser else {
            return false;
        };
        if b.light.take().is_none() {
            return false;
        }
        self.picture = None;
        true
    }
    fn apply_light_field(&mut self, scene: &mut Scene) -> bool {
        let result = self
            .browser
            .as_ref()
            .and_then(|b| b.light.as_ref())
            .unwrap()
            .change(scene)
            .and_then(|change| match change {
                Some(change) => {
                    self.apply_edit(scene, change)?;
                    let draft = self.browser.as_ref().unwrap().light.as_ref().unwrap();
                    if let Some(id) = scene.id_text(draft.owner) {
                        let composed = scene.get(&Target::Entity(id.clone()), "Light");
                        if composed
                            .as_ref()
                            .and_then(|f| f.get(draft.field.key()))
                            .is_some_and(|v| v.get_ron() == draft.original)
                        {
                            self.status(Some(
                                "Edited layer. A stronger value is displayed.".into(),
                            ));
                        }
                    }
                    Ok(true)
                }
                None => Ok(false),
            });
        match result {
            Ok(changed) => {
                self.cancel_light_field();
                self.refresh_browser(scene);
                changed
            }
            Err(error) => {
                self.browser.as_mut().unwrap().light.as_mut().unwrap().error =
                    Some(error.to_string());
                self.picture = None;
                false
            }
        }
    }

    pub fn light_key(
        &mut self,
        scene: &mut Scene,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
    ) -> Option<bool> {
        let draft = self.browser.as_mut()?.light.as_mut()?;
        match code {
            KeyCode::F11 => return None,
            KeyCode::Escape => {
                self.cancel_light_field();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => return Some(self.apply_light_field(scene)),
            _ => {
                draft.type_text(code, text, mods);
                self.picture = None;
            }
        }
        Some(false)
    }

    pub fn light_click(&mut self, scene: &mut Scene, shown: vk::Rect2D) -> Option<bool> {
        self.browser.as_ref()?.light.as_ref()?;
        let p = self.picture.as_ref()?;
        let cursor = self.cursor?;
        let panel = p.rect(area(shown));
        if !panel.holds(cursor) {
            self.cancel_light_field();
            return Some(false);
        }
        let x = (cursor[0] - f64::from(panel.x)) / p.scale;
        let y = (cursor[1] - f64::from(panel.y)) / p.scale;
        if y >= 200. && x < 137. {
            return Some(self.apply_light_field(scene));
        }
        if y >= 200. && x >= 214. {
            self.cancel_light_field();
        }
        Some(false)
    }
}
