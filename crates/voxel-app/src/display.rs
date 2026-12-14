//! Resolve the interactive viewer's display settings before opening its window.
use anyhow::{ensure, Result};
use std::path::PathBuf;
use voxel_scene::graphics::{preferences_path, Graphics, TraceRate};
use voxel_scene::Project;

pub struct Display {
    pub settings: Graphics,
    pub preferences: Option<PathBuf>,
    /// Interactive windows normally trace each physical pixel. A fixed
    /// canvas is an explicit choice for scaling or repeatable captures.
    fixed_resolution: Option<[u32; 2]>,
}

impl Display {
    pub fn frame_size(&self, physical: [u32; 2]) -> [u32; 2] {
        self.fixed_resolution.unwrap_or(physical)
    }

    pub fn resolve(project: &Project, args: &crate::Args) -> Result<Self> {
        Self::resolve_at(project.graphics, preferences_path(&project.root), args)
    }

    fn resolve_at(
        mut settings: Graphics,
        preferences: Option<PathBuf>,
        args: &crate::Args,
    ) -> Result<Self> {
        // Timed flights must be repeatable across players' machines.
        if args.bench_secs == 0. {
            if let Some(path) = &preferences {
                match Graphics::load(path) {
                    Ok(Some(saved)) => settings = saved,
                    Ok(None) => {}
                    Err(e) => log::warn!("ignoring unreadable graphics preferences: {e:#}"),
                }
            }
        }
        if let Some(fps) = args.floor {
            ensure!(
                fps.is_finite() && (fps == 0. || fps >= 1.),
                "--floor needs zero or a finite target of at least 1 fps"
            );
            if fps == 0. {
                if settings.trace_rate == TraceRate::Adaptive {
                    settings.trace_rate = TraceRate::Quarter;
                }
            } else {
                settings.trace_rate = TraceRate::Adaptive;
                settings.target_fps = fps;
            }
        }
        if let Some(rate) = args.fixed_rate {
            settings.trace_rate = rate;
        }
        if let Some(fullscreen) = args.fullscreen {
            settings.fullscreen = fullscreen;
        }
        Ok(Self {
            settings,
            preferences,
            fixed_resolution: args.fixed_resolution.then_some([args.width, args.height]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_scene::graphics::Presentation;

    #[test]
    fn physical_pixels_follow_the_compositor_until_explicitly_fixed() {
        let parse = |flags: &str| {
            let args = crate::parse_args(flags.split_whitespace().map(str::to_owned));
            Display::resolve_at(Graphics::default(), None, &args).unwrap()
        };
        let tiled = parse("--view --windowed --width 1600 --height 900");
        let measured = parse("--view --fullscreen --bench 15");
        let fixed = parse("--view --width 1600 --height 900 --fixed-resolution");
        for size in [[2463, 1388], [923, 1388], [3840, 2160], [1280, 720]] {
            assert_eq!(tiled.frame_size(size), size);
            assert_eq!(measured.frame_size(size), size);
            assert_eq!(fixed.frame_size(size), [1600, 900]);
        }
    }

    #[test]
    fn viewer_prefers_explicit_flags_and_timed_flights_use_the_project_baseline() {
        let root =
            std::env::temp_dir().join(format!("lv-display-settings-test-{}", std::process::id()));
        let path = root.join("user/graphics.ron");
        let project = Graphics {
            target_fps: 250.,
            ..Default::default()
        };
        let saved = Graphics {
            fullscreen: true,
            target_fps: 120.,
            sharpness: 0.65,
            presentation: Presentation::VSync,
            trace_rate: TraceRate::Half,
            min_trace_rate: TraceRate::Quarter,
        };
        saved.save(&path).unwrap();
        let resolve = |flags: &str| {
            let args = crate::parse_args(flags.split_whitespace().map(str::to_owned));
            Display::resolve_at(project, Some(path.clone()), &args).map(|d| d.settings)
        };
        assert_eq!(resolve("--view").unwrap(), saved);
        assert_eq!(resolve("--view --bench 12").unwrap(), project);
        assert_eq!(
            resolve("--view --bench 12 --sixteenth --quarter")
                .unwrap()
                .trace_rate,
            TraceRate::Quarter
        );
        assert_eq!(
            resolve("--edit --floor 250 --windowed").unwrap(),
            Graphics {
                target_fps: 250.,
                trace_rate: TraceRate::Adaptive,
                fullscreen: false,
                ..saved
            }
        );
        for (flag, rate) in [
            ("--no-cb", TraceRate::Full),
            ("--half", TraceRate::Half),
            ("--quarter", TraceRate::Quarter),
            ("--eighth", TraceRate::Eighth),
            ("--sixteenth", TraceRate::Sixteenth),
        ] {
            assert_eq!(
                resolve(&format!("{flag} --floor 300")).unwrap(),
                Graphics {
                    trace_rate: rate,
                    target_fps: 300.,
                    ..saved
                }
            );
        }
        assert_eq!(resolve("--floor 0").unwrap().trace_rate, saved.trace_rate);
        assert_eq!(resolve("--bench 2 --floor 0").unwrap().trace_rate, TraceRate::Quarter);
        for value in ["NaN", "-10", "inf", "0.1"] {
            assert!(resolve(&format!("--floor {value}")).is_err());
        }
        std::fs::write(&path, "(broken: true)").unwrap();
        assert_eq!(resolve("--view").unwrap(), project);
        let invalid = Graphics {
            target_fps: f32::NAN,
            ..saved
        };
        assert!(invalid.save(&path).is_err());
        for sharpness in [-0.01, 1.01, f32::NAN] {
            assert!(Graphics { sharpness, ..saved }.save(&path).is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "(broken: true)");
        std::fs::remove_dir_all(root).unwrap();
    }
}
