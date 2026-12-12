//! Turn one gesture or text entry into one undoable scene command.
use super::*;
use anyhow::bail;
use glam::{EulerRot, Quat};
use voxel_scene::{
    animation::{Key, Marker},
    kinds::Rot,
    Change,
};

impl Field {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cursor => "seek (s)",
            Self::Duration => "duration (s)",
            Self::Copy => "duplicate as",
            Self::Marker => "new event",
            Self::Rename => "rename event",
            Self::Key => "key xyz (m)  xyz (deg)",
            Self::PointTime => "move to (s)",
        }
    }
}

// Round for display only. Editing one component must not quantize the
// other channels or change a Yaw binding into an equivalent quaternion.
fn key_components(k: Key) -> [f64; 6] {
    let [x, y, z] = k.offset;
    let (rx, ry, rz) = k.rot.quat().to_euler(EulerRot::XYZ);
    let show = |v: f64| {
        let n = (v * 1_000_000.).round() / 1_000_000.;
        if !n.is_finite() {
            v
        } else if n == 0. {
            0.
        } else {
            n
        }
    };
    [
        x,
        y,
        z,
        rx.to_degrees() as f64,
        ry.to_degrees() as f64,
        rz.to_degrees() as f64,
    ]
    .map(show)
}

fn key_text(k: Key) -> String {
    let [x, y, z, rx, ry, rz] = key_components(k);
    format!("{x} {y} {z}  {rx} {ry} {rz}")
}

fn key_value(mut original: Key, text: &str) -> Result<Key> {
    let values = text
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        values.len() == 6,
        "Enter six values for XYZ offset in metres and XYZ rotation in degrees"
    );
    ensure!(
        values.iter().all(|v| v.is_finite()),
        "Expected finite values"
    );
    let displayed = key_components(original);
    for i in 0..3 {
        if values[i] != displayed[i] {
            original.offset[i] = values[i];
        }
    }
    if values[3..] != displayed[3..] {
        let angle = |i: usize| (values[i] % 360.).to_radians() as f32;
        let q = Quat::from_euler(EulerRot::XYZ, angle(3), angle(4), angle(5));
        original.rot = Rot::Quat(q.x, q.y, q.z, q.w);
    }
    Ok(original)
}

impl Panel {
    fn track(&self) -> Result<usize> {
        ensure!(
            self.clip.kind == ActorKind::Voxel,
            "GLB tracks are read-only. Edit the event row or reimport the mesh"
        );
        self.row.checked_sub(1).context("Choose a bone track first")
    }

    pub(super) fn event(&self) -> Result<&str> {
        ensure!(self.clip.name == self.clip.assigned, "Assign the clip first with Enter");
        ensure!(self.row == 0, "Select an event in the first row");
        Ok(&self.clip.markers[self.point()?].name)
    }

    fn point(&self) -> Result<usize> {
        self.point
            .context("Select an event or key first. Use H or L to jump")
    }

    pub(in super::super) fn prompt(&mut self, field: Field) -> Result<Input> {
        self.pause();
        let text = match field {
            Field::Duration | Field::Copy => {
                ensure!(
                    self.clip.kind == ActorKind::Voxel,
                    "GLB clips are defined by the source file"
                );
                if field == Field::Copy {
                    format!("{}-copy", self.clip.name)
                } else {
                    self.clip.seconds.to_string()
                }
            }
            Field::Cursor => self.time.to_string(),
            Field::Marker => String::new(),
            Field::Rename => {
                ensure!(self.row == 0, "Choose the event row");
                self.clip.markers[self.point()?].name.clone()
            }
            Field::PointTime => {
                if self.row > 0 {
                    self.track()?;
                }
                self.at(self.point()?).to_string()
            }
            Field::Key => key_text(self.clip.key_at(self.track()?, self.time)?),
        };
        let mut input = Input::new(Prompt::Timeline(field), text, true);
        input.target = Some((self.clip.entity, self.clip.revision(), self.row));
        Ok(input)
    }

    pub(super) fn remove(&self, scene: &Scene) -> Result<Change> {
        let i = self.point()?;
        if self.row > 0 {
            return self.clip.set_key(scene, self.track()?, Some(i), None);
        }
        let mut events = self.clip.markers.clone();
        events.remove(i);
        self.clip.set_markers(scene, events)
    }

    fn retime_point(&self, scene: &Scene, i: usize, t: f64) -> Result<Change> {
        ensure!(
            (0.0..=self.clip.seconds).contains(&t),
            "Time outside the clip"
        );
        if self.row > 0 {
            let track = self.track()?;
            let key = self.clip.key_at(track, self.at(i))?;
            self.clip
                .set_key(scene, track, Some(i), Some(Key { t, ..key }))
        } else {
            let mut events = self.clip.markers.clone();
            events[i].t = t;
            events.sort_by(|a, b| a.t.total_cmp(&b.t));
            self.clip.set_markers(scene, events)
        }
    }

