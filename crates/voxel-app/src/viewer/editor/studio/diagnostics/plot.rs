//! Draw from a frozen copy. Each column represents the slowest complete
//! wall interval in its bucket. A single stall remains selectable even
//! when an entire window of samples is compressed into a narrow dock.
use super::{
    super::{draw::*, Action},
    button,
    frames::{Capture, Frame},
    Control,
};

const STAGES: [&str; 8] = [
    "setup", "trace", "light", "shade", "resolve", "effects", "HUD", "copy",
];
const COLORS: [Color; 8] = [
    DIM,
    BLUE,
    GOLD,
    PURPLE,
    ACCENT,
    [233, 143, 103],
    [114, 217, 245],
    MUTED,
];

fn peak(rows: &[Frame], x: usize, cols: usize) -> usize {
    let lo = x * rows.len() / cols;
    let hi = (x + 1) * rows.len() / cols;
    (lo..hi)
        .max_by(|&a, &b| rows[a].wall.total_cmp(&rows[b].wall))
        .unwrap_or(lo)
}

fn metric(ui: &mut Ui, x: f32, y: f32, width: f32, key: &str, value: &str, color: Color) {
    let n = key.len() as f32 * 8.5 + 8.;
    ui.label(x, y, n, Mono, 14., key, MUTED);
    ui.label(x + n, y, width - n, Mono, 15., value, color);
}

fn details(ui: &mut Ui, r: &Frame, x: f32, w: f32) {
    ui.box_at(x, 43., 1., ui.h - 78., EDGE);
    if w < 180. {
        return;
    }
    let Some(g) = r.gpu else {
        ui.label(x + 15., 61., w - 28., Mono, 14., "GPU query pending", MUTED);
        return;
    };
    let left = x + 14.;
    ui.label(
        left,
        61.,
        w - 24.,
        Mono,
        14.,
        &format!("GPU   {:.3} ms", g.ms),
        TEXT,
    );
    let mut sx = left;
    let scale = (w - 28.) / g.ms.max(0.0001);
    for (i, t) in g.stages.iter().enumerate() {
        let width = t * scale;
        if width > 0. {
            ui.box_at(sx, 77., width, 7., COLORS[i]);
        }
        sx += width;
    }
    let two = w >= 300.;
    let n = if two { 4 } else { 8 };
    let width = if two { (w - 24.) * 0.5 } else { w - 24. };
    let show_cpu = ui.h >= 240. && two;
    let stride = if show_cpu {
        ((ui.h - 176.) / n as f32).clamp(17., 24.)
    } else {
        ((ui.h - 126.) / n as f32).clamp(18., 24.)
    };
    for i in 0..8 {
        let y = 99. + (i % n) as f32 * stride;
        if y > ui.h - 42. {
            break;
        }
        let x = left + (i / n) as f32 * width;
        ui.box_at(x, y - 3., 6., 6., COLORS[i]);
        ui.label(x + 13., y, 66., Mono, 13., STAGES[i], MUTED);
        ui.label(
            x + width - 62.,
            y,
            56.,
            Mono,
            14.,
            &format!("{:5.3}", g.stages[i]),
            TEXT,
        );
    }
    let mut y = 99. + n as f32 * stride;
    if show_cpu {
        ui.box_at(left, y - 11., w - 30., 1., EDGE);
        for i in 0..4 {
            let px = left + (i % 2) as f32 * width;
            if i == 2 {
                y += 22.;
            }
            if y + 3. > ui.h - 42. {
                break;
            }
            metric(
                ui,
                px,
                y + 3.,
                width,
                ["wait", "prep", "record", "present"][i],
                &format!("{:.2}", r.cpu[[0, 1, 2, 5][i]]),
                TEXT,
            );
        }
    }
}

