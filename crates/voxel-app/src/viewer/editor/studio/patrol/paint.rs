use super::super::{draw::*, icons::Icon, State};
use super::{Action, Control, Editor, Field, Prompt, Route};
use glam::{DVec3, Vec2};
use voxel_engine::overlay::{Overlay, OverlayFont, OverlayView};

const SHADOW: [u8; 4] = [5, 10, 15, 230];
const GOLD_INK: [u8; 4] = [255, 199, 123, 255];
const CYAN: [u8; 4] = [112, 236, 190, 255];

impl Editor {
    pub(in crate::viewer::editor) fn draw_patrol(
        &self,
        view: &OverlayView,
        list: &mut Overlay,
        font: &mut OverlayFont,
        scale: f32,
    ) -> bool {
        let Some(route) = self.studio.state.route.as_ref() else {
            return false;
        };
        let mut from = route.origin;
        for to in route.points.iter().map(|p| p.world).chain([route.origin]) {
            if to == from {
                continue;
            }
            let c = if to == route.origin {
                [162, 196, 230, 240]
            } else {
                CYAN
            };
            list.world_line(view, from, to, 5. * scale, SHADOW);
            list.world_line(view, from, to, 2. * scale, c);
            // The arrow is screen-sized, including on a long route.
            if let (Some(a), Some(b)) = (view.project(from), view.project(to)) {
                if a.distance(b) > 54. * scale {
                    let tip = a.lerp(b, 0.54);
                    let d = (b - a).normalize() * scale;
                    for n in [-1., 1.] {
                        let p = tip - d * 10. + d.perp() * (n * 5.);
                        list.line(p, tip, 4. * scale, SHADOW);
                        list.line(p, tip, 2. * scale, c);
                    }
                }
            }
            from = to;
        }
        let mut marker = |world: DVec3, label: &str, highlight: bool| {
            let Some(at) = view.project(world) else {
                return;
            };
            let px = (14. * scale).round().max(1.) as u16;
            let size = Vec2::new(font.width(px, label), px as f32);
            let top = (at - size * 0.5).round();
            let border = Vec2::new(7., 5.) * scale;
            let c = if highlight { GOLD_INK } else { CYAN };
            list.rect(top - border, size + border * 2., SHADOW);
            list.rect(
                top - border + Vec2::splat(1.5 * scale),
                size + border * 2. - Vec2::splat(3. * scale),
                if highlight { c } else { [22, 49, 49, 255] },
            );
            font.text(
                list,
                top,
                px,
                label,
                if highlight { [12, 17, 22, 255] } else { c },
            );
        };
        marker(route.origin, "0", false);
        for (i, p) in route.points.iter().enumerate() {
            if i != route.current {
                marker(p.world, &(i + 1).to_string(), false);
            }
        }
        if let Some(p) = route.points.get(route.current) {
            marker(p.world, &(route.current + 1).to_string(), true);
        }
        true
    }
}

fn button(ui: &mut Ui, x: f32, y: f32, w: f32, label: &str, op: Action, primary: bool) {
    let hot = ui.target(x, y - 13., w, 26., op);
    ui.box_at(
        x,
        y - 13.,
        w,
        26.,
        if primary {
            ACCENT
        } else if hot {
            HOVER
        } else {
            BAR
        },
    );
    ui.center(
        x,
        y,
        w,
        Mono,
        14.,
        label,
        if primary {
            BASE
        } else if hot {
            WHITE
        } else {
            TEXT
        },
    );
}