    fn parse(&mut self, scene: &Scene, field: Field, text: &str) -> Result<Option<Change>> {
        let text = text.trim();
        let change = match field {
            Field::Cursor => {
                let t = text.parse::<f64>()?;
                ensure!(
                    (0.0..=self.clip.seconds).contains(&t),
                    "Time outside the clip"
                );
                self.seek(t);
                return Ok(None);
            }
            Field::PointTime => self.retime_point(scene, self.point()?, text.parse()?)?,
            Field::Duration => self.clip.retime(scene, text.parse()?, self.clip.looping)?,
            Field::Copy => self.clip.duplicate(scene, text)?,
            Field::Marker | Field::Rename => {
                let mut events = self.clip.markers.clone();
                ensure!(
                    !text.is_empty() && !text.chars().any(char::is_control),
                    "Invalid marker name"
                );
                if field == Field::Marker {
                    let i = events.partition_point(|m| m.t <= self.time);
                    events.insert(
                        i,
                        Marker {
                            t: self.time,
                            name: text.into(),
                        },
                    );
                } else {
                    ensure!(self.row == 0, "Choose the event row");
                    events[self.point()?].name = text.into();
                }
                self.clip.set_markers(scene, events)?
            }
            Field::Key => {
                let track = self.track()?;
                let original = self.clip.key_at(track, self.time)?;
                let value = key_value(original, text)?;
                if self.point.is_some() && value == original {
                    return Ok(None);
                }
                self.clip.set_key(scene, track, self.point, Some(value))?
            }
        };
        Ok(Some(change))
    }
}

impl Editor {
    pub(in super::super) fn timeline_edit(
        &mut self,
        scene: &mut Scene,
        field: Field,
        input: &Input,
    ) -> Result<Request> {
        let selected = self.selected_id();
        let panel = self
            .studio
            .state
            .timeline
            .as_mut()
            .context("Timeline closed")?;
        ensure!(
            panel.clip.current(scene)
                && selected == Some(panel.clip.entity)
                && input.target
                    == Some((panel.clip.entity, scene.inspection_revision(), panel.row)),
            "Animation changed. Esc to discard"
        );
        if input.line.text == input.original
            && !(field == Field::Key && panel.point.is_none())
            && !matches!(field, Field::Copy | Field::Marker)
        {
            self.status(None);
            return Ok(Request::Handled);
        }
        let Some(change) = panel.parse(scene, field, &input.line.text)? else {
            self.status(None);
            return Ok(Request::Handled);
        };
        self.apply_edit(scene, change)?;
        if let Some(panel) = &mut self.studio.state.timeline {
            match field {
                Field::Marker => panel.row = 0,
                Field::PointTime => panel.seek(input.line.text.trim().parse()?),
                _ => {}
            }
        }
        Ok(Request::Changed)
    }

    pub(in super::super) fn timeline_command(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        head: &str,
        arg: &str,
    ) -> Result<Request> {
        if self.studio.state.timeline.is_none() {
            self.open_timeline(scene, live, "")?;
        }
        self.focus_dock(Focus::Assets);
        let panel = self
            .studio
            .state
            .timeline
            .as_mut()
            .context("Select an actor")?;
        panel.refresh(scene, live.map(|l| &l.animation.meshes))?;
        if head == "cue" {
            use voxel_scene::{
                audio::{AudioEmitter, Playback},
                file::Record, kinds::Transform, IdText, import::MediaKind,
            };
            panel.pause();
            let event = panel.event()?.to_owned();
            if arg.is_empty() {
                self.prompt(Prompt::Command, "cue ")?;
                return Ok(Request::Handled);
            }
            let file = scene.media_file(MediaKind::Sound, arg)?;
            ensure!(file.is_file(), "Missing sound file {}", file.display());
            let id = IdText::mint();
            let mut emitter = Record::new(&id.0, &format!("{arg} @ {event}"))
                .with(&Transform::default())?
                .with(&AudioEmitter {
                    sound: arg.into(),
                    playback: Playback::OnMarker(event.clone()),
                    ..Default::default()
                })?;
            emitter.parent = Some(scene.id_text(panel.clip.entity).cloned().context("Actor no longer present")?);
            self.apply_edit(scene, Change::Add(emitter))?;
            self.status(Some(format!("Bound {arg} to {event}")));
            return Ok(Request::Changed);
        }
        let field = match head {
            "marker" => Field::Marker,
            "key" => Field::Key,
            "duration" => Field::Duration,
            "copyclip" => Field::Copy,
            "time" => Field::Cursor,
            _ => bail!("Unknown timeline command"),
        };
        if arg.is_empty() {
            self.prompt(Prompt::Timeline(field), "")?;
            return Ok(Request::Handled);
        }
        let mut input = panel.prompt(field)?;
        input.line.text = arg.into();
        self.timeline_edit(scene, field, &input)
    }

    pub(in super::super) fn release_timeline(&mut self, scene: &mut Scene) -> Result<bool> {
        let selected = self.selected_id();
        let panel = self
            .studio
            .state
            .timeline
            .as_mut()
            .context("Timeline closed")?;
        let Some(drag) = panel.drag.take() else {
            return Ok(false);
        };
        self.studio.state.repaint |= super::DOCK;
        let Some(i) = drag.point else {
            return Ok(false);
        };
        let t = panel.time;
        if !drag.moving || t == drag.start_t {
            return Ok(false);
        }
        panel.seek(drag.start_t);
        ensure!(
            selected == Some(panel.clip.entity),
            "Animation target changed"
        );
        let change = panel.retime_point(scene, i, t)?;
        self.apply_edit(scene, change)?;
        if let Some(panel) = self.studio.state.timeline.as_mut() {
            panel.seek(t);
        }
        self.studio.state.dirty = true;
        Ok(true)
    }
}
