//! Scrollbars for virtual lists. Rows are in document order, pointer input
//! in physical pixels and the rail in dock-local logical pixels.
use super::{draw::*, Action, State};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pane {
    Tree,
    Inspector,
    World,
    Assets,
    Folders,
    Library,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Track {
    pane: Pane,
    top: usize,
    height: usize,
    first: usize,
    last: usize,
    thumb: usize,
}

impl Track {
    fn travel(self) -> f64 {
        (self.height - self.thumb) as f64
    }

    fn thumb_at(self) -> f64 {
        self.travel() * self.first as f64 / self.last as f64
    }

    fn grab(self, y: f64) -> Drag {
        let on = y - self.thumb_at();
        let anchor = if (0.0..=self.thumb as f64).contains(&on) {
            on
        } else {
            self.thumb as f64 * 0.5
        };
        Drag {
            track: self,
            anchor,
            offset: self.first,
        }
    }
}

pub(super) struct Drag {
    track: Track,
    anchor: f64,
    offset: usize,
}

impl Drag {
    fn change(&mut self, y: f64) -> isize {
        let ratio = ((y - self.anchor) / self.track.travel()).clamp(0., 1.);
        let target = (self.track.last as f64 * ratio).round() as usize;
        let old = std::mem::replace(&mut self.offset, target);
        target as isize - old as isize
    }
}

impl State {
    fn track_y(&self, track: Track, y: f64) -> f64 {
        let rect = match track.pane {
            Pane::Tree => self.layout.tree,
            Pane::Assets | Pane::Folders | Pane::Library => self.layout.assets,
            Pane::World | Pane::Inspector => self.layout.inspector,
        };
        (y - f64::from(rect.y)) / self.layout.scale - track.top as f64
    }

    pub(super) fn grab_scroll(&mut self, track: Track, y: f64) {
        self.scroll_drag = Some(track.grab(self.track_y(track, y)));
        self.drag_scroll(y);
    }

    pub(super) fn drag_scroll(&mut self, y: f64) -> bool {
        let Some(track) = self.scroll_drag.as_ref().map(|d| d.track) else {
            return false;
        };
        let local = self.track_y(track, y);
        let lines = self.scroll_drag.as_mut().unwrap().change(local);
        if lines != 0 {
            match track.pane {
                Pane::Tree => self.tree.scroll(lines),
                Pane::Assets => self.gallery.scroll(lines),
                Pane::Folders => self.library.scroll(true, lines),
                Pane::Library => self.library.scroll(false, lines),
                Pane::World => {
                    if let Some(world) = self.world.as_mut() {
                        world.scroll(lines);
                    }
                }
                Pane::Inspector => self.inspector.scroll(lines),
            }
            self.dirty = true;
        }
        true
    }
}

impl Ui<'_> {
    pub(super) fn rail(
        &mut self,
        pane: Pane,
        top: f32,
        h: f32,
        offset: usize,
        total: usize,
        visible: usize,
    ) {
        self.rail_at(pane, self.w, top, h, offset, total, visible);
    }

    pub(super) fn rail_at(
        &mut self,
        pane: Pane,
        right: f32,
        top: f32,
        h: f32,
        offset: usize,
        total: usize,
        visible: usize,
    ) {
        if h <= 23. || visible == 0 || total <= visible {
            return;
        }
        let last = total - visible;
        let track = Track {
            pane,
            top: top.round() as usize,
            height: h.round() as usize,
            first: offset.min(last),
            last,
            thumb: (h * visible as f32 / total as f32)
                .round()
                .clamp(18., h.round() - 1.) as usize,
        };
        // Leave the outer four pixels for the neighboring dock divider.
        let hot = self.target(right - 14., top, 10., h, Action::Scroll(track));
        let y = top + track.thumb_at() as f32;
        self.box_at(right - 11., top, 5., h, BASE);
        self.box_at(
            right - 11.,
            y,
            5.,
            track.thumb as f32,
            if hot { ACCENT } else { DIM },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grab_stays_put_and_drag_reaches_both_ends_on_long_lists() {
        let rail = Track {
            pane: Pane::Assets,
            top: 48,
            height: 202,
            first: 1243,
            last: 19996,
            thumb: 18,
        };
        let y = rail.thumb_at() + 15.;
        let mut drag = rail.grab(y);
        assert_eq!(drag.change(y), 0);
        assert_eq!(drag.change(990.), 19996 - 1243);
        assert_eq!(drag.change(350.), 0);
        assert_eq!(drag.change(-50.), -19996);
        let mut clicked = rail.grab(101.);
        assert_eq!(clicked.change(101.), 9998 - 1243);
    }
}
