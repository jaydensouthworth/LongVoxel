//! Selection is an ordered set. The last ID drives the inspector, while
//! structural and spatial operations work on disjoint branch roots.
use super::*;
use std::collections::{HashMap, HashSet};
use voxel_scene::spatial::{Selection, SelectionFrustum};
use winit::keyboard::ModifiersState as Mods;

/// Keep the common single-selection case free of extra storage or queries.
#[derive(Default)]
pub(super) struct Group {
    ids: Vec<Id>,
    lookup: HashSet<Id>,
    pub anchor: Option<Id>,
    pub visual: bool,
    stamp: Option<(u64, usize, crate::animation::PoseStamp)>,
    pub bounds: Option<Bounds>,
    pub outlines: Vec<(Id, Bounds)>,
}

impl Group {
    pub fn contains(&self, id: Id) -> bool {
        self.lookup.contains(&id)
    }
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn ids(&self) -> &[Id] {
        &self.ids
    }
    pub fn multiple(&self) -> bool {
        !self.ids.is_empty()
    }
}

/// The press camera is fixed throughout the gesture. A drag from left to
/// right selects objects inside the box, the reverse includes crossings.
pub(super) struct Marquee {
    pub view: Rect,
    pub start: [f64; 2],
    pub camera: Camera,
    pub mods: Mods,
    scale: f64,
}

impl Marquee {
    pub fn region(&self, end: [f64; 2]) -> Option<([f64; 2], [f64; 2], Selection)> {
        let view = self.view;
        let local = |p: [f64; 2]| {
            [
                (p[0] - view.x as f64).clamp(0., view.w as f64),
                (p[1] - view.y as f64).clamp(0., view.h as f64),
            ]
        };
        let a = local(self.start);
        let b = local(end);
        let delta = (DVec2::from(b) - DVec2::from(a)).abs();
        if delta.min_element() < 1. || delta.max_element() < 4. * self.scale {
            return None;
        }
        let mode = if b[0] >= a[0] {
            Selection::Contained
        } else {
            Selection::Intersects
        };
        Some((a, b, mode))
    }
}

/// Use frozen physics poses, skinned mesh bounds and actual rendered
/// limbs, including moving formations. A root's authored pivot is not
/// evidence that its geometry lies inside the marquee.
fn visit_live(live: &Live, mut visit: impl FnMut(Id, Bounds)) {
    live.animation.visit_parts(&mut visit);
    if let Some((frame, _)) = live.editor_body_frame() {
        for (i, body) in frame.bodies.iter().enumerate() {
            if let Some((b, _)) = live.editor_body_at(body.id, &mut Some(i)) {
                visit(Id(body.scene), b);
            }
        }
    }
}

fn in_volume(
    scene: &Scene,
    live: Option<&Live>,
    volume: &SelectionFrustum,
    mode: Selection,
) -> Result<Vec<Id>> {
    let stage = scene.stage();
    let mut ids = Vec::new();
    scene.spatial()?.in_frustum(volume, mode, &mut ids);
    ids.retain(|&id| {
        scene
            .row_of(id)
            .is_some_and(|r| stage.entities()[r].parts.get("Placed").is_some())
    });
    if let Some(live) = live {
        let mut moving = HashMap::new();
        visit_live(live, |id, b| {
            let hit = volume.matches(b, mode);
            moving
                .entry(id)
                .and_modify(|v| match mode {
                    Selection::Contained => *v &= hit,
                    Selection::Intersects => *v |= hit,
                })
                .or_insert(hit);
        });
        ids.extend(moving.into_iter().filter_map(|(id, hit)| hit.then_some(id)));
    }
    // A dragged box picks complete linked instances. Single-click and the
    // hierarchy still allow intentional edits to one inherited member.
    let mut rows = ids
        .into_iter()
        .filter_map(|id| scene.row_of(id))
        .filter(|&r| stage.in_use(r))
        .map(|r| {
            stage
                .template_member(r)
                .and_then(|m| stage.row(&m.instance.0))
                .unwrap_or(r)
        })
        .collect::<Vec<_>>();
    rows.sort_unstable();
    rows.dedup();
    Ok(rows.into_iter().map(|r| stage.id(r)).collect())
}

impl Editor {
    pub(super) fn selection_ids(&self) -> Vec<Id> {
        if self.group.multiple() {
            self.group.ids.clone()
        } else {
            self.selected_id().into_iter().collect()
        }
    }

    pub(super) fn select_ids(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        mut ids: Vec<Id>,
    ) -> Result<()> {
        let mut lookup = HashSet::with_capacity(ids.len());
        ids.retain(|&id| scene.row_of(id).is_some() && lookup.insert(id));
        if let Some(row) = ids.last().and_then(|&id| scene.row_of(id)) {
            self.select_row(scene, live, row)?;
        } else {
            self.close_browser();
            self.selected = None;
            self.group = Group::default();
        }
        if ids.len() > 1 {
            self.group.lookup = lookup;
            self.group.ids = ids;
            self.update_group(scene, live)?;
        }
        self.picture = None;
        self.invalidate_handles();
        Ok(())
    }

