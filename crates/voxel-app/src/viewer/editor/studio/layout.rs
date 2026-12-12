//! Keep viewport, input and drawing on the same integer pixel boundaries.
//! User preferences are in logical pixels so moving between screens preserves them.
use super::{Focus, Rect};
use ash::vk;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Sizes {
    pub tree: Option<f64>,
    pub inspector: Option<f64>,
    pub assets: Option<f64>,
    pub solo: bool,
    pub wide: bool,
    pub wide_height: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Split {
    Tree,
    Inspector,
    Assets,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(super) struct Layout {
    pub scale: f64,
    pub size: [u32; 2],
    pub title: Rect,
    pub tree: Rect,
    pub inspector: Rect,
    pub tools: Rect,
    pub viewport: Rect,
    pub assets: Rect,
    pub status: Rect,
}

impl Layout {
    pub fn new(size: [u32; 2], dpi: f64, sizes: Sizes, focus: Focus) -> Self {
        let [w, h] = size.map(|s| s.max(1));
        let scale = dpi
            .clamp(0.65, super::super::MAX_SCALE)
            .min((w as f64 / 1240.).min(h as f64 / 670.).max(0.78));
        let px = |d: f64| (d * scale).round().max(0.) as u32;
        let width = w as f64 / scale;
        let height = h as f64 / scale;
        let title = px(48.).min(h / 5);
        let status = px(27.).min(h / 7);
        let tools = px(40.).min(h / 6);
        let room = h - title - status - tools;

        let narrow = width < 1050.;
        let left = if sizes.solo || (narrow && focus != Focus::Tree) {
            0
        } else {
            px(sizes
                .tree
                .unwrap_or((width * 0.16).clamp(232., 332.))
                .clamp(202., width.mul_add(0.35, 0.).max(202.)))
            .min(w.saturating_sub(1) * 2 / 5)
        };
        let right = if sizes.solo
            || (narrow && (focus == Focus::Tree || (width < 800. && focus != Focus::Inspector)))
        {
            0
        } else {
            px(sizes
                .inspector
                .unwrap_or((width * 0.195).clamp(294., 410.))
                .clamp(270., (width * 0.42).max(270.)))
            .min((w - left).saturating_sub(1) / 2)
        };
        let wide = sizes.wide && !sizes.solo;
        let bottom = if sizes.solo || (height < 525. && focus != Focus::Assets) {
            0
        } else if wide {
            // Widen the lower workspace without covering the scene or the
            // side panes. Preserve its saved height independently.
            let wanted = sizes.wide_height.unwrap_or(height * 0.52);
            px(wanted.clamp(172., (height * 0.62).max(172.))).min(room.saturating_sub(1) * 2 / 3)
        } else {
            let default = (height * 0.235).clamp(172., 335.);
            px(sizes
                .assets
                .unwrap_or(default)
                .clamp(135., (height * 0.55).max(135.)))
            .min(room.saturating_sub(1) * 2 / 3)
        };

        let center = w - left - right;
        let sides = h - title - status - if wide { bottom } else { 0 };
        let rect = |x, y, w, h| Rect {
            x: x as i32,
            y: y as i32,
            w,
            h,
        };
        Self {
            scale,
            size,
            title: rect(0, 0, w, title),
            tree: rect(0, title, left, sides),
            inspector: rect(w - right, title, right, sides),
            tools: rect(left, title, center, tools),
            viewport: rect(left, title + tools, center, room - bottom),
            assets: rect(
                if wide { 0 } else { left },
                h - bottom - status,
                if wide { w } else { center },
                bottom,
            ),
            status: rect(0, h - status, w, status),
        }
    }

    pub fn displayed(&self) -> vk::Rect2D {
        let v = self.viewport;
        vk::Rect2D {
            offset: vk::Offset2D { x: v.x, y: v.y },
            extent: vk::Extent2D {
                width: v.w,
                height: v.h,
            },
        }
    }

    pub fn divider(self, [x, y]: [f64; 2]) -> Option<Split> {
        let band = 4. * self.scale;
        let at = |a: f64, b: i32| (a - f64::from(b)).abs() < band;
        if y < self.title.end().1 as f64 || y >= self.status.y as f64 {
            return None;
        }
        if self.assets.h > 0
            && x >= self.assets.x as f64
            && x < self.assets.end().0 as f64
            && at(y, self.assets.y)
        {
            Some(Split::Assets)
        } else if self.tree.w > 0 && y < self.tree.end().1 as f64 && at(x, self.viewport.x) {
            Some(Split::Tree)
        } else if self.inspector.w > 0
            && y < self.inspector.end().1 as f64
            && at(x, self.inspector.x)
        {
            Some(Split::Inspector)
        } else {
            None
        }
    }

    pub fn resize(self, sizes: &mut Sizes, side: Split, [x, y]: [f64; 2]) {
        match side {
            Split::Tree => sizes.tree = Some(x / self.scale),
            Split::Inspector => sizes.inspector = Some((self.size[0] as f64 - x) / self.scale),
            Split::Assets if sizes.wide => {
                sizes.wide_height = Some((self.status.y as f64 - y) / self.scale)
            }
            Split::Assets => sizes.assets = Some((self.status.y as f64 - y) / self.scale),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wide_dock_spans_the_window_and_owns_its_whole_divider() {
        let mut sizes = Sizes {
            wide: true,
            assets: Some(180.),
            ..Default::default()
        };
        let layout = Layout::new([1920, 1080], 1., sizes, Focus::Assets);
        assert_eq!(layout.assets.w, 1920);
        assert_eq!(layout.assets.x, 0);
        assert_eq!(layout.tree.end().1, layout.assets.y);
        for x in [10., layout.viewport.x as f64, 1919.] {
            assert_eq!(
                layout.divider([x, layout.assets.y as f64]),
                Some(Split::Assets)
            );
        }
        assert_eq!(
            layout.divider([layout.viewport.x as f64, layout.assets.y as f64 + 60.]),
            None
        );
        layout.resize(&mut sizes, Split::Assets, [20., 600.]);
        assert_eq!(sizes.wide_height, Some(453.));
        sizes.wide = false;
        assert_eq!(
            Layout::new([1920, 1080], 1., sizes, Focus::Assets).assets.h,
            180
        );
    }

    #[test]
    fn partitions_the_surface_with_nonempty_viewport_at_any_size() {
        for size in [
            [1, 1],
            [33, 2],
            [448, 260],
            [900, 660],
            [1280, 720],
            [2560, 1440],
            [3825, 2143],
            [900, 1881],
        ] {
            for scale in [1., 1.25, 1.8, 3.] {
                for focus in [
                    Focus::Tree,
                    Focus::Viewport,
                    Focus::Inspector,
                    Focus::Assets,
                ] {
                    for sizes in [
                        Sizes::default(),
                        Sizes {
                            tree: Some(1e6),
                            inspector: Some(1e6),
                            assets: Some(1e6),
                            ..Sizes::default()
                        },
                        Sizes {
                            wide: true,
                            ..Sizes::default()
                        },
                        Sizes {
                            solo: true,
                            ..Sizes::default()
                        },
                    ] {
                        let l = Layout::new(size, scale, sizes, focus);
                        let rects = [
                            l.title,
                            l.tools,
                            l.status,
                            l.viewport,
                            l.tree,
                            l.assets,
                            l.inspector,
                        ];
                        assert!(l.viewport.w > 0 && l.viewport.h > 0);
                        assert_eq!(
                            rects.iter().map(|r| r.w * r.h).sum::<u32>(),
                            size[0] * size[1]
                        );
                        for (i, r) in rects.iter().copied().enumerate() {
                            let (right, bottom) = r.end();
                            assert!(right as u32 <= size[0] && bottom as u32 <= size[1]);
                            if r.w == 0 || r.h == 0 {
                                continue;
                            }
                            assert!(rects[..i]
                                .iter()
                                .all(|other| other.w == 0 || other.h == 0 || !other.overlaps(r)));
                        }
                    }
                }
            }
        }
    }
}
