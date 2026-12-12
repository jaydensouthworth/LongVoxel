//! Prepare a disjoint set of subtrees. All fallible work, including
//! revoxelisation and light validation, precedes the first live mutation.
use super::*;
use crate::{hand::Delta, Off};
use voxel_engine::local_light::PointLight;

#[derive(Clone, Copy)]
pub(super) struct Updated {
    pub(super) row: usize,
    pub(super) pose: WorldTransform,
    pub(super) active: bool,
}

pub(super) struct Motion {
    pub(super) members: Vec<Updated>,
    lights: Vec<(Id, Option<PointLight>)>,
    placements: Option<Delta>,
}

impl Scene {
    pub(super) fn prepare_motion(
        &self,
        mut members: Vec<Updated>,
        adding: bool,
        roots: Option<&HashSet<usize>>,
    ) -> Result<Option<Motion>> {
        let stage = &self.stage;
        let mut lights = Vec::new();
        let mut next = 0;
        while next < members.len() {
            let item = members[next];
            next += 1;
            let r = item.row;
            let id = stage.id(r);
            let old = &stage.entities[r];
            if !self.indexed_record(old) || stage.referenced_entities.contains(&id) {
                return Ok(None);
            }
            if (item.active != stage.in_use[r] || item.pose != stage.placed[r])
                && old.parts.get(Light::NAME).is_some()
            {
                let value = item
                    .active
                    .then(|| {
                        self.typed::<Light>(id)
                            .expect("indexed light")
                            .checked_at(item.pose.at, &old.id.0)
                    })
                    .transpose()?;
                lights.push((id, value));
            }
            for &child in stage.child_rows(Some(r)) {
                // A manually constructed group can contain both an
                // ancestor and a local edit on its child. Recompose it.
                if roots.is_some_and(|rows| rows.contains(&child)) {
                    return Ok(None);
                }
                let transform = self.typed::<Transform>(stage.id(child));
                let pose = WorldTransform::of(
                    Some(&item.pose),
                    transform.as_deref().unwrap_or(&Transform::default()),
                );
                members.push(Updated {
                    row: child,
                    pose,
                    active: item.active && !stage.entities[child].off,
                });
            }
        }
        let placements = self.placements_at(
            adding,
            members.iter().filter_map(|item| {
                let r = item.row;
                (item.active != stage.in_use[r] || item.pose != stage.placed[r]).then_some((
                    r,
                    item.pose,
                    item.active || stage.in_use[r],
                ))
            }),
        )?;
        Ok(Some(Motion {
            members,
            lights,
            placements,
        }))
    }

    pub(super) fn publish_motion(&mut self, motion: Motion, toggle: Option<bool>) {
        let Motion {
            members,
            lights,
            placements,
        } = motion;
        for &Updated { row, pose, active } in &members {
            let e = self
                .entities
                .by_id(self.stage.id(row))
                .expect("existing member");
            if self.stage.in_use[row] != active {
                self.stage.in_use[row] = active;
                if active {
                    self.entities.remove::<Off>(e);
                } else {
                    self.entities.insert(e, Off);
                }
            }
            self.stage.placed[row] = pose;
            self.entities.insert(e, pose);
        }
        if let Some(enabling) = toggle {
            self.splice_lights(enabling, lights);
            self.publish_list_delta(placements);
        } else {
            self.move_lights(lights);
            if let Some(delta) = placements {
                if let Some(plan) = delta.plan {
                    self.publish_placements(plan);
                }
                self.touched.insert(Cost::Boxes);
            }
        }
        self.refresh_spatial(members.iter().map(|m| m.row));
    }
}