    /// Only rebuild the outlines when the scene or a live pose changed.
    /// Descendants of selected roots are visited just once.
    pub(super) fn update_group(&mut self, scene: &Scene, live: Option<&Live>) -> Result<()> {
        if !self.group.multiple() {
            return Ok(());
        }
        let stamp = (
            scene.inspection_revision(),
            live.map_or(0, Live::editor_snapshot_id),
            live.map_or_else(Default::default, |l| l.animation.editor_pose()),
        );
        if self.group.stamp == Some(stamp) {
            return Ok(());
        }
        if self.group.ids.iter().any(|&id| scene.row_of(id).is_none()) {
            return self.select_ids(scene, live, self.selection_ids());
        }
        let stage = scene.stage();
        let mut posed: Option<HashMap<Id, Bounds>> = None;
        let mut outlines = Vec::new();
        let mut combined: Option<Bounds> = None;
        let mut stack = Vec::new();
        for root in scene.selection_roots(&self.group.ids)? {
            let row = scene.row_of(root).unwrap();
            stack.push(row);
            let mut branch: Option<Bounds> = None;
            while let Some(r) = stack.pop() {
                if !stage.in_use(r) {
                    continue;
                }
                let id = stage.id(r);
                let parts = &stage.entities()[r].parts;
                let b = if parts.get("Placed").is_some() {
                    scene.placed_bounds(id)?
                } else if ["MeshActor", "Animated", "Body", "Formation"]
                    .iter()
                    .any(|name| parts.get(name).is_some())
                {
                    let pose = posed.get_or_insert_with(|| {
                        let mut pose = HashMap::<Id, Bounds>::new();
                        if let Some(l) = live {
                            visit_live(l, |id, b| {
                                pose.entry(id).and_modify(|v| *v = v.with(b)).or_insert(b);
                            });
                        }
                        pose
                    });
                    pose.get(&id).copied()
                } else {
                    None
                };
                if let Some(b) = b {
                    branch = Some(branch.map_or(b, |v| v.with(b)));
                }
                stack.extend_from_slice(stage.child_rows(Some(r)));
            }
            let b = branch.unwrap_or_else(|| Bounds::about(stage.placed(row).at, 0.1, 0.1, 0.1));
            combined = Some(combined.map_or(b, |v| v.with(b)));
            // Keep overlay vertex traffic bounded for scenes with 100k props.
            if outlines.len() < 256 {
                outlines.push((root, b));
            }
        }
        if outlines.len() < self.group.ids.len() && outlines.len() == 256 {
            outlines.clear();
        }
        self.group.outlines = outlines;
        self.group.bounds = combined;
        self.group.stamp = Some(stamp);
        Ok(())
    }

    pub(super) fn combine_selection(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        hits: Vec<Id>,
        mods: Mods,
    ) -> Result<()> {
        if !mods.intersects(Mods::SHIFT | Mods::CONTROL) {
            return self.select_ids(scene, live, hits);
        }
        let mut ids = self.selection_ids();
        let previous: HashSet<Id> = ids.iter().copied().collect();
        if mods.control_key() {
            let toggled: HashSet<Id> = hits.iter().copied().collect();
            ids.retain(|id| !toggled.contains(id));
        }
        ids.extend(hits.into_iter().filter(|id| !previous.contains(id)));
        self.select_ids(scene, live, ids)
    }

    pub(in crate::viewer) fn press_selection(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        cam: &Camera,
        shown: vk::Rect2D,
        mods: Mods,
    ) -> Result<()> {
        if !self.docked() {
            return self.click(scene, live, cam, shown);
        }
        let view = area(shown);
        let Some(start) = self.cursor.filter(|&p| view.holds(p)) else {
            return Ok(());
        };
        if !mods.shift_key() && self.start_drag(scene, live, cam, shown, start)? {
            return Ok(());
        }
        self.marquee = Some(Marquee {
            view,
            start,
            camera: *cam,
            mods,
            scale: self.picture.as_ref().map_or(1., |p| p.scale),
        });
        Ok(())
    }

    pub(in crate::viewer) fn release_selection(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
    ) -> Result<()> {
        let Some(g) = self.marquee.take() else {
            return Ok(());
        };
        let Some(end) = self.cursor else {
            return Ok(());
        };
        let hits = if let Some((a, b, mode)) = g.region(end) {
            let frustum =
                SelectionFrustum::new(&g.camera, [g.view.w, g.view.h], a, b, 0.01, SELECT_M)?;
            in_volume(scene, live, &frustum, mode)?
        } else {
            self.picked(scene, live, &g.camera, g.view, g.start)?
                .map(|s| s.id)
                .into_iter()
                .collect()
        };
        self.close_world();
        self.combine_selection(scene, live, hits, g.mods)
    }
}
