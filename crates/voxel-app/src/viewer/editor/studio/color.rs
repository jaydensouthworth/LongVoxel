//! The scene stores linear floats. Keep the hue of black and grey in
//! the picker, and avoid changing the authored RGB until the user edits.
use super::{draw::*, Action};
use anyhow::{ensure, Result};

fn srgb(x: f32) -> f32 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}
fn linear(x: f32) -> f32 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn rgb8(rgb: [f32; 3]) -> Color {
    rgb.map(|v| (v.clamp(0., 1.) * 255. + 0.5) as u8)
}
pub(super) fn display(rgb: [f32; 3]) -> Color {
    rgb8(rgb.map(srgb))
}

pub(super) fn hex(rgb: [f32; 3]) -> String {
    let [r, g, b] = display(rgb);
    format!("#{r:02X}{g:02X}{b:02X}")
}
pub(super) fn parse(value: &str) -> Result<[f32; 3]> {
    let v = value.trim();
    let v = v.strip_prefix('#').unwrap_or(v);
    ensure!(
        v.is_ascii() && matches!(v.len(), 3 | 6) && v.bytes().all(|c| c.is_ascii_hexdigit()),
        "Use #RRGGBB or #RGB"
    );
    let n = v.len() / 3;
    Ok(std::array::from_fn(|i| {
        let x = u8::from_str_radix(&v[i * n..(i + 1) * n], 16).unwrap();
        linear(x as f32 / if n == 1 { 15. } else { 255. })
    }))
}

fn hue_rgb(h: f32) -> [f32; 3] {
    [0., 4., 2.].map(|phase| (((h * 6. + phase) % 6. - 3.).abs() - 1.).clamp(0., 1.))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Axis {
    Hue,
    Tone,
}

#[derive(Clone, Copy)]
pub(super) struct Picker {
    hue: f32,
    sat: f32,
    value: f32,
    pub drag: Option<Axis>,
}
impl Picker {
    pub fn new(rgb: [f32; 3]) -> Self {
        let mut p = Self {
            hue: 0.,
            sat: 0.,
            value: 0.,
            drag: None,
        };
        p.sync(rgb);
        p
    }
    pub fn sync(&mut self, rgb: [f32; 3]) {
        let [r, g, b] = rgb.map(|x| srgb(x.clamp(0., 1.)));
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        self.value = max;
        if max > 0. {
            self.sat = chroma / max;
        }
        if chroma > 0. {
            self.hue = (if max == r {
                (g - b) / chroma
            } else if max == g {
                2. + (b - r) / chroma
            } else {
                4. + (r - g) / chroma
            })
            .rem_euclid(6.)
                / 6.;
        }
    }
    pub fn nudge(&mut self, dx: i32, dy: i32, hue: bool) -> [f32; 3] {
        if hue {
            self.hue = (self.hue + (dx + dy) as f32 / 72.).rem_euclid(1.);
        } else {
            self.sat = (self.sat + dx as f32 * 0.02).clamp(0., 1.);
            self.value = (self.value - dy as f32 * 0.02).clamp(0., 1.);
        }
        self.rgb()
    }
    fn rgb(&self) -> [f32; 3] {
        hue_rgb(self.hue).map(|v| linear((1. - (1. - v) * self.sat) * self.value).clamp(0., 1.))
    }
    pub fn point(&mut self, b: Bounds, p: [f32; 2]) -> Option<[f32; 3]> {
        match self.drag? {
            Axis::Tone => {
                self.sat = ((p[0] - b.x) / b.w).clamp(0., 1.);
                self.value = 1. - ((p[1] - b.y) / b.h).clamp(0., 1.);
            }
            Axis::Hue => self.hue = ((p[0] - b.x) / b.w).clamp(0., 1.),
        }
        Some(self.rgb())
    }
    pub fn draw(&self, ui: &mut Ui, b: Bounds, action: impl Fn(Axis) -> Action) {
        let Bounds { x, y, w, h } = b;
        let r = ui.clip(x, y, w, h);
        ui.canvas
            .gradient(r, [[255; 3], rgb8(hue_rgb(self.hue)), [0; 3], [0; 3]]);
        ui.target(x, y, w, h, action(Axis::Tone));
        let u = x + self.sat * w;
        let v = y + (1. - self.value) * h;
        ui.border(u - 5., v - 5., 10., 10., [0; 3]);
        ui.border(u - 4., v - 4., 8., 8., [255; 3]);
        let top = y + h + 10.;
        for i in 0..6 {
            let l = i as f32 / 6.;
            let r = (i + 1) as f32 / 6.;
            let a = rgb8(hue_rgb(l));
            let c = rgb8(hue_rgb(r));
            let strip = ui.clip(x + w * l, top, w * (r - l), 14.);
            ui.canvas.gradient(strip, [a, c, a, c]);
        }
        ui.target(x, top - 3., w, 20., action(Axis::Hue));
        let u = x + self.hue * w;
        ui.border(u - 3., top - 2., 6., 18., [0; 3]);
        ui.border(u - 2., top - 1., 4., 16., [255; 3]);
    }
}
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_and_hex_round_trip_and_keep_hue_through_black() {
        for r in 0..256 {
            let s = format!("#{r:02X}4D8B");
            let rgb = parse(&s).unwrap();
            assert_eq!(hex(rgb), s);
            assert_eq!(hex(Picker::new(rgb).rgb()), s);
        }
        assert!(parse("#12💾").is_err());
        let mut p = Picker::new(parse("#0f0").unwrap());
        p.sync([0.; 3]);
        p.drag = Some(Axis::Tone);
        let v = p
            .point(
                Bounds {
                    x: 5.,
                    y: 9.,
                    w: 120.,
                    h: 40.,
                },
                [126., 8.],
            )
            .unwrap();
        assert_eq!(hex(v), "#00FF00");
    }
}
