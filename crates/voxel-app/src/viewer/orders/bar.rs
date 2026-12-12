//! The example player's company strip. Placement, drawing and targeting use
//! the same logical rectangles relative to the *game*, including in Play.
use super::{Command, Destination, Id, MarchStatus};
use glam::{DVec2, Vec2};
use voxel_engine::overlay::{Overlay, OverlayFont};
use voxel_scene::Scene;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    All,
    Clear,
    Hold,
    Patrol,
    Company(Id),
    Page(usize),
    Disabled,
}
impl Action {
    pub(super) fn command(self, add: bool) -> Option<Command> {
        Some(match self {
            Self::Company(id) => Command::Company(Some(id), add),
            Self::All => Command::Company(None, false),
            Self::Clear => Command::Units(vec![], false),
            Self::Hold => Command::Halt,
            Self::Patrol => Command::Move(Destination::Rejoin),
            Self::Disabled | Self::Page(_) => return None,
        })
    }
}

const H: f32 = 88.;
const TOP: f32 = 35.;
const WHITE: [u8; 4] = [228, 238, 247, 255];
const MINT: [u8; 4] = [112, 236, 190, 255];
const DIM: [u8; 4] = [154, 168, 181, 255];

pub(super) struct Bar<'a> {
    scale: f32,
    start: Vec2,
    width: f32,
    columns: usize,
    pages: usize,
    page: usize,
    status: &'a MarchStatus,
}
impl<'a> Bar<'a> {
    pub(super) fn new(
        size: [u32; 2],
        scale: f32,
        page: usize,
        status: &'a MarchStatus,
    ) -> Option<Self> {
        let scale = scale.clamp(0.75, 3.);
        let screen = Vec2::new(size[0] as f32, size[1] as f32) / scale;
        if screen.x < 284. || screen.y < 260. || status.companies.is_empty() {
            return None;
        }
        let width = (screen.x - 24.).min((status.companies.len() as f32 * 138.).clamp(510., 1104.));
        let start = Vec2::new(((screen.x - width) * 0.5).round(), screen.y - H - 12.);
        let columns = (((width - 8.) / 130.) as usize)
            .max(1)
            .min(status.companies.len());
        let pages = status.companies.len().div_ceil(columns);
        Some(Self {
            scale,
            start,
            width,
            columns,
            pages,
            page: page.min(pages - 1),
            status,
        })
    }
    fn buttons(&self, mut draw: impl FnMut(f32, f32, &str, Action)) {
        let mut x = 6.;
        let mut right = self.width - 6.;
        if self.pages > 1 {
            draw(
                right - 112.,
                30.,
                "<",
                Action::Page(self.page.saturating_sub(1)),
            );
            draw(
                right - 30.,
                30.,
                ">",
                Action::Page((self.page + 1).min(self.pages - 1)),
            );
            right -= 116.;
        }
        let long = right >= 393.;
        for (tool, name, short, w) in [
            (Action::All, "^A   All", "All", 85.),
            (Action::Clear, "Clear", "Clear", 73.),
            (Action::Hold, "H   Hold", "H", 91.),
            (Action::Patrol, "P   Patrol", "P", 108.),
        ] {
            let (name, w) = if long {
                (name, w)
            } else {
                (
                    short,
                    match tool {
                        Action::Clear => 48.,
                        Action::All => 32.,
                        _ => 23.,
                    },
                )
            };
            let enabled = tool == Action::All || self.status.selected != 0;
            draw(x, w, name, if enabled { tool } else { Action::Disabled });
            x += w + 6.;
        }
    }
    fn column(&self) -> f32 {
        (self.width - 8.) / self.columns as f32
    }
    pub(super) fn hit(&self, mouse: DVec2) -> Option<Action> {
        let p = mouse.as_vec2() / self.scale - self.start;
        if p.min_element() < 0. || p.x >= self.width || p.y >= H {
            return None;
        }
        let mut action = Action::Disabled;
        if (4.0..31.0).contains(&p.y) {
            self.buttons(|x, w, _, tool| {
                if (x..x + w).contains(&p.x) {
                    action = tool;
                }
            });
        } else if (TOP..H - 4.).contains(&p.y) && p.x >= 4. && p.x < self.width - 4. {
            let w = self.column();
            let col = ((p.x - 4.) / w) as usize;
            if p.x - 4. - col as f32 * w < w - 3. {
                if let Some(c) = self.status.companies.get(self.page * self.columns + col) {
                    action = Action::Company(c.id);
                }
            }
        }
        Some(action)
    }