impl Route {
    pub(in crate::viewer::editor::studio) fn draw(&self, ui: &mut Ui, state: &State) {
        let w = ui.w;
        let n = self.points.len();
        let ctl = Action::Patrol;
        ui.pane(true, "^3", Icon::Walker, "patrol", w - 39.);
        ui.small_button(w - 20., 20., Icon::Close, ctl(Control::Cancel));
        let distance = self
            .points
            .iter()
            .map(|p| p.world)
            .chain([self.origin])
            .scan(self.origin, |from, p| {
                let d = from.distance(p);
                *from = p;
                Some(d)
            })
            .sum::<f64>();
        let h = ui.h;
        let compact = h < 530.;
        ui.label(
            15.,
            66.,
            w - 30.,
            Bold,
            16.,
            if self.terrain.is_some() {
                "Terrain patrol"
            } else {
                "Free patrol"
            },
            WHITE,
        );
        let suffix = if n == 1 { "" } else { "s" };
        let info = format!(
            "{n} point{suffix}   {distance:.1} m   {:.2} m/s",
            self.speed
        );
        ui.label(15., 92., w - 27., Mono, 14., &info, MUTED);
        let y = 118.;
        let table = y + 18.;
        let axes = if self.terrain.is_some() {
            "Local X Z"
        } else {
            "Local X Y Z"
        };
        ui.label(16., y, 39., Mono, 14., "#", DIM);
        ui.label(55., y, w - 70., Mono, 14., &format!("{axes}  m"), BLUE);
        let reserve = if compact { 162. } else { 287. };
        let page = (((h - table - reserve) / 28.).floor() as usize).clamp(1, 14);
        let offset = self
            .current
            .saturating_sub(page / 2)
            .min(n.saturating_sub(page));
        if n == 0 {
            ui.label(
                15.,
                table + 14.,
                w - 30.,
                Mono,
                14.,
                "Click a surface to start",
                MUTED,
            );
        }
        for (row, p) in self.points.iter().enumerate().skip(offset).take(page) {
            let y = table + 28. * (row - offset) as f32;
            let hot = ui.target(12., y, w - 26., 27., ctl(Control::Pick(row)));
            let active = self.current == row;
            if active || hot {
                ui.box_at(12., y, w - 26., 27., if active { ACTIVE } else { HOVER });
            }
            ui.label(
                16.,
                y + 13.,
                39.,
                Mono,
                14.,
                &format!("{:02}", row + 1),
                if active { GOLD } else { DIM },
            );
            let [x, y1, z] = p.local;
            let value = if self.terrain.is_some() {
                format!("{x:.3}  {z:.3}")
            } else {
                format!("{x:.2} {y1:.2} {z:.2}")
            };
            ui.label(
                55.,
                y + 13.,
                w - 70.,
                Mono,
                14.,
                &value,
                if active { ACCENT } else { TEXT },
            );
        }
        if n > page {
            ui.scroll(table, page as f32 * 28., offset, n, page);
        }
        let y = table + page.min(n.max(1)) as f32 * 28. + 22.;
        if state
            .input
            .as_ref()
            .is_some_and(|input| matches!(input.prompt, Prompt::Patrol(_)))
        {
            ui.box_at(13., y - 14., w - 26., 28., BASE);
            ui.label(17., y, 20., Mono, 15., ">", ACCENT);
            ui.editor_text(34., y, w - 55., state, 15.);
            ui.label(
                15.,
                y + 32.,
                w - 30.,
                Mono,
                14.,
                &format!("{axes}   Enter confirm"),
                ACCENT,
            );
        } else {
            let bw = (w - 36.) / 3.;
            for (i, (label, action)) in [
                ("a add", Action::Prompt(Prompt::Patrol(Field::Add))),
                ("i edit", Action::Prompt(Prompt::Patrol(Field::Edit))),
                ("d del", ctl(Control::Remove)),
            ]
            .into_iter()
            .enumerate()
            {
                button(ui, 13. + (bw + 5.) * i as f32, y, bw, label, action, false);
            }
            button(
                ui,
                13.,
                y + 33.,
                w - 26.,
                if self.snap {
                    "[x] snap to voxel   s"
                } else {
                    "[ ] snap to voxel   s"
                },
                ctl(Control::Snap),
                false,
            );
            if !compact {
                for (i, line) in [
                    "Click to append   Drag to move",
                    "Shift+click  insert after",
                    "j k  select   J K  reorder",
                    "u  undo       ^R   redo",
                    "Returns to 0 after last point",
                ]
                .iter()
                .enumerate()
                {
                    ui.label(
                        15.,
                        y + 76. + 21. * i as f32,
                        w - 30.,
                        Mono,
                        14.,
                        line,
                        MUTED,
                    );
                }
            }
        }
        let bw = (w - 32.) * 0.5;
        button(
            ui,
            13.,
            h - 29.,
            bw,
            "Esc cancel",
            ctl(Control::Cancel),
            false,
        );
        button(
            ui,
            w - 13. - bw,
            h - 29.,
            bw,
            "Enter apply",
            ctl(Control::Apply),
            true,
        );
    }
}