fn cpu_details(ui: &mut Ui, r: &Frame, x: f32, w: f32) {
    let left = x + 14.;
    ui.box_at(x, 43., 1., ui.h - 78., EDGE);
    let total: f32 = r.cpu.iter().sum();
    ui.label(
        left,
        61.,
        w - 22.,
        Mono,
        14.,
        &format!("CPU   {total:.3} ms"),
        TEXT,
    );
    let stride = ((ui.h - 128.) / 5.).clamp(16., 28.);
    for (i, label) in ["wait", "prepare", "record", "pace", "submit", "present"]
        .into_iter()
        .enumerate()
    {
        let y = 83. + stride * i as f32;
        if y > ui.h - 41. {
            break;
        }
        ui.label(left, y, 72., Mono, 14., label, TEXT);
        let width = w - 173.;
        ui.box_at(left + 75., y - 3., width, 7., EDGE);
        ui.box_at(
            left + 75.,
            y - 3.,
            width * (r.cpu[i] / total.max(0.0001)),
            7.,
            [GOLD, PURPLE, ACCENT, RED, BLUE, MUTED][i],
        );
        ui.label(
            x + w - 75.,
            y,
            68.,
            Mono,
            14.,
            &format!("{:6.3}", r.cpu[i]),
            TEXT,
        );
    }
    if ui.h >= 300. {
        ui.label(
            left,
            ui.h - 50.,
            w - 26.,
            Mono,
            13.,
            "Includes image & fence waits",
            MUTED,
        );
    }
}
impl Capture {
    pub fn header(&self, ui: &mut Ui, x: f32, end: f32) {
        let mut pos = x;
        // Draw capture conditions ahead of secondary actions. A synchronized
        // window or validation layer can dominate the wall clock.
        let mut end = end;
        if let Some(r) = self.rows.get(self.index) {
            let label = match (r.validation, end - pos) {
                (true, w) if w > 370. => format!("validation on   {}", r.present),
                (true, _) => "validation on".to_string(),
                (false, w) if w > 590. => {
                    format!("{}   window {}x{}", r.present, r.window[0], r.window[1])
                }
                _ => r.present.to_string(),
            };
            let span = ui.width(Mono, 14., &label) + 19.;
            if end - pos >= span {
                end -= span;
                ui.label(
                    end + 6.,
                    20.,
                    span - 8.,
                    Mono,
                    14.,
                    &label,
                    if r.validation { GOLD } else { MUTED },
                );
            }
        }
        for (w, name, op) in [
            (
                75.,
                if self.cpu { "GPU  d" } else { "CPU  d" },
                Control::Cpu,
            ),
            (97., "slowest f", Control::Slowest),
            (88., "copy CSV", Control::Copy),
            (63., "reset", Control::Clear),
        ] {
            if end - pos < w {
                break;
            }
            button(ui, pos, w, name, MUTED, false, op);
            pos += w + 4.;
        }
    }
    pub fn draw(&self, ui: &mut Ui) {
        let (w, h) = (ui.w, ui.h);
        let Some(r) = self.rows.get(self.index) else {
            ui.label(
                16.,
                63.,
                w - 25.,
                Mono,
                14.,
                "Waiting for completed frames",
                MUTED,
            );
            return;
        };
        let stats = self.stats;
        let right = if w > 825. && h > 142. {
            (w * 0.34).clamp(312., 435.)
        } else {
            0.
        };
        let left = w - right;
        let mut x = 14.;
        let low_color = if stats.p99 > 4. { GOLD } else { ACCENT };
        for (width, name, value, color) in [
            (119., "avg", format!("{:.0} fps", stats.mean), WHITE),
            (122., "1% low", format!("{:.0}", stats.low), low_color),
            (143., "p99", format!("{:.2} ms", stats.p99), low_color),
            (
                150.,
                "GPU p99",
                stats
                    .gpu_p99
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "--".into()),
                BLUE,
            ),
            (
                144.,
                ">4 ms",
                format!("{}/{}", stats.slow, self.rows.len()),
                MUTED,
            ),
        ] {
            if x + width > left {
                break;
            }
            metric(ui, x, 61., width - 3., name, &value, color);
            x += width;
        }
        if right > 0. && self.cpu {
            cpu_details(ui, r, left, right);
        } else if right > 0. {
            details(ui, r, left, right);
        }
        // Short docks still get a selectable graph. Merge the two
        // footer rows before dropping the plot.
        let compact = h < 191.;
        let bottom = h - if compact { 40. } else { 66. };
        if bottom > 93. && left > 132. {
            let top = 81.;
            let start = 60.;
            let span = left - start - 15.;
            let bound = (stats.p99 * 1.55).ceil().max(6.);
            let scaled = |v: f32| bottom - (v / bound).clamp(0., 1.) * (bottom - top);
            ui.box_at(start, top, span, bottom - top, BASE);
            for (value, color) in [(bound, DIM), (4., GOLD), (0., DIM)] {
                let y = scaled(value);
                ui.box_at(
                    start,
                    y,
                    span,
                    1.,
                    if value == 4. { [102, 82, 53] } else { EDGE },
                );
                if value == 4. || (y - scaled(4.)).abs() > 14. {
                    ui.label(12., y, 45., Mono, 12., &format!("{value:>3.0}ms"), color);
                }
            }
            let cols = ((span / 2.).floor() as usize).clamp(1, self.rows.len());
            let dx = span / cols as f32;
            let mut prior = None;
            for c in 0..cols {
                let index = peak(&self.rows, c, cols);
                let row = &self.rows[index];
                let x = start + c as f32 * dx;
                let hot = ui.target(
                    x,
                    top,
                    dx.max(1.),
                    bottom - top,
                    Action::Diagnostic(Control::Select(index)),
                );
                let here = self.frozen
                    && self.index >= c * self.rows.len() / cols
                    && self.index < (c + 1) * self.rows.len() / cols;
                let y = scaled(row.wall);
                let color = if here || hot {
                    WHITE
                } else if row.wall >= bound {
                    RED
                } else if row.wall > 4. {
                    GOLD
                } else {
                    ACCENT
                };
                ui.box_at(x, y, (dx - 1.).clamp(1., 5.), (bottom - y).max(1.), color);
                if here || hot {
                    ui.box_at(x, top, 1., bottom - top, WHITE);
                }
                if let Some(g) = row.gpu {
                    let point = [x, scaled(g.ms)];
                    if let Some(prev) = prior {
                        ui.line(prev, point, 1.4, BLUE);
                    }
                    prior = Some(point);
                } else {
                    prior = None;
                }
            }
            let y = if compact { h - 15. } else { h - 47. };
            if compact {
                ui.box_at(0., h - 31., w, 31., BAR);
            }
            let mut x = 13.;
            for (width, key, v, c) in [
                (
                    if compact { 86. } else { 109. },
                    "#",
                    r.id.to_string(),
                    TEXT,
                ),
                (
                    123.,
                    "wall",
                    format!("{:.2} ms", r.wall),
                    if r.wall > 4. { GOLD } else { ACCENT },
                ),
                (
                    129.,
                    "GPU",
                    r.gpu
                        .map(|g| format!("{:.2} ms", g.ms))
                        .unwrap_or("--".into()),
                    BLUE,
                ),
                (124., "px", format!("{}x{}", r.pixels[0], r.pixels[1]), TEXT),
                (112., "trace", r.rate.into(), TEXT),
            ] {
                if x + width > left {
                    break;
                }
                metric(ui, x, y, width - 4., key, &v, c);
                x += width;
            }
        }
        if h >= 106. && !compact {
            ui.box_at(0., h - 31., w, 31., BAR);
            let mode = if self.play { "game" } else { "scene" };
            let mut info = format!(
                "{}   {} frames   {:.1}M nodes   {:.0} MB mats   {} pending   {:.1} MB queued",
                mode,
                self.rows.len(),
                r.nodes as f64 / 1e6,
                r.bytes as f64 / 1e6,
                r.pending,
                r.queued as f64 / 1e6
            );
            if r.culled + r.distant + r.detailed > 0 {
                let units = format!(
                    "tick {}   {} near  {} far  {} culled   lag {}   {} paths",
                    r.tick, r.detailed, r.distant, r.culled, r.lag, r.paths
                );
                info = if w > 1240. {
                    format!("{info}   {units}")
                } else {
                    format!("{mode}   {units}   {} pending", r.pending)
                };
            }
            if self.cpu && right == 0. {
                info = format!(
                    "CPU  wait {:.2}  prep {:.2}  rec {:.2}  pace {:.2}  submit {:.2}  present {:.2}",
                    r.cpu[0], r.cpu[1], r.cpu[2], r.cpu[3],r.cpu[4],r.cpu[5]
                );
            }
            ui.label(13., h - 15., w - 22., Mono, 14., &info, MUTED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_spike_including_the_last_pixel_is_clickable() {
        let mut rows = vec![Frame::default(); 2047];
        for i in [0, 7, 16, 799, 2046] {
            rows[i].wall = 7.;
            for width in [1, 19, 331, 2047] {
                assert!((0..width).any(|x| peak(&rows, x, width) == i));
            }
            rows[i].wall = 0.;
        }
    }
}