    pub(super) fn draw(
        &self,
        list: &mut Overlay,
        font: &mut OverlayFont,
        scene: &Scene,
        cursor: Option<DVec2>,
        paused: bool,
    ) {
        let s = self.scale;
        let pos = |x, y| (self.start + Vec2::new(x, y)) * s;
        let px = |n: f32| (n * s).round() as u16;
        let hover = if paused {
            None
        } else {
            cursor.and_then(|p| self.hit(p))
        };
        list.rect(pos(0., 0.), Vec2::new(self.width, H) * s, [10, 13, 18, 227]);
        self.buttons(|x, w, label, action| {
            let hot = hover == Some(action) && action != Action::Disabled;
            if hot {
                list.rect(pos(x, 4.), Vec2::new(w, 27.) * s, [37, 66, 67, 255]);
            }
            let p = pos(x + w * 0.5, 9.) - Vec2::X * font.width(px(16.), label) * 0.5;
            font.text(
                list,
                p,
                px(16.),
                label,
                if paused || action == Action::Disabled {
                    [106, 118, 132, 255]
                } else if hot {
                    MINT
                } else {
                    WHITE
                },
            );
        });
        if self.pages > 1 {
            let n = format!("{}/{}", self.page + 1, self.pages);
            let p = pos(self.width - 62., 9.) - Vec2::X * font.width(px(15.), &n) * 0.5;
            font.text(list, p, px(15.), &n, DIM);
        }
        if self.width > 530. {
            font.text(
                list,
                pos(406., 9.),
                px(16.),
                if paused {
                    "Paused"
                } else if self.width >= 710. {
                    "Shift + click    add company"
                } else {
                    ""
                },
                DIM,
            );
        }
        let w = self.column();
        for (col, c) in self
            .status
            .companies
            .iter()
            .skip(self.page * self.columns)
            .take(self.columns)
            .enumerate()
        {
            let x = 4. + col as f32 * w;
            let selected = c.selected != 0;
            let bg = if hover == Some(Action::Company(c.id)) {
                [36, 62, 63, 255]
            } else if selected {
                [22, 49, 49, 255]
            } else {
                [23, 28, 36, 246]
            };
            list.rect(pos(x, TOP), Vec2::new(w - 3., H - TOP - 4.) * s, bg);
            let [r, g, b] = scene.materials().albedo_u8(c.material);
            let tint = if c.material == 0 { DIM } else { [r, g, b, 255] };
            list.rect(pos(x + 6., TOP + 6.), Vec2::new(4., 36.) * s, tint);
            let id = scene.id_text(c.id);
            let name = id.map_or("?", |v| v.0.as_str());
            let mut clipped = String::new();
            let mut display = name;
            if font.width(px(16.), name) > (w - 26.) * s {
                for ch in name.chars().take(32) {
                    clipped.push(ch);
                    if font.width(px(16.), &clipped) > (w - 26.) * s - font.width(px(16.), "...") {
                        clipped.pop();
                        break;
                    }
                }
                clipped.push_str("...");
                display = &clipped;
            }
            font.text(
                list,
                pos(x + 16., TOP + 5.),
                px(16.),
                display,
                if selected { MINT } else { WHITE },
            );
            let count = if selected {
                format!("{} / {}", c.selected, c.units)
            } else {
                format!("{} units", c.units)
            };
            font.text(list, pos(x + 16., TOP + 25.), px(15.), &count, DIM);
            if selected {
                list.rect(
                    pos(x, H - 6.),
                    Vec2::new((w - 3.) * (c.selected as f32 / c.units.max(1) as f32), 2.) * s,
                    MINT,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_scene::crowd::Company;

    #[test]
    fn only_the_strip_consumes_world_clicks_and_pages_use_stable_ids() {
        let status = MarchStatus {
            companies: (10..18)
                .map(|n| Company {
                    id: Id(n),
                    team: 1,
                    material: 0,
                    selected: 0,
                    units: 8,
                })
                .collect(),
            ..Default::default()
        };
        for (size, scale) in [([450, 500], 1.), ([740, 620], 2.), ([2560, 1440], 1.5)] {
            let b = Bar::new(size, scale, usize::MAX, &status).unwrap();
            let hit = |x, y| b.hit(((b.start + Vec2::new(x, y)) * scale).as_dvec2());
            assert_eq!(hit(7., -1.), None);
            assert_eq!(hit(-1., 43.), None);
            assert_eq!(hit(21., 19.), Some(Action::All));
            assert_eq!(hit(21., 32.), Some(Action::Disabled));
            for i in 0..b.columns {
                let expected = status
                    .companies
                    .get(b.page * b.columns + i)
                    .map_or(Action::Disabled, |c| Action::Company(c.id));
                assert_eq!(hit(24. + i as f32 * b.column(), 56.), Some(expected));
            }
            if b.pages > 1 {
                assert_eq!(hit(b.width - 100., 12.), Some(Action::Page(b.page - 1)));
            }
        }
        assert!(Bar::new([150, 90], 1., 0, &status).is_none());
        assert!(matches!(
            Action::Company(Id(16)).command(true),
            Some(Command::Company(Some(Id(16)), true))
        ));
        assert!(Action::Disabled.command(false).is_none());
    }
}
