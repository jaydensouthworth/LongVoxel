//! Native LongVoxel application host. Games link this crate to run their own
//! content and logic on the same presentation path as the viewer and editor.
pub mod runtime;

use alpine::{author::Flight, AlpineSource, VISTA_AGL_M};
#[cfg(test)]
mod alpine_test;
mod emitter_test;
mod animation;
mod assets;
mod content;
mod package;
mod game;
mod governor;
mod display;
use voxel_scene::graphics::TraceRate;
mod live;
mod scene_sim;
#[cfg(test)]
mod session_test;
mod viewer;
mod hud;
mod journal;
mod viewer_tools;
mod world_budget;

// The streamer builds what it generates as small heap blocks on a dozen
// threads and frees them on another: the system's allocator is slow at
// exactly that.
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

use anyhow::{Context, Result};
use glam::{DVec3, Vec3};
use live::{Live, Pace, Run, Who};
use std::sync::Arc;
use voxel_engine::gpu::Gpu;
use voxel_engine::gpu_world::{GpuWorld, UPLOAD_SEGMENT};
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::material::MaterialRegistry;
use voxel_engine::renderer::PassTimes;
use voxel_engine::source::VoxelSource;
use voxel_engine::stream::{StreamInit, Streamer, TreeDesc};
use voxel_engine::types::{Camera, FrameSetup};
use voxel_engine::world::{build_world, compare_trees, empty_when_refined, BuildParams, World};
use voxel_engine::VOXEL_SIZE_M;
use voxel_scene::{OpenOptions, Overrides, Project, Registry, Scene};

struct Args {
    walk_step_m: f64,
    width: u32,
    height: u32,
    fixed_resolution: bool,
    out: std::path::PathBuf,
    depth_out: Option<std::path::PathBuf>,
    frames: u32,
    /// `--scene <name|path>`: the scene to open - one of the project's by
    /// its name, or a scene file.
    scene: String,
    import_model: Option<std::path::PathBuf>,
    audio_out: Option<std::path::PathBuf>,
    nav_to: Option<DVec3>,
    animation_time: Option<f64>,
    game: Option<std::path::PathBuf>,
    game_fps: u32,
    game_save: Option<std::path::PathBuf>,
    game_load: Option<std::path::PathBuf>,
    game_previous: bool,
    game_for_ms: Option<u32>,
    scene_said: bool,
    audio_seconds: f64,
    pos: Option<DVec3>,
    /// Camera position, when not the point the world was built around
    /// (the streamer brings the detail there).
    view_pos: Option<DVec3>,
    /// Put the camera this many meters above the ground under it.
    agl: Option<f32>,
    yaw_deg: f32,
    pitch_deg: f32,
    /// Was the way the camera looks said (`--yaw`, `--pitch`, `--vista`)?
    /// If not, it looks as the scene's start view does.
    yaw_said: bool,
    pitch_said: bool,
    /// `--depth`, `--seed`: the alpine scene's, where said.
    depth: Option<u32>,
    seed: Option<i32>,
    lod_bias: f32,
    debug: f32,
    beam: bool,
    gen_bias: f32,
    /// With no world at full detail in the cache: begin from one built
    /// this many times coarser - a tenth of the work at 4 - and let the
    /// streamer refine it while it is shown (`quick_start`).
    quick_bias: f32,
    /// Some(true): begin so whenever the cache has no full world;
    /// Some(false): never. None: when a person is looking and nothing is
    /// being measured (the viewer, without --bench).
    quick_start: Option<bool>,
    /// The viewer closes itself after this many seconds (0: it does not).
    exit_after_s: f32,
    view: bool,
    edit: bool,
    profiler: bool,
    no_cb: bool,
    /// Trace a checkerboard (every pixel every 2nd frame) instead of one
    /// pixel of every 2x2 block.
    half: bool,
    eighth: bool,
    sixteenth: bool,
    /// The viewer holds the slowest frame in a hundred to this frame rate
    /// by tracing an eighth of the image where a quarter is too slow
    /// (0: it does not; `--eighth` and `--quarter` fix the share).
    floor: Option<f32>,
    fixed_rate: Option<TraceRate>,
    no_far: bool,
    fullscreen: Option<bool>,
    bench_secs: f32,
    yaw_sweep: bool,
    probe: bool,
    /// `--sun-az`, `--sun-el`, `--haze`, `--exposure`: over the scene's
    /// own, where said.
    sun_az: Option<f32>,
    sun_el: Option<f32>,
    haze: Option<f32>,
    exposure: Option<f32>,
    light_budget: u32,
    no_ts: bool,
    path: Option<String>,
    flicker: u32,
    no_stream: bool,
    /// The viewer goes round the scene's guided tour (its window's title
    /// says what each stop shows).
    tour: bool,
    /// Stand at this stop of the tour (from 1).
    tour_stop: Option<usize>,
    /// Leave out what the scene draws besides voxels (particles).
    no_effects: bool,
    hud: bool,
    /// The scene's ground alone, without what it places over it.
    no_placed: bool,
    no_forest: bool,
    scene_forest: bool,
    /// No simulation beside the viewer.
    no_sim: bool,
    /// Headless: bodies let fall ahead of the camera, and steps simulated
    /// before the first frame.
    bodies: u32,
    /// `--blast-test <n>`: no picture - n great blasts side by side where
    /// the camera looks, and what the simulation costs after each. With
    /// `--spring-at x,y,z`: in the stream of a spring set there first.
    blast_test: u32,
    /// `--hang-test`: no picture - things that a dig may leave hanging
    /// are set up where the camera looks and undermined: each has to
    /// come down.
    hang_test: bool,
    /// `--emitter-test`: the scene's first emitter is taken away half way
    /// through the frames, and the others are to be left what they were
    /// in the middle of (emitter_test.rs).
    emitter_test: bool,
    /// `--spring-test <seconds>`: no window and no GPU - a spring is set
    /// going where the camera looks and let run so long; says where the
    /// water went and what it cost.
    spring_test: f32,
    /// ... so many cubic metres a second (`--spring <m3/s>`).
    spring: f32,
    /// `--sheet-bench`: no world, no GPU - what a step of the sheets
    /// costs with a lake's worth of tiles wet and moving.
    sheet_bench: bool,
    /// `--lake-test <seconds>`: no window and no GPU - a crater is blown
    /// through the lake's shore (`--dig <metres>`: its radius, 8 if not
    /// said) and the simulation run so long: what ran in, over how many
    /// tiles, what it cost. With `--bodies <n>`: so many bodies let fall
    /// into the crater five seconds on, and what became of them.
    lake_test: f32,
    /// `--spring-at x,y,z`: a spring there (metres) from the first step of
    /// a run without a window, of `--spring` cubic metres a second.
    spring_at: Option<DVec3>,
    /// `--dig-row <n>`: `--dig` n times over, side by side.
    dig_row: u32,
    dig: f32,
    /// `--dig-at x,y,z`: the dig is there (metres), not where the camera
    /// looks - to be looked at from wherever the camera is put.
    dig_at: Option<DVec3>,
    /// `--dig-then x,y,z,r@s` (as often as wanted): a dig of r metres
    /// there, s seconds of the simulation's time into a run without a
    /// window - a second blast on the rim of the first, a crater under
    /// what the first left lying.
    dig_then: Vec<(DVec3, f32, f32)>,
    /// Pour a ball of water this many metres across... in radius, where
    /// the camera looks (headless) - as a sheet (`scene_sim::pour`). With
    /// `--spring-test <seconds>`: that, with no GPU, in place of a spring.
    pour: f32,
    /// A jointed bridge of planks this many metres long, ten metres
    /// ahead and across the view, a little under the eye (`--bodies`
    /// then fall on it).
    bridge: f32,
    /// A cloth hung, and a lump of jelly let fall, eight metres ahead.
    cloth: bool,
    lump: bool,
    sim_steps: Option<u32>,
    settle: bool,
    exact_stream: bool,
    bench_speed: Option<f32>,
    /// Rotate the authored sun during a viewer benchmark.
    bench_sun: bool,
    /// Carry a point light during the benchmark flight.
    bench_lamp: bool,
    /// Keep the benchmark camera at the exact start, with the usual looking motion.
    bench_tripod: bool,
    bench_orders: bool,
    bench_screenshot: bool,
    /// Install the formation example's input and in-game HUD.
    formation_demo: bool,
    /// Height the benchmark flight holds over the ground ahead, metres.
    bench_agl: Option<f32>,
    /// Start from the long view: high over the spawn point, looking out.
    vista: bool,
    stream_test: Option<Vec3>,
    edit_test: bool,
    /// `--shift-test`: see `shift_test`.
    shift_test: bool,
    /// `--sheet-truth x,z[,r[,dip[,under]]]`: see `sheet_truth`.
    sheet_truth: Option<Vec<f32>>,
    /// `--no-follow`: the trees' windows stay where the world was built,
    /// wherever the camera goes (`Streamer::follow` is not asked for).
    no_follow: bool,
    /// `--shift-at <frame>:<dx>,<dy>,<dz>[:<tree>]`, as often as wanted:
    /// before that frame of a run without a window, tree `tree`'s window
    /// (0, the detailed one, if not said) is moved that many shift cells
    /// (`Streamer::shift`) - and from a dozen frames before the first of
    /// them, how far each frame is from the one before it is said, with
    /// the frame each move's packet was applied in: a shift is not to be
    /// seen.
    shift_at: Vec<(u32, [i32; 3], usize)>,
    /// `--watch <from>:<upto>`: how far each of those frames is from the
    /// one before it, said as `--shift-at` says it and with no window
    /// moved: what two frames at rest differ by, to set a shift against.
    watch: Option<(u32, u32)>,
    /// `--settle-first`: the first view held until the streamer has
    /// caught up with it - and on to a whole number of times three
    /// thousand frames - before the run's frames begin (and are counted).
    settle_first: bool,
}

fn parse_args(mut it: impl Iterator<Item = String>) -> Args {
    let mut a = Args {
        import_model: None,
        audio_out: None,
        nav_to: None,
        animation_time: None,
        game: None,
        game_fps: 250,
        game_save: None,
        game_load: None,
        game_previous: false,
        game_for_ms: None,
        scene_said: false,
        audio_seconds: 1.0,
        walk_step_m: voxel_sim::character::Character::DEFAULT_STEP_M,
        width: 2560,
        height: 1440,
        fixed_resolution: false,
        out: "out.png".into(),
        depth_out: None,
        frames: 48,
        scene: "alpine".into(),
        pos: None,
        view_pos: None,
        agl: None,
        // (stand-ins until the scene is read: unless `--yaw` or `--pitch`
        // says otherwise the camera looks as the scene's start view does -
        // the alpine scene's, these two)
        yaw_deg: 180.0,
        pitch_deg: -6.0,
        yaw_said: false,
        pitch_said: false,
        depth: None,
        seed: None,
        lod_bias: 1.0,
        debug: 0.0,
        beam: false,
        gen_bias: 1.0,
        quick_bias: 4.0,
        quick_start: None,
        exit_after_s: 0.0,
        view: false,
        edit: false,
        profiler: false,
        no_cb: false,
        half: false,
        eighth: false,
        sixteenth: false,
        floor: None,
        fixed_rate: None,
        no_far: false,
        fullscreen: None,
        bench_secs: 0.0,
        yaw_sweep: false,
        probe: false,
        sun_az: None,
        sun_el: None,
        haze: None,
        exposure: None,
        light_budget: 1 << 17,
        no_ts: false,
        path: None,
        flicker: 0,
        no_stream: false,
        tour: false,
        tour_stop: None,
        no_effects: false,
        hud: false,
        no_placed: false,
        no_forest: false,
        scene_forest: false,
        no_sim: false,
        bodies: 0,
        blast_test: 0,
        hang_test: false,
        emitter_test: false,
        spring_test: 0.0,
        spring: 3.0,
        sheet_bench: false,
        lake_test: 0.0,
        spring_at: None,
        dig_row: 1,
        dig: 0.0,
        dig_at: None,
        dig_then: Vec::new(),
        pour: 0.0,
        bridge: 0.0,
        cloth: false,
        lump: false,
        sim_steps: None,
        settle: false,
        exact_stream: false,
        bench_speed: None,
        bench_sun: false,
        bench_lamp: false,
        bench_tripod: false,
        bench_orders: false,
        bench_screenshot: false,
        formation_demo: false,
        bench_agl: None,
        vista: false,
        stream_test: None,
        edit_test: false,
        shift_test: false,
        sheet_truth: None,
        no_follow: false,
        shift_at: Vec::new(),
        watch: None,
        settle_first: false,
    };
    let vec3 = |s: &str| {
        let v: Vec<f64> = s.split(',').map(|s| s.parse().unwrap()).collect();
        DVec3::new(v[0], v[1], v[2])
    };
    while let Some(k) = it.next() {
        let mut val = || it.next().expect("missing value for flag");
        match k.as_str() {
            "--walk-step-m" => a.walk_step_m = val().parse().expect("--walk-step-m requires a height in metres"),
            "--width" => a.width = val().parse().unwrap(),
            "--height" => a.height = val().parse().unwrap(),
            "--fixed-resolution" => a.fixed_resolution = true,
            "--out" => a.out = val().into(),
            "--depth-out" => a.depth_out = Some(val().into()),
            "--audio-out" => a.audio_out = Some(val().into()),
            "--audio-seconds" => a.audio_seconds = val().parse().unwrap(),
            "--frames" => a.frames = val().parse().unwrap(),
            "--scene" => { a.scene = val(); a.scene_said = true; }
            "--import-model" | "--import-vox" => a.import_model = Some(val().into()),
            "--pos" => a.pos = Some(vec3(&val())),
            "--game" => a.game = Some(val().into()),
            "--game-save" => a.game_save = Some(val().into()),
            "--game-load" | "--game-load-previous" => {
                a.game_previous = k == "--game-load-previous";
                a.game_load = Some(val().into());
            }
            "--game-for-ms" => a.game_for_ms = Some(val().parse().expect("game duration in milliseconds")),
            "--game-fps" => a.game_fps = val().parse().expect("game presentation rate"),
            "--animation-time" => a.animation_time = Some(val().parse().expect("animation time in seconds")),
            "--nav-to" => a.nav_to = Some(vec3(&val())),
            "--view-pos" => a.view_pos = Some(vec3(&val())),
            "--agl" => a.agl = Some(val().parse().unwrap()),
            "--yaw" => {
                a.yaw_deg = val().parse().unwrap();
                a.yaw_said = true;
            }
            "--pitch" => {
                a.pitch_deg = val().parse().unwrap();
                a.pitch_said = true;
            }
            "--depth" => a.depth = Some(val().parse().unwrap()),
            "--seed" => a.seed = Some(val().parse().unwrap()),
            "--lod-bias" => a.lod_bias = val().parse().unwrap(),
            "--debug" => a.debug = val().parse().unwrap(),
            "--beam" => a.beam = true,
            "--view" => a.view = true,
            "--profiler" => a.profiler = true,
            "--edit" => {
                a.edit = true;
                a.view = true;
            }
            "--no-cb" | "--half" | "--quarter" | "--eighth" | "--sixteenth" => {
                a.no_cb = k == "--no-cb";
                a.half = k == "--half";
                a.eighth = matches!(k.as_str(), "--eighth" | "--sixteenth");
                a.sixteenth = k == "--sixteenth";
                a.fixed_rate = Some(match k.as_str() {
                    "--no-cb" => TraceRate::Full,
                    "--half" => TraceRate::Half,
                    "--eighth" => TraceRate::Eighth,
                    "--sixteenth" => TraceRate::Sixteenth,
                    _ => TraceRate::Quarter,
                });
            }
            "--floor" => a.floor = Some(val().parse().unwrap()),
            "--no-far" => a.no_far = true,
            "--fullscreen" | "--windowed" => a.fullscreen = Some(k == "--fullscreen"),
            "--bench" => a.bench_secs = val().parse().unwrap(),
            "--yaw-sweep" => a.yaw_sweep = true,
            "--probe" => a.probe = true,
            "--gen-bias" => a.gen_bias = val().parse().unwrap(),
            "--quick-bias" => a.quick_bias = val().parse().unwrap(),
            "--quick-start" => a.quick_start = Some(true),
            "--full-start" => a.quick_start = Some(false),
            "--exit-after" => a.exit_after_s = val().parse().unwrap(),
            "--sun-az" => a.sun_az = Some(val().parse().unwrap()),
            "--sun-el" => a.sun_el = Some(val().parse().unwrap()),
            "--haze" => a.haze = Some(val().parse().unwrap()),
            "--exposure" => a.exposure = Some(val().parse().unwrap()),
            "--light-budget" => a.light_budget = val().parse().unwrap(),
            "--no-ts" => a.no_ts = true,
            "--path" => a.path = Some(val()),
            "--flicker" => a.flicker = val().parse().unwrap(),
            "--no-stream" => a.no_stream = true,
            "--hud" => a.hud = true,
            "--no-effects" => a.no_effects = true,
            "--no-placed" => a.no_placed = true,
            "--no-forest" => a.no_forest = true,
            "--scene-forest" => a.scene_forest = true,
            // (what the default now is)
            "--placed-forest" => {}
            "--no-sim" => a.no_sim = true,
            "--bodies" => a.bodies = val().parse().unwrap(),
            "--blast-test" => a.blast_test = val().parse().unwrap(),
            "--hang-test" => a.hang_test = true,
            "--emitter-test" => a.emitter_test = true,
            "--spring-test" => a.spring_test = val().parse().unwrap(),
            "--spring" => a.spring = val().parse().unwrap(),
            "--sheet-bench" => a.sheet_bench = true,
            "--lake-test" => a.lake_test = val().parse().unwrap(),
            "--spring-at" => {
                a.spring_at = Some(vec3(&val()));
            }
            "--dig-row" => a.dig_row = val().parse().unwrap(),
            "--dig" => a.dig = val().parse().unwrap(),
            "--dig-at" => {
                a.dig_at = Some(vec3(&val()));
            }
            "--dig-then" => {
                let text = val();
                let (dig, at) = text.split_once('@').expect("--dig-then x,y,z,r@seconds");
                let (pos, radius) = dig.rsplit_once(',').expect("--dig-then x,y,z,r@seconds");
                a.dig_then.push((vec3(pos), radius.parse().unwrap(), at.parse().unwrap()));
            }
            "--pour" => a.pour = val().parse().unwrap(),
            "--bridge" => a.bridge = val().parse().unwrap(),
            "--cloth" => a.cloth = true,
            "--lump" => a.lump = true,
            "--sim-steps" => a.sim_steps = Some(val().parse().unwrap()),
            "--tour" => a.tour = true,
            "--tour-stop" => a.tour_stop = Some(val().parse().unwrap()),
            "--settle" => a.settle = true,
            "--exact-stream" => a.exact_stream = true,
            "--bench-speed" => a.bench_speed = Some(val().parse().unwrap()),
            "--bench-sun" => a.bench_sun = true,
            "--bench-lamp" => a.bench_lamp = true,
            "--bench-tripod" => a.bench_tripod = true,
            "--bench-orders" => a.bench_orders = true,
            "--bench-screenshot" => a.bench_screenshot = true,
            "--formation-demo" => a.formation_demo = true,
            "--bench-agl" => a.bench_agl = Some(val().parse().unwrap()),
            "--vista" => {
                // (a --yaw, --pitch or --bench-agl after it still applies)
                a.vista = true;
                a.yaw_deg = 225.0;
                a.pitch_deg = -6.0;
                (a.yaw_said, a.pitch_said) = (false, false);
                a.bench_agl = Some(VISTA_AGL_M);
            }
            "--stream-test" => a.stream_test = Some(vec3(&val()).as_vec3()),
            // (with --stream-test: then change the world, and compare again)
            "--edit-test" => a.edit_test = true,
            "--shift-test" => a.shift_test = true,
            "--sheet-truth" => a.sheet_truth = Some(val().split(',').map(|s| s.parse().unwrap()).collect()),
            "--follow" => a.no_follow = false,
            "--no-follow" => a.no_follow = true,
            "--settle-first" => a.settle_first = true,
            "--watch" => {
                let v = val();
                let (from, upto) = v.split_once(':').expect("--watch <from>:<upto>");
                a.watch = Some((from.parse().unwrap(), upto.parse().unwrap()));
            }
            "--shift-at" => {
                let v = val();
                let mut parts = v.split(':');
                let frame: u32 = parts.next().and_then(|f| f.parse().ok()).expect("--shift-at <frame>:<dx>,<dy>,<dz>[:<tree>]");
                let by: Vec<i32> = parts.next().expect("--shift-at: how far").split(',').map(|c| c.parse().unwrap()).collect();
                let tree: usize = parts.next().map_or(0, |t| t.parse().unwrap());
                a.shift_at.push((frame, [by[0], by[1], by[2]], tree));
            }
            other => panic!("unknown flag {other}"),
        }
    }
    a
}

/// The scene asked for (`--scene`): one of a project's by its name, or a
/// scene file. The project is the folder that holds `project.ron`: for a
/// file, the one it is in; for a name, the one this program is in - or,
/// run from somewhere a copy of it was put, the one it is run in.
fn find_scene(asked: &str) -> Result<(Project, std::path::PathBuf)> {
    let as_file = std::path::Path::new(asked);
    if as_file.extension().is_some() || as_file.components().count() > 1 {
        anyhow::ensure!(as_file.is_file(), "--scene {asked}: no such file");
        return Ok((Project::find(as_file)?, as_file.to_path_buf()));
    }
    let project = std::env::current_exe()
        .map_err(anyhow::Error::from)
        .and_then(|exe| Project::find(&exe))
        .or_else(|_| Project::find(&std::env::current_dir()?))?;
    let file = project.scene(asked);
    anyhow::ensure!(file.is_file(), "--scene {asked}: the project at {} has no {}", project.root.display(), file.display());
    Ok((project, file))
}

/// What the command line says over the scene's own files.
fn overrides(args: &Args) -> Result<Overrides> {
    let mut over = Overrides {
        // (--pos: the world is built around it, and the camera starts there)
        anchor: args.pos.map(|p| p.to_array()),
        no_far: args.no_far,
        ..Default::default()
    };
    // The sun, the air and the exposure, on whichever entity of the scene
    // carries each. (As Rust writes a float it reads back the same.)
    let mut set = |carrier: &str, kind: &str, field: &str, value: Option<f32>| {
        if let Some(v) = value {
            over.set.push((carrier.into(), kind.into(), field.into(), format!("{v:?}")));
        }
    };
    set("?Sun", "Sun", "azimuth_deg", args.sun_az);
    set("?Sun", "Sun", "elevation_deg", args.sun_el);
    set("?Air", "Air", "haze", args.haze);
    set("?Spawn", "View", "exposure", args.exposure);
    // (LV_NO_FLOW: liquids stand still, as they did before they ran - the
    // scene's simulation without the part that runs them)
    if std::env::var_os("LV_NO_FLOW").is_some() {
        over.hide.push((voxel_scene::sim::TABLE.into(), "liquids".into()));
    }
    Ok(over)
}

/// The alpine scene's own source, for the tests and switches that are
/// that scene's: they ask it of its forest and its lake, which no other
/// scene has.
fn alpine_of<'a>(src: &'a Option<Arc<AlpineSource>>, what: &str) -> Result<&'a AlpineSource> {
    src.as_deref().ok_or_else(|| anyhow::anyhow!("{what} is the alpine scene's own: this scene is not made of its ground"))
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Steady-state pass times: per-pass medians over the back half of a run
/// (the front half is the lighting cache filling).
fn steady(times: &[PassTimes]) -> PassTimes {
    let tail = &times[times.len() / 2..];
    let m = |f: fn(&PassTimes) -> f64| median(&mut tail.iter().map(f).collect::<Vec<_>>());
    PassTimes {
        pyramid: m(|t| t.pyramid),
        beam: m(|t| t.beam),
        schedule: m(|t| t.schedule),
        trace: m(|t| t.trace),
        light: m(|t| t.light),
        shade: m(|t| t.shade),
        resolve: m(|t| t.resolve),
        effects: m(|t| t.effects),
        hud: m(|t| t.hud),
        effects_parts: [m(|t| t.effects_parts[0]), m(|t| t.effects_parts[1]), m(|t| t.effects_parts[2])],
        trace_parts: [
            m(|t| t.trace_parts[0]),
            m(|t| t.trace_parts[1]),
            m(|t| t.trace_parts[2]),
            m(|t| t.trace_parts[3]),
            m(|t| t.trace_parts[4]),
        ],
        sheet: m(|t| t.sheet),
        setup: m(|t| t.setup),
        copy: m(|t| t.copy),
    }
}

/// Compare two PNGs of the same size; logs how far apart they are.
/// Returns true when every channel of every pixel is within `tolerance`.
fn diff_images(a: &str, b: &str, tolerance: u8) -> Result<bool> {
    let (wa, ha, pa) = voxel_engine::headless::load_png(std::path::Path::new(a))?;
    let (wb, hb, pb) = voxel_engine::headless::load_png(std::path::Path::new(b))?;
    anyhow::ensure!(wa == wb && ha == hb, "image sizes differ");
    let (mut max, mut sum, mut over) = (0u8, 0u64, 0u64);
    for (x, y) in pa.chunks_exact(4).zip(pb.chunks_exact(4)) {
        let d = (0..3).map(|c| x[c].abs_diff(y[c])).max().unwrap();
        max = max.max(d);
        sum += d as u64;
        over += (d > tolerance) as u64;
    }
    let n = (wa as u64 * ha as u64) as f64;
    log::info!(
        "diff {a} vs {b}: max {max}/255, mean {:.4}/255, {over} px ({:.4}%) beyond tolerance {tolerance}",
        sum as f64 / n,
        over as f64 * 100.0 / n
    );
    Ok(over == 0)
}

/// Camera coordinates in viewer stall recordings changed from f32 to f64.
fn replay_camera(line: &str, fov_y: f32) -> Option<(Camera, f32)> {
    let mut words = line.split_whitespace();
    let mut coordinate = || {
        let word = words.next()?;
        match word.len() {
            8 => Some(f32::from_bits(u32::from_str_radix(word, 16).ok()?) as f64),
            16 => Some(f64::from_bits(u64::from_str_radix(word, 16).ok()?)),
            _ => None,
        }
    };
    let pos = glam::DVec3::new(coordinate()?, coordinate()?, coordinate()?);
    let mut scalar = || u32::from_str_radix(words.next()?, 16).ok().map(f32::from_bits);
    let (yaw, pitch, clearance) = (scalar()?, scalar()?, scalar()?);
    words.next().is_none().then_some((Camera { pos, yaw, pitch, fov_y }, clearance))
}

#[test]
fn replay_reads_original_and_double_precision_camera_positions() {
    let old = "42f70000 c0000000 00000000 3f800000 bf800000 40000000";
    let new = "405ee00000000000 c000000000000000 0000000000000000 3f800000 bf800000 40000000";
    for recording in [old, new] {
        let (camera, clearance) = replay_camera(recording, 1.0).unwrap();
        assert_eq!(camera.pos.to_array(), [123.5, -2.0, 0.0]);
        assert_eq!((camera.yaw, camera.pitch, clearance), (1.0, -1.0, 2.0));
    }
    assert!(replay_camera("00", 1.0).is_none());
}

/// Scripted camera motion for regression runs: per-frame deltas of a
/// camera moving `speed` m/s at 250 fps.
fn path_camera(base: Camera, path: &str, frame: u32) -> Camera {
    let (name, speed) = match path.split_once(':') {
        Some((n, s)) => (n, s.parse().unwrap_or(40.0)),
        None => (path, 40.0f32),
    };
    let step = speed / 250.0 * frame as f32;
    let b = base.basis();
    let mut cam = base;
    // (How far it has moved is worked out in f32, as it was when the
    // camera was one, and added to where it started in f64: within the
    // window the world was built in that is the place it was - an f32
    // sum, rounded as the renderer rounds it - and a thousand kilometres
    // out it is still a smooth flight, where the sum of two f32 went in
    // steps of 6 cm.)
    let mut moved = Vec3::ZERO;
    match name {
        "strafe" => moved = b.x_axis * step,
        // walking sideways and standing still by turns, 300 frames of
        // each: what it costs to come to rest
        "stopgo" => {
            let walked = (frame / 600) * 300 + (frame % 600).min(300);
            moved = b.x_axis * (speed / 250.0 * walked as f32);
        }
        "forward" => moved = b.z_axis * step,
        "rise" => moved = Vec3::Y * step,
        "pan" => cam.yaw += 0.3f32.to_radians() * frame as f32,
        // a whip of the mouse: `speed` degrees a frame
        "turn" => cam.yaw += speed.to_radians() * frame as f32,
        // ... and then held: a turn of sixty frames, and the camera at
        // rest from there on - how long what a turn brings into view
        // takes to come right (the lake's mirror, most of all)
        "turnstop" => cam.yaw += speed.to_radians() * frame.min(60) as f32,
        // looking around while climbing: a swing of the view with the
        // camera rising `speed` m/s (parallax against a ridge line)
        "sweep" => {
            let f = frame as f32;
            cam.yaw += 0.6 * (f * 0.05).sin();
            cam.pitch += 0.12 * (f * 0.037).sin();
            moved = Vec3::Y * step + b.x_axis * step * 0.5;
        }
        "fly" => {
            // forward flight with a slow turn and a gentle weave
            let f = frame as f32;
            cam.yaw += 0.08f32.to_radians() * f;
            cam.pitch += 0.02f32.to_radians() * (f * 0.05).sin();
            moved = b.z_axis * step + b.x_axis * (f * 0.03).sin() * 0.6
                + Vec3::Y * (f * 0.02).sin() * 0.8;
        }
        other => panic!("unknown path {other} (strafe|stopgo|forward|rise|pan|turn|turnstop|sweep|fly)[:speed]"),
    }
    cam.pos += moved.as_dvec3();
    cam
}

#[allow(clippy::too_many_arguments)]
/// `--blast-test <n>`: the simulation alone, no picture. `n` great blasts
/// (the viewer's X: twelve metres) are set off one after another, a few
/// degrees apart, where the camera looks; after each the simulation is
/// stepped for two seconds of its own time, and what the steps cost is
/// said - all of a step, and the physics' and the gases' share of it. A
/// step that takes longer than the sixtieth of a second it stands for is
/// a simulation falling behind. With `--spring-at x,y,z` (and `--spring
/// <m3/s>`): a spring there, let run ten seconds before the first blast.
/// A spring where the camera looks, run for `seconds` with no window and
/// no GPU: how far the water gets, how much ground it takes, what a step
/// of it costs. With `--pour <r>`, no spring: a ball of water r metres in
/// radius let go there once, as the viewer's Y and a picture's `--pour`
/// let one go - and at the end, whether all of it is accounted for.
#[allow(clippy::too_many_arguments)]
fn spring_test(
    seconds: f32,
    m3_s: f32,
    pour: f32,
    scene: &Scene,
    cam_pos: DVec3,
    yaw_deg: f32,
    pitch_deg: f32,
) -> Result<()> {
    use voxel_sim::sheet::Sheeted;
    // (the sheets are the scene's simulation's own. Added here a second
    // time as well, every step of the simulation was two of the sheets'
    // and a spring poured twice: the figures of e90f235 - 96,000 m3 in
    // two minutes of a 400 m3/s spring - were of water running at twice
    // its speed.)
    let scene_sim::Simulated { mut sim, breaker, .. } = scene_sim::simulation(scene)?;
    anyhow::ensure!(sim.world.has_resource::<Sheeted>(), "--spring-test: this scene's simulation has no sheets for water to lie in");
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let Some((hit, _)) = breaker.look(cam_pos, Vec3::new(cy * cp, sp, sy * cp), 800.0) else {
        anyhow::bail!("nothing within 800 m of where the camera looks");
    };
    let poured = if pour > 0.0 {
        let m3 = scene_sim::pour(&mut sim.world, hit + DVec3::Y * f64::from(pour + 0.3), pour)?;
        log::info!("a ball of water of {pour} m ({m3:.2} m3) poured at {:.0},{:.0},{:.0}", hit.x, hit.y, hit.z);
        m3
    } else {
        log::info!("a spring of {m3_s} m3/s at {:.0},{:.0},{:.0}", hit.x, hit.y, hit.z);
        sim.world.resource_mut::<Sheeted>().spring([hit.x, hit.y + 0.5, hit.z], m3_s);
        0.0
    };
    let began = std::time::Instant::now();
    let steps = (seconds * 60.0) as u32;
    let (mut worst_step, mut worst_arm, mut sum_step, mut waited) = (0f32, 0f32, 0f32, 0f32);
    for k in 1..=steps {
        sim.step();
        let st = sim.world.resource::<Sheeted>().stats;
        worst_step = worst_step.max(st.step_ms);
        worst_arm = worst_arm.max(st.arm_ms);
        sum_step += st.step_ms;
        waited += st.wait_ms;
        if k % 600 == 0 || k == steps {
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            // (the lowest and the furthest the sheet has come; how deep it
            // lies, and over how many cells it is a voxel deep or more)
            let (mut low, mut far) = (f32::MAX, 0f64);
            let (mut deepest, mut voxel_deep) = (0f32, 0u32);
            let mut mid = (0f64, 0f64, 0f64);
            let tile_m = s.tile_m();
            for t in s.tiles() {
                for c in (0..voxel_sim::sheet::TILE * voxel_sim::sheet::TILE).filter(|&c| t.depth(c) > 0.0) {
                    low = low.min(t.ground(c) + t.depth(c));
                    deepest = deepest.max(t.depth(c));
                    voxel_deep += (t.depth(c) >= voxel_sim::VOXEL_M) as u32;
                    let x = t.key[0] as f64 * tile_m + (c % voxel_sim::sheet::TILE) as f64 * s.cfg.cell_m as f64;
                    let z = t.key[1] as f64 * tile_m + (c / voxel_sim::sheet::TILE) as f64 * s.cfg.cell_m as f64;
                    far = far.max(((x - hit.x).powi(2) + (z - hit.z).powi(2)).sqrt());
                    if t.depth(c) >= voxel_sim::VOXEL_M {
                        (mid.0, mid.1, mid.2) = (mid.0 + x, mid.1 + z, mid.2 + 1.0);
                    }
                }
            }
            log::info!("      (the middle of what is a voxel deep: {:.0},{:.0})", mid.0 / mid.2.max(1.0), mid.1 / mid.2.max(1.0));
            log::info!(
                "{:>4.0} s: {} tiles ({} stepped, {} of a lake taken), {} cells wet ({} a voxel deep or more, the deepest {:.2} m), {:.0} m3 lying over what any lake had, {:.0} m3 gone into the lake or the ground; the sheet reaches {:.0} m from the spring, down to {:.0} m (the spring is at {:.0}) | a step {:.2} ms, the dearest {:.1} ms | ground asked for {} times off the thread: {:.1} ms each, the dearest {:.1} ms; {} tiles let go",
                k as f32 / 60.0, st.tiles, st.awake, s.taken_tiles(), st.wet_cells, voxel_deep, deepest, s.volume() - s.released + s.returned, s.taken - s.given, far, low, hit.y,
                sum_step / k as f32, worst_step, st.asked, st.arm_ms_all / st.asked.max(1) as f32, worst_arm, st.dropped,
            );
        }
    }
    // (A run with no clock takes a tile's ground three steps after it
    // asked, waiting for it if it must - `Sheeted::waits`: the waiting
    // is no work of the simulation's thread, and is said apart.)
    let wall = began.elapsed().as_secs_f32();
    log::info!(
        "{steps} steps ({seconds:.0} s of the simulation's time) took {wall:.1} s, {:.1} s of it waiting for ground: {}",
        waited / 1e3,
        if wall - waited / 1e3 > seconds { "it fell behind" } else { "it kept up" }
    );
    if pour > 0.0 {
        // a poured ball: is all of it somewhere - lying in sheets, drunk
        // by the ground, gone into a lake - and none of it voxels?
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        let flow = sim.world.has_resource::<voxel_sim::fluid::Flow>().then(|| sim.world.resource::<voxel_sim::fluid::Flow>());
        let lying = s.volume() - s.released + s.returned;
        let into_lakes = s.taken - s.soaked - s.given;
        log::info!(
            "of the {poured:.2} m3 poured ({:.2} taken in by the sheets): {lying:.2} m3 lie in sheets, {:.2} the ground has drunk, {into_lakes:.2} has gone into the world's own water; off the books by {:.4} m3; voxels of liquid made or looked at by the liquid that runs a voxel at a time: {}",
            s.poured, s.soaked, s.volume() - s.books(),
            flow.map_or("none".to_string(), |f| format!("{} made, {} looked at", f.made(), f.awake())),
        );
        anyhow::ensure!((s.poured - poured).abs() < 1e-3 * poured.max(1.0), "{:.3} m3 of the {poured:.3} poured came to lie", s.poured);
        anyhow::ensure!((lying + s.soaked + into_lakes - poured).abs() < 0.01 * poured.max(1.0), "the poured water is not all accounted for");
    }
    Ok(())
}

/// `--sheet-bench`: what a step of the sheets costs at a lake's scale. No
/// world, no window, no GPU: a square of tiles made by hand - rolling
/// ground, a metre of liquid over every cell of it, so that all of it is
/// wet and all of it is running - stepped 600 times. 256 tiles (a
/// million columns) and 1,024 (four million) on the machine's threads,
/// and 256 on one thread alone: that last is what the kernel itself
/// costs a cell. (What it said of the step before signed faces, and of
/// that step: `Sheets::step`.)
fn sheet_bench() -> Result<()> {
    use voxel_sim::sheet::{SheetConfig, Sheets, NONE, TILE};
    const STEPS: usize = 600;
    let run = |side: i64, label: &str| {
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        let n = TILE as i64;
        // (rolling ground under it, some 0.6 m up and down: the liquid,
        // a metre deep over every cell at first, runs off the rises into
        // the hollows and stays over all of it)
        let ground = |x: i64, z: i64| {
            let (x, z) = (x as f32, z as f32);
            10.0 + 0.4 * (x / 37.0).sin() * (z / 53.0).cos() + 0.15 * (x / 7.3 + z / 11.1).sin()
        };
        for kz in 0..side {
            for kx in 0..side {
                let g: Vec<f32> = (0..n * n).map(|c| ground(kx * n + c % n, kz * n + c / n)).collect();
                s.arm([kx, kz], g, vec![NONE; TILE * TILE]);
            }
        }
        let cell = s.cfg.cell_m as f64;
        for z in 0..side * n {
            for x in 0..side * n {
                s.pour((x as f64 + 0.5) * cell, (z as f64 + 0.5) * cell, (cell * cell) as f32);
            }
        }
        let before = s.volume();
        let (mut sum, mut worst) = (0f64, 0f64);
        for _ in 0..STEPS {
            let t = std::time::Instant::now();
            s.step(1.0 / 60.0);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            sum += ms;
            worst = worst.max(ms);
        }
        let wet: u64 = s.tiles().iter().map(|t| t.wet as u64).sum();
        let cells = (side * side * n * n) as f64;
        let threads = rayon::current_num_threads();
        let mean = sum / STEPS as f64;
        log::info!(
            "{label}: {} tiles, {wet} of {cells:.0} cells wet, {} tiles stepped at the end | a step {mean:.3} ms (the dearest {worst:.2}), {:.2} ns a cell, {:.2} ns a cell a thread on {threads} | {before:.0} m3 before, {:+.4} m3 after {STEPS} steps",
            side * side,
            s.awake(),
            mean * 1e6 / cells,
            mean * 1e6 / cells * threads as f64,
            s.volume() - before,
        );
    };
    run(16, "a million columns");
    run(32, "four million columns");
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
    one.install(|| run(16, "a million columns, one thread"));
    // ... and what it costs to say what is to be drawn of four million
    // columns all moving: looked at after every step, shown anew when a
    // cell has moved an eighth of a voxel
    {
        use voxel_sim::sheet::Sheeted;
        let mut sheeted = Sheeted::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        let n = TILE as i64;
        for kz in 0..32 {
            for kx in 0..32 {
                let g: Vec<f32> = (0..n * n)
                    .map(|c| {
                        let (x, z) = ((kx * n + c % n) as f32, (kz * n + c / n) as f32);
                        10.0 + 0.4 * (x / 37.0).sin() * (z / 53.0).cos() + 0.15 * (x / 7.3 + z / 11.1).sin()
                    })
                    .collect();
                sheeted.sheets.arm([kx, kz], g, vec![NONE; TILE * TILE]);
            }
        }
        for z in 0..32 * n {
            for x in 0..32 * n {
                sheeted.sheets.pour(x as f64 + 0.5, z as f64 + 0.5, 1.0);
            }
        }
        let (mut sum, mut worst, mut anew) = (0f64, 0f64, 0u64);
        let mut last: std::collections::HashMap<[i64; 2], u64> = Default::default();
        for _ in 0..300 {
            sheeted.sheets.step(1.0 / 60.0);
            // (as after a step of the simulation: looked at, and the
            // list copied for the snapshot if it is another)
            let t = std::time::Instant::now();
            let shots = if sheeted.show() { sheeted.shown().to_vec() } else { Vec::new() };
            let ms = t.elapsed().as_secs_f64() * 1e3;
            sum += ms;
            worst = worst.max(ms);
            for s in &shots {
                if last.insert(s.key, s.version) != Some(s.version) {
                    anew += 1;
                }
            }
        }
        log::info!(
            "what is to be drawn of four million columns, all moving: {:.3} ms a step to look (the dearest {worst:.2}), {:.0} of 1,024 tiles shown anew a step",
            sum / 300.0,
            anew as f64 / 300.0
        );
    }
    // ... and of as many at rest: a metre of still water on level
    // ground, asleep - a lake that has been taken and lies at another
    // level is this, for as long as it lies
    {
        use voxel_sim::sheet::Sheeted;
        let mut sheeted = Sheeted::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        for kz in 0..32 {
            for kx in 0..32 {
                sheeted.sheets.arm([kx, kz], vec![10.0; TILE * TILE], vec![NONE; TILE * TILE]);
            }
        }
        for z in 0..32 * TILE {
            for x in 0..32 * TILE {
                sheeted.sheets.pour(x as f64 + 0.5, z as f64 + 0.5, 1.0);
            }
        }
        let mut steps = 0;
        while sheeted.sheets.awake() > 0 && steps < 600 {
            sheeted.sheets.step(1.0 / 60.0);
            sheeted.shots();
            steps += 1;
        }
        let (t, mut step_ms, mut anew) = (std::time::Instant::now(), 0f64, 0);
        for _ in 0..1000 {
            let began = std::time::Instant::now();
            sheeted.sheets.step(1.0 / 60.0);
            step_ms += began.elapsed().as_secs_f64();
            // (as after a step of the simulation: the list is made anew
            // only if `show` says it is another)
            anew += sheeted.show() as u32;
        }
        log::info!(
            "four million columns at rest ({} of 1,024 tiles stepped, {} tiles to be drawn): {:.4} ms a step to step them, {:.4} ms to see that what is handed over is as it was ({anew} lists made anew in 1,000 steps)",
            sheeted.sheets.awake(),
            sheeted.shown().len(),
            step_ms,
            t.elapsed().as_secs_f64() - step_ms,
        );
    }
    // What it costs to have tiles come and go: 1,024 armed, dry, and
    // every other one of them let go again.
    {
        let mut s = Sheets::new(SheetConfig::default());
        let t = std::time::Instant::now();
        for kz in 0..32 {
            for kx in 0..32 {
                s.arm([kx, kz], vec![10.0; TILE * TILE], vec![NONE; TILE * TILE]);
            }
        }
        let armed = t.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        for kz in 0..32 {
            for kx in (kz % 2..32).step_by(2) {
                s.drop_tile([kx, kz]);
            }
        }
        log::info!(
            "1,024 tiles armed by hand in {armed:.2} ms ({:.1} us each), 512 of them let go in {:.2} ms ({:.1} us each); {} left",
            armed * 1e3 / 1024.0,
            t.elapsed().as_secs_f64() * 1e3,
            t.elapsed().as_secs_f64() * 1e6 / 512.0,
            s.tiles().len()
        );
    }
    Ok(())
}

/// `--lake-test <seconds>`: the lake let into a crater, with no window
/// and no GPU. The nearest shore to the camera is found by the source's
/// own heights - ground a little over the lake's level with deep water
/// ten metres one way and land the other - and a crater of `radius`
/// metres blown in it, half in the lake and half in the land, as the
/// viewer's X does it. Then the simulation is stepped for `seconds`, and
/// what the lake did is said: how much ran in as a sheet, over how many
/// tiles, where its surface stands in the crater, and what the steps cost.
/// And whose the crater's water is: it fails if any of it is there
/// twice - voxels let out of the lake, or a shape flooded, where the
/// sheets have the liquid too.
#[allow(clippy::too_many_arguments)]
fn lake_test(
    seconds: f32,
    radius: f32,
    bodies: u32,
    heights: &AlpineSource,
    scene: &Scene,
    cam_pos: DVec3,
) -> Result<()> {
    use voxel_sim::sheet::Sheeted;
    let level = heights.water_level();
    // the shore: rings of places about the camera, eight metres apart
    let h = |x: f64, z: f64| heights.height_m(x, z, 1.0).0;
    let mut shore = None;
    'look: for ring in 1..600i64 {
        for k in 0..8 * ring {
            let (side, along) = (k / (2 * ring), (k % (2 * ring)) - ring);
            let (dx, dz) = match side {
                0 => (along, -ring),
                1 => (ring, along),
                2 => (-along, ring),
                _ => (-ring, -along),
            };
            let (x, z) = (cam_pos.x + dx as f64 * 8.0, cam_pos.z + dz as f64 * 8.0);
            let here = h(x, z);
            if (here - level - 0.5).abs() > 0.4 {
                continue;
            }
            for (ax, az) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let (wet, dry) = (h(x + 10.0 * ax, z + 10.0 * az), h(x - 10.0 * ax, z - 10.0 * az));
                if wet < level - 1.5 && dry > level + 0.5 && dry < level + 4.0 {
                    shore = Some((x, z, here, wet, dry));
                    break 'look;
                }
            }
        }
    }
    let Some((x, z, here, wet, dry)) = shore else {
        anyhow::bail!("no shore of the lake within 4.8 km of the camera");
    };
    let centre = DVec3::new(x, level, z);
    log::info!(
        "the lake stands at {level:.2} m; a shore at {x:.0},{z:.0} ({:.0} m from the camera): ground {here:.2} m there, {wet:.2} m ten metres out in the lake, {dry:.2} m ten metres inland. A crater of {radius} m is blown at {:.0},{:.0},{:.0}",
        ((x - cam_pos.x).powi(2) + (z - cam_pos.z).powi(2)).sqrt(),
        centre.x, centre.y, centre.z,
    );
    let scene_sim::Simulated { mut sim, library, breaker, .. } = scene_sim::simulation(scene)?;
    // (LV_BY_CLOCK: stepped sixty times a second of the clock's time, as
    // the viewer's simulation is, and as there taking ground when it has
    // come and never waiting for it. The run takes as long as it says.)
    let by_clock = std::env::var_os("LV_BY_CLOCK").is_some();
    if by_clock {
        sim.world.insert_resource(voxel_sim::runner::RealTime);
    }
    // (a second of nothing first: the simulation as it stands by a lake)
    for _ in 0..60 {
        sim.step();
    }
    breaker.dig(centre, radius, 22.0, 240);
    for change in breaker.fallen(true) {
        change.apply(&mut sim.world);
    }
    let began = std::time::Instant::now();
    let steps = (seconds * 60.0) as u32;
    let (mut sum_sheet, mut worst_sheet, mut sum_all, mut worst_all, mut late, mut waited) = (0f32, 0f32, 0f32, 0f32, 0u32, 0f32);
    let (mut phys_sum, mut phys_worst) = (0f32, 0f32);
    let (mut most_tiles, mut most_awake, mut most_wet) = (0u32, 0u32, 0u32);
    // (the most tiles of the lake that were the simulation's at once, how
    // far from the crater the furthest of them was, and the dearest step
    // of the sheets while any were)
    let (mut most_taken, mut far_taken, mut peak_ms) = (0usize, 0f64, 0f32);
    // (how the crater's water stands: over its middle, and over a place
    // well inside its landward half)
    let inland = {
        let (ax, az) = [(1.0f64, 0.0f64), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
            .into_iter()
            .max_by(|a, b| h(x + 10.0 * a.0, z + 10.0 * a.1).total_cmp(&h(x + 10.0 * b.0, z + 10.0 * b.1)))
            .unwrap();
        (x + 0.5 * radius as f64 * ax, z + 0.5 * radius as f64 * az)
    };
    for k in 1..=steps {
        let t = std::time::Instant::now();
        for change in breaker.fallen(false) {
            change.apply(&mut sim.world);
        }
        // (`--bodies <n>`: five seconds after the blast, with the lake
        // running in, so many bodies of every kind there is are let
        // fall into the crater - crates, logs and planks that float,
        // stones and boulders that sink: what bodies in a sheet cost)
        if bodies > 0 && k == 300 {
            scene_sim::drop_heap(&mut sim.world, bodies, glam::DVec3::new(x, level + 3.0, z));
        }
        sim.step();
        let st = sim.world.resource::<Sheeted>().stats;
        let ms = t.elapsed().as_secs_f32() * 1e3 - st.wait_ms;
        {
            let p = sim.world.resource::<voxel_sim::physics::PhysStats>();
            phys_sum += p.step_ms;
            phys_worst = phys_worst.max(p.step_ms);
        }
        if by_clock {
            let due = std::time::Duration::from_secs_f64(k as f64 / 60.0);
            if let Some(left) = due.checked_sub(began.elapsed()) {
                std::thread::sleep(left);
            }
        }
        sum_sheet += st.step_ms;
        worst_sheet = worst_sheet.max(st.step_ms);
        sum_all += ms;
        worst_all = worst_all.max(ms);
        late += (ms > 1000.0 / 60.0) as u32;
        waited += st.wait_ms;
        most_tiles = most_tiles.max(st.tiles);
        most_awake = most_awake.max(st.awake);
        most_wet = most_wet.max(st.wet_cells);
        let (taken, far) = {
            let s = &sim.world.resource::<Sheeted>().sheets;
            let tile_m = s.tile_m();
            let far = s.tiles().iter().filter(|t| t.loose()).map(|t| {
                // (to the nearest point of the tile)
                let (dx, dz) = (
                    (t.key[0] as f64 * tile_m - x).max(x - (t.key[0] + 1) as f64 * tile_m).max(0.0),
                    (t.key[1] as f64 * tile_m - z).max(z - (t.key[1] + 1) as f64 * tile_m).max(0.0),
                );
                (dx * dx + dz * dz).sqrt()
            });
            (s.taken_tiles(), far.fold(0.0, f64::max))
        };
        most_taken = most_taken.max(taken);
        far_taken = far_taken.max(far);
        if taken > 0 {
            peak_ms = peak_ms.max(st.step_ms);
        }
        if std::env::var_os("LV_SHEET_SAY").is_some() && st.step_ms > 3.0 {
            log::info!("      (step {k}: the sheets took {:.1} ms - {:.1} taking in ground, {:.1} the step itself - {} tiles, {} stepped, {taken} taken)", st.step_ms, st.in_ms, st.run_ms, st.tiles, st.awake);
        }
        let say = k == steps || if k <= 600 { k % 60 == 0 } else { k % 600 == 0 };
        if say {
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            let at = |p: (f64, f64)| s.surface_at(p.0, p.1).map_or("none".to_string(), |v| format!("{:+.2} m", v as f64 - level));
            let flow = sim.world.has_resource::<voxel_sim::fluid::Flow>().then(|| sim.world.resource::<voxel_sim::fluid::Flow>());
            log::info!(
                "{:>4.0} s: {} tiles ({} stepped, {taken} of the lake taken, to {far:.0} m off), {} cells wet, {:.0} m3 over what the lake had there ({:.0} given by what of it is held, {:.0} gone back into that or the ground; {:.0} taken with its tiles, {:.0} given back with them, {:.1} written off); over the crater's middle the surface is at {} of the lake's level, inland in it {} | a step of the sheets {:.2} ms (the dearest {:.1}), of all the simulation {:.2} ms (the dearest {:.1}, {late} over a sixtieth of a second) | ground asked for {} times off the thread ({} cells), {:.1} ms each, the dearest {:.1}{}",
                k as f32 / 60.0, st.tiles, st.awake, st.wet_cells, s.volume() - s.released + s.returned, s.given, s.taken, s.released, s.returned, s.written_off, at((x, z)), at(inland),
                sum_sheet / k as f32, worst_sheet, sum_all / k as f32, worst_all,
                st.asked, st.asked_cells, st.arm_ms_all / st.asked.max(1) as f32, st.arm_ms,
                flow.map_or(String::new(), |f| format!(" | a voxel at a time: {} voxels made, {} hollows filling, {} looked at still; {} times room was left to the sheets, {} voxels handed to them", f.made(), f.floods(), f.awake(), f.stood, f.handed)),
            );
            // (what is still stepped, once it is few: why is it not at rest?)
            if std::env::var_os("LV_SHEET_SAY").is_some() && st.awake > 0 && st.awake <= 4 {
                log::info!("      awake:{}", s.say_awake());
            }
            // (LV_SHEET_SAY=2: which tiles of the lake are the simulation's now)
            if std::env::var("LV_SHEET_SAY").is_ok_and(|v| v == "2") && taken > 0 {
                let keys: Vec<String> = s.tiles().iter().filter(|t| t.loose()).map(|t| format!("{},{}:{}/{}", t.key[0], t.key[1], t.held_cells(), t.body_cells())).collect();
                log::info!("      taken (tile: cells held / of the body): {}", keys.join(" "));
            }
        }
    }
    let wall = began.elapsed().as_secs_f32();
    let st = sim.world.resource::<Sheeted>().stats;
    if std::env::var_os("LV_SHEET_SAY").is_some() {
        log::info!("awake at the end:{}", sim.world.resource::<Sheeted>().sheets.say_awake());
        log::info!("taken at the end:{}", sim.world.resource::<Sheeted>().sheets.say_taken());
    }
    log::info!(
        "at the most {most_tiles} tiles, {most_awake} stepped, {most_wet} cells wet; at the end {} tiles, {} stepped, {} let go",
        st.tiles, st.awake, st.dropped,
    );
    log::info!(
        "of the lake, at the most {most_taken} tiles were the simulation's at once, the furthest {far_taken:.0} m from the crater; the dearest step of the sheets while any were: {peak_ms:.2} ms; at the end {} are, and {} have cells the crater was dug out of (the simulation's for good)",
        sim.world.resource::<Sheeted>().sheets.taken_tiles(),
        sim.world.resource::<Sheeted>().sheets.dug_tiles(),
    );
    // One water, one owner: is any of the crater's water there twice -
    // as voxels let out of the lake a voxel at a time, or a shape
    // flooded, where the sheets have it too? (Before the two were told
    // of each other: 2,097,152 voxels - all that may ever be made - and
    // the same 4,070 m3 again in the sheets.)
    let once = if sim.world.has_resource::<voxel_sim::fluid::Flow>() {
        let flow = sim.world.resource::<voxel_sim::fluid::Flow>();
        let sheeted = sim.world.resource::<Sheeted>();
        let twice = flow.twice(&mut sim.world.resource_mut::<voxel_sim::voxels::WorldVoxels>(), &sheeted);
        let s = &sheeted.sheets;
        let v3 = (voxel_sim::VOXEL_M as f64).powi(3);
        log::info!(
            "the crater's water: {:.0} m3 in sheets over what the lake had there, at {} of the lake's level over its middle; {:.2} m3 in {} voxels let out of the lake a voxel at a time, {twice} of them where the sheets have the liquid too; {} hollows flooded as shapes; {:.2} m3 in {} loose voxels handed to the sheets; room left to the sheets {} times",
            s.volume() - s.released + s.returned,
            s.surface_at(x, z).map_or("none".to_string(), |h| format!("{:+.2} m", h as f64 - level)),
            flow.made() as f64 * v3, flow.made(), flow.flooded(), flow.handed as f64 * v3, flow.handed, flow.stood,
        );
        twice == 0 && flow.flooded() == 0
    } else {
        true
    };
    anyhow::ensure!(once, "water was made twice in the crater");
    if bodies > 0 {
        // the bodies let fall into the crater: where they are now, and
        // what they cost
        let (poses, sleeps, soaks) = (
            sim.world.read::<voxel_sim::physics::Pose>(),
            sim.world.read::<voxel_sim::physics::Sleep>(),
            sim.world.read::<voxel_sim::physics::Soak>(),
        );
        let sheeted = sim.world.resource::<Sheeted>();
        let (mut afloat, mut sunk, mut dry, mut asleep, mut in_sheet) = (0, 0, 0, 0, 0);
        for (e, _) in poses.iter() {
            let soak = soaks.get(e).copied().unwrap_or_default();
            asleep += sleeps.get(e).is_some_and(|s| s.asleep) as u32;
            in_sheet += soak.sheet as u32;
            // (under: all of it in liquid; afloat: some of it)
            if soak.part > 0.98 {
                sunk += 1;
            } else if soak.part > 0.05 {
                afloat += 1;
            } else {
                dry += 1;
            }
        }
        // (and which of them are awake still, by kind)
        let mut awake: Vec<String> = Vec::new();
        // (LV_BODIES_SAY: each one that is awake, where and how it goes -
        // a tile of snow hopping on the water, as it was, shows here)
        if std::env::var_os("LV_BODIES_SAY").is_some() {
            let vels = sim.world.read::<voxel_sim::physics::Velocity>();
            for (e, pose) in poses.iter() {
                if sleeps.get(e).is_some_and(|s| !s.asleep) {
                    log::info!(
                        "      awake: at {:.2},{:.3},{:.2} (the liquid's surface there: {:?}), going {:?}, {:?}",
                        pose.pos.x, pose.pos.y, pose.pos.z, sheeted.sheets.surface_at(pose.pos.x, pose.pos.z), vels.get(e), soaks.get(e),
                    );
                }
            }
        }
        {
            let kinds = sim.world.read::<voxel_sim::physics::RigidBody>();
            let mut names: Vec<(&String, &u32)> = library.by_name.iter().collect();
            names.sort();
            for (name, &model) in names {
                let n = kinds.iter().filter(|(e, b)| b.model == model && sleeps.get(*e).is_some_and(|s| !s.asleep)).count();
                if n > 0 {
                    awake.push(format!("{n} {name}"));
                }
            }
        }
        log::info!(
            "{} bodies are left of the {bodies} let fall into the crater and what the blast broke: {afloat} afloat, {sunk} under water, {dry} dry; {asleep} asleep (awake still: {}), {in_sheet} with a sheet's liquid about them; water shouldered aside {} times | the bodies' step {:.3} ms (the dearest {phys_worst:.1})",
            poses.len(), if awake.is_empty() { "none".to_string() } else { awake.join(", ") }, sheeted.sheets.shoulders, phys_sum / steps.max(1) as f32,
        );
    }
    if by_clock {
        log::info!(
            "{steps} steps by the clock ({seconds:.0} s), never waiting for ground: {late} of them took longer than the sixtieth of a second they stand for"
        );
        return Ok(());
    }
    log::info!(
        "{steps} steps ({seconds:.0} s of the simulation's time) took {wall:.1} s, {:.1} s of it waiting for ground: {}",
        waited / 1e3,
        if wall - waited / 1e3 > seconds { "it fell behind" } else { "it kept up" }
    );
    Ok(())
}

/// `--hang-test`: the simulation alone, no picture. Where the camera
/// looks, the things a dig may leave hanging are set up by hand and
/// undermined, one after another, and each has to come down:
/// a lump of the ground cut round (a small dig beside it); a standing
/// tree with the ground dug from under its foot, its trunk untouched;
/// one cut through above its foot; and a heap put on the ground with a
/// post on it - what a heap of rubble and a fallen trunk are once they
/// are written back - with the ground dug from under the heap.
fn hang_test(
    scene: &Scene,
    edits: Arc<voxel_engine::edit::Edited>,
    cam_pos: DVec3,
    yaw_deg: f32,
    pitch_deg: f32,
) -> Result<()> {
    // (what the heap and the post of the last thing set up are made of:
    // the scene's own earth and wood, by their names)
    let named = |name: &str| scene.material(name).ok_or_else(|| anyhow::anyhow!("--hang-test: this scene has no material \"{name}\" to set up a heap and a post of"));
    let (earth, wood) = (named("dirt")?, named("bark")?);
    let scene_sim::Simulated { mut sim, breaker, .. } = scene_sim::simulation(scene)?;
    anyhow::ensure!(sim.world.has_resource::<voxel_sim::rubble::Census>(), "--hang-test: this scene's simulation has no rubble for what comes down to be");
    let phase = *sim.world.resource::<voxel_sim::voxels::WorldVoxels>().phases();
    let v = f64::from(VOXEL_SIZE_M);
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let Some((hit, _)) = breaker.look(cam_pos, Vec3::new(cy * cp, sp, sy * cp), 600.0) else {
        anyhow::bail!("nothing within 600 m of where the camera looks");
    };
    let solid = |p: [i64; 3]| {
        let m = edits.voxel(p);
        m != 0 && phase[m as usize] == voxel_sim::voxels::Phase::Solid
    };
    // (solid voxels of the box `lo..=hi`)
    let count = |lo: [i64; 3], hi: [i64; 3]| {
        let mut n = 0usize;
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    n += solid([x, y, z]) as usize;
                }
            }
        }
        n
    };
    // (a dig, and the simulation stepped for `seconds`: the pieces and
    // the whole things that came loose in that time)
    let dig = |sim: &mut voxel_sim::app::Sim, at: DVec3, radius: f32, seconds: f32| -> (usize, usize) {
        breaker.dig(at, radius, 3.0, 96);
        let (mut pieces, mut wholes) = (0, 0);
        let until = std::time::Instant::now() + std::time::Duration::from_secs_f32(1.5);
        let mut step = 0;
        while step < (seconds * 60.0) as u32 {
            let changes = breaker.fallen(false);
            for change in changes {
                if change.dug.is_none() {
                    pieces += change.models.len();
                    wholes += change.wholes;
                }
                change.apply(&mut sim.world);
            }
            sim.step();
            step += 1;
            // (the dig is a thread's work, and so is the working out of
            // where a fallen tree lies: the steps wait for them here,
            // where a second of them is a few milliseconds)
            let working = sim.world.read::<voxel_sim::rubble::Fallen>().iter().any(|(_, f)| f.stage == 1);
            if working || std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        (pieces, wholes)
    };
    let mut failed = 0;
    let mut say = |ok: bool, what: String| {
        failed += !ok as u32;
        log::info!("{}: {what}", if ok { "ok" } else { "FAILED" });
    };
    let h = [hit.x, hit.y, hit.z].map(|c| (c / v).floor() as i64);

    // 1. A lump of the ground two metres each way, the top of it the
    // hillside, cut round: a pit six metres square about it and a metre
    // deeper. It hangs in the pit, joined to nothing.
    {
        let (lump_lo, lump_hi) = ([h[0] - 16, h[1] - 40, h[2] - 16], [h[0] + 15, h[1] + 23, h[2] + 15]);
        let (pit_lo, pit_hi) = ([h[0] - 48, h[1] - 56, h[2] - 48], [h[0] + 47, h[1] + 55, h[2] + 47]);
        edits.edit(|l| {
            for z in pit_lo[2]..=pit_hi[2] {
                for y in pit_lo[1]..=pit_hi[1] {
                    for x in pit_lo[0]..=pit_hi[0] {
                        let p = [x, y, z];
                        if (0..3).any(|a| p[a] < lump_lo[a] || p[a] > lump_hi[a]) {
                            l.set(p, 0);
                        }
                    }
                }
            }
        });
        voxel_sim::physics::world_changed(&mut sim.world, pit_lo, pit_hi);
        let before = count(lump_lo, lump_hi);
        // (a spadeful taken beside it, a voxel short of touching it)
        let beside = DVec3::new((h[0] - 16 - 17) as f64 * v, (h[1] - 12) as f64 * v, h[2] as f64 * v);
        let (pieces, _) = dig(&mut sim, beside, 1.0, 8.0);
        let after = count([lump_lo[0], h[1] - 30, lump_lo[2]], lump_hi);
        say(
            before > 20_000 && pieces > 0 && after == 0,
            format!("a lump of the ground cut round ({before} solid voxels of it): a dig beside it brought it down in {pieces} pieces, and {after} voxels of it are left where it hung"),
        );
    }

    // 2 and 3. Standing trees: the nearest two of the world's models
    // that are some metres high, each found by a block of its own and
    // followed down its trunk to its foot.
    let block = edits.instance_block();
    let prefabs = edits.prefabs();
    let ground = |p: [i64; 3]| {
        let o = p.map(|c| c.div_euclid(4) * 4);
        (edits.grounded(o) >> ((p[0] - o[0]) + 4 * (p[1] - o[1]) + 16 * (p[2] - o[2]))) & 1 != 0
    };
    let mut feet: Vec<[i64; 3]> = Vec::new();
    if block > 0 {
        let mut seen: Vec<(u32, [i64; 3])> = Vec::new();
        let b0 = h.map(|c| c.div_euclid(block));
        'look: for ring in 6..40i64 {
            for dz in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring {
                        continue;
                    }
                    for dy in -28..=28i64 {
                        let o = [(b0[0] + dx) * block, (b0[1] + dy) * block, (b0[2] + dz) * block];
                        let Some(inst) = edits.instance_at(o) else { continue };
                        let corner = [0, 1, 2].map(|a| o[a] - inst.block[a] as i64 * block);
                        let dims = prefabs[inst.prefab as usize].dims().map(|d| d as i64 * block);
                        if seen.contains(&(inst.prefab, corner)) || dims[1] < 160 {
                            continue;
                        }
                        seen.push((inst.prefab, corner));
                        // (its trunk: something solid that is not ground
                        // about the middle of it, a metre and a half up)
                        let mid = [corner[0] + dims[0] / 2, corner[1] + 24, corner[2] + dims[2] / 2];
                        let near = (-8..8i64).flat_map(|z| (-8..8i64).map(move |x| (x, z)));
                        let trunk = near.map(|(x, z)| [mid[0] + x, mid[1], mid[2] + z]).find(|p| solid(*p) && !ground(*p));
                        let Some(mut p) = trunk else { continue };
                        while solid([p[0], p[1] - 1, p[2]]) && !ground([p[0], p[1] - 1, p[2]]) {
                            p[1] -= 1;
                        }
                        if ground([p[0], p[1] - 1, p[2]]) && feet.iter().all(|f| (f[0] - p[0]).abs() + (f[2] - p[2]).abs() > 200) {
                            feet.push(p);
                            if feet.len() == 2 {
                                break 'look;
                            }
                        }
                    }
                }
            }
        }
    }
    for (k, foot) in feet.iter().enumerate() {
        let at = DVec3::new((foot[0] as f64 + 0.5) * v, foot[1] as f64 * v, (foot[2] as f64 + 0.5) * v);
        // (solid voxels of its trunk from 2 to 5 metres up: what is
        // above any of these digs)
        let trunk = || count([foot[0] - 8, foot[1] + 32, foot[2] - 8], [foot[0] + 8, foot[1] + 79, foot[2] + 8]);
        let written = sim.world.resource::<voxel_sim::rubble::Census>().written[1];
        let before = trunk();
        let (what, wholes) = if k == 0 {
            // The ground it stands on cut round, its trunk untouched: a
            // lump two metres square with the tree on it, in a pit six
            // metres square (of the ground only: the tree is left).
            let (lump_lo, lump_hi) = ([foot[0] - 16, foot[1] - 40, foot[2] - 16], [foot[0] + 15, foot[1] + 63, foot[2] + 15]);
            let (pit_lo, pit_hi) = ([foot[0] - 48, foot[1] - 56, foot[2] - 48], [foot[0] + 47, foot[1] + 63, foot[2] + 47]);
            let mut gone: Vec<[i64; 3]> = Vec::new();
            for z in (pit_lo[2]..=pit_hi[2]).step_by(4) {
                for y in (pit_lo[1]..=pit_hi[1]).step_by(4) {
                    for x in (pit_lo[0]..=pit_hi[0]).step_by(4) {
                        let o = [x, y, z].map(|c| c.div_euclid(4) * 4);
                        let mask = edits.grounded(o);
                        for bit in (0..64i64).filter(|b| (mask >> b) & 1 != 0) {
                            let p = [o[0] + (bit & 3), o[1] + ((bit >> 2) & 3), o[2] + (bit >> 4)];
                            if (0..3).all(|a| p[a] >= pit_lo[a] && p[a] <= pit_hi[a]) && (0..3).any(|a| p[a] < lump_lo[a] || p[a] > lump_hi[a]) {
                                gone.push(p);
                            }
                        }
                    }
                }
            }
            edits.edit(|l| {
                for p in &gone {
                    l.set(*p, 0);
                }
            });
            voxel_sim::physics::world_changed(&mut sim.world, pit_lo, pit_hi);
            let beside = DVec3::new((foot[0] - 16 - 17) as f64 * v, (foot[1] - 12) as f64 * v, foot[2] as f64 * v);
            ("the ground it stands on cut round and a dig made beside that", dig(&mut sim, beside, 1.0, 20.0).1)
        } else {
            // (through its trunk: a ball of a metre and a half about its foot)
            ("cut through at its foot", dig(&mut sim, at, 1.5, 20.0).1)
        };
        let after = trunk();
        let lain = sim.world.resource::<voxel_sim::rubble::Census>().written[1] - written;
        say(
            before > 0 && wholes == 1 && after == 0 && lain == 1,
            format!("a standing tree, {what}: {wholes} came down whole; of {before} voxels of its trunk from two to five metres up {after} still stand; {lain} lay still and was written into the world"),
        );
    }
    if feet.len() < 2 {
        say(false, format!("{} standing trees found to try", feet.len()));
    }

    // 4. What has been written back, undermined: a heap of earth a metre
    // and a half each way put on the ground, a post four metres high on
    // it - neither is the ground, nor one of the world's models.
    {
        let c = [h[0] + 320, 0, h[2]];
        let from = DVec3::new(c[0] as f64 * v, hit.y + 80.0, c[2] as f64 * v);
        if let Some((top, _)) = breaker.look(from, -Vec3::Y, 300.0) {
            let y = (top.y / v).floor() as i64 + 1;
            let (heap_lo, heap_hi) = ([c[0] - 12, y - 4, c[2] - 12], [c[0] + 11, y + 23, c[2] + 11]);
            let (post_lo, post_hi) = ([c[0] - 2, y + 24, c[2] - 2], [c[0] + 1, y + 87, c[2] + 1]);
            let mut put: Vec<([i64; 3], u8)> = Vec::new();
            for (lo, hi, m) in [(heap_lo, heap_hi, earth), (post_lo, post_hi, wood)] {
                for z in lo[2]..=hi[2] {
                    for yy in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            if m == wood || !solid([x, yy, z]) {
                                put.push(([x, yy, z], m));
                            }
                        }
                    }
                }
            }
            edits.edit(|l| {
                for (p, m) in &put {
                    l.set(*p, *m);
                }
            });
            voxel_sim::physics::world_changed(&mut sim.world, heap_lo, post_hi);
            let before = count(post_lo, post_hi);
            // (a ball of three metres whose top is a quarter of a metre
            // up in the heap: on a hillside that leaves the heap its
            // uphill edge to lie on, and nothing else)
            let under = DVec3::new(c[0] as f64 * v, (y + 4) as f64 * v - 3.0, c[2] as f64 * v);
            let (pieces, _) = dig(&mut sim, under, 3.0, 12.0);
            // (the post is gone from the air; of the heap, what lies
            // there now may be pieces of it come to rest on the lip)
            let after = count(post_lo, post_hi);
            say(
                before == 4 * 4 * 64 && pieces > 0 && after == 0,
                format!("a heap put on the ground with a post on it, all but an edge of the heap's bed dug away: they came down in {pieces} pieces, and {after} voxels of the post are left where it stood"),
            );
        } else {
            say(false, "no ground found to put a heap on".into());
        }
    }

    // ... and when all of it has come to rest
    for _ in 0..900 {
        for change in breaker.fallen(false) {
            change.apply(&mut sim.world);
        }
        sim.step();
    }
    let census = sim.world.resource::<voxel_sim::rubble::Census>();
    let hang = breaker.settled().map_or([0, 0], |s| s.hanging(&edits, &phase));
    let p = *sim.world.resource::<voxel_sim::physics::PhysStats>();
    say(
        census.moving == [0, 0] && census.unheld == [0, 0] && hang == [0, 0],
        format!(
            "written into the world: {} pieces and {} whole things; {:?} of them moving, {:?} with nothing under them, {:?} hang now; {} bodies are left ({} awake)",
            census.written[0], census.written[1], census.moving, census.unheld, hang, p.bodies, p.awake
        ),
    );
    drop(census);
    drop(say);
    anyhow::ensure!(failed == 0, "{failed} of the things set up were left hanging");
    Ok(())
}

fn blast_test(
    n: u32,
    scene: &Scene,
    edits: Arc<voxel_engine::edit::Edited>,
    cam_pos: DVec3,
    yaw_deg: f32,
    pitch_deg: f32,
    spring: Option<(DVec3, f32)>,
) -> Result<()> {
    let scene_sim::Simulated { mut sim, breaker, .. } = scene_sim::simulation(scene)?;
    anyhow::ensure!(sim.world.has_resource::<voxel_sim::rubble::Census>(), "--blast-test: this scene's simulation has no rubble for what a blast breaks to be");
    // (`--spring-at x,y,z` with it: a spring there, of `--spring` cubic
    // metres a second, let run for ten seconds before the first blast -
    // set uphill of where the camera looks, the blasts go off in its
    // stream: what the bodies cost that feel the sheet, and the craters
    // whose ground the sheet has to learn again. Those ten seconds are
    // not counted.)
    if let Some((at, m3_s)) = spring {
        scene_sim::spring(&mut sim.world, at, m3_s);
        for _ in 0..600 {
            sim.step();
        }
        let st = sim.world.resource::<voxel_sim::sheet::Sheeted>().stats;
        log::info!("a spring of {m3_s} m3/s at {:.0},{:.0},{:.0}, ten seconds on: {} tiles, {} cells wet", at.x, at.y, at.z, st.tiles, st.wet_cells);
    }
    let began = std::time::Instant::now();
    let mut steps_all = 0u32;
    // (the most bodies there were at once - what is drawn - and of them
    // the most that were things come down whole; and how many steps in
    // all took longer than the sixtieth of a second they stand for)
    let (mut bodies_most, mut wholes_most, mut late_all) = (0u32, 0usize, 0u32);
    let mut waited = 0f32;
    // (... and for digs' threads: see where)
    let mut dug_wait = 0f32;
    // (every piece that broke off and was made a body, and every whole
    // thing: each is to be written into the world in the end)
    let (mut pieces_all, mut wholes_all) = (0usize, 0usize);
    let (mut all_ms, mut phys_all, mut sheet_all, mut sheet_most, mut sheeted_most) = (0f32, 0f32, 0f32, 0f32, 0usize);
    let mut run = |sim: &mut voxel_sim::app::Sim, breaker: &scene_sim::Breaker, steps: u32, what: &str| {
        let (mut worst, mut total, mut late, mut phys_most, mut gas_most) = (0f32, 0f32, 0u32, 0f32, 0f32);
        // (the grids of gas that are shown: what making them took at
        // the most, and in all)
        let (mut shown_most, mut shown_all, mut shown_was) = (0f32, 0f32, -1f32);
        let (mut landed, mut loose) = (0usize, 0usize);
        // (of the dearest step: the chunks of the world it asked for,
        // and how long taking in what had come loose took of it)
        let mut dearest = (0u64, 0f32);
        for i in 0..steps {
            // (A dig is a thread's work, some tenths of a second by the
            // clock, and these steps do not wait for the clock. While a
            // blast let its smoke out the moment it was asked for, the
            // steps had that to do and the dig landed some dozens of
            // them late; with the smoke let out by the dig's own change
            // there was nothing to step, 840 steps were through in no
            // time at all, and the test blasted nothing. So a third of a
            // second of steps after a dig is asked for, it is waited
            // for - as long by the simulation's time as a large dig
            // takes by the clock - and the wait is not counted.)
            let w = std::time::Instant::now();
            let changes = breaker.fallen(i + 1 == steps.min(20));
            dug_wait += w.elapsed().as_secs_f32() * 1e3;
            let t = std::time::Instant::now();
            for change in changes {
                landed += change.models.len();
                loose += change.wholes;
                change.apply(&mut sim.world);
            }
            let took_in = t.elapsed().as_secs_f32() * 1e3;
            let built = sim.world.resource::<voxel_sim::voxels::WorldVoxels>().built;
            sim.step();
            // (What a step of a run with no clock waits for the ground
            // under liquid is not the simulation's work - by the clock
            // it does not wait: `Sheeted::waits`. A blast asks whether a
            // lake lies by its crater, on other threads.)
            let waits = if sim.world.has_resource::<voxel_sim::sheet::Sheeted>() { sim.world.resource::<voxel_sim::sheet::Sheeted>().stats.wait_ms } else { 0.0 };
            waited += waits;
            let ms = t.elapsed().as_secs_f32() * 1e3 - waits;
            if ms > worst {
                dearest = (sim.world.resource::<voxel_sim::voxels::WorldVoxels>().built - built, took_in);
            }
            worst = worst.max(ms);
            total += ms;
            late += (ms > 1000.0 / 60.0) as u32;
            late_all += (ms > 1000.0 / 60.0) as u32;
            bodies_most = bodies_most.max(sim.world.resource::<voxel_sim::physics::PhysStats>().bodies);
            wholes_most = wholes_most.max(sim.world.read::<voxel_sim::rubble::Fallen>().len());
            phys_most = phys_most.max(sim.world.resource::<voxel_sim::physics::PhysStats>().step_ms);
            let g = scene_sim::gas_stats(&sim.world);
            gas_most = gas_most.max(g.step_ms);
            shown_most = shown_most.max(g.shown_ms);
            // (made again when it is another figure: every other step)
            if g.shown_ms != shown_was {
                shown_all += g.shown_ms;
                shown_was = g.shown_ms;
            }
            // (all the run through: the bodies' share and the sheets',
            // and the most bodies that had a sheet's liquid about them)
            all_ms += ms;
            phys_all += sim.world.resource::<voxel_sim::physics::PhysStats>().step_ms;
            if sim.world.has_resource::<voxel_sim::sheet::Sheeted>() {
                let st = sim.world.resource::<voxel_sim::sheet::Sheeted>().stats;
                sheet_all += st.step_ms;
                sheet_most = sheet_most.max(st.step_ms);
            }
            sheeted_most = sheeted_most.max(sim.world.read::<voxel_sim::physics::Soak>().iter().filter(|(_, s)| s.sheet).count());
        }
        steps_all += steps;
        pieces_all += landed;
        wholes_all += loose;
        let p = *sim.world.resource::<voxel_sim::physics::PhysStats>();
        let g = scene_sim::gas_stats(&sim.world);
        log::info!(
            "{what}: {steps} steps, {:.2} ms a step, the dearest {worst:.1} ms ({} chunks asked for in it, {:.1} ms taking in what came loose), {late} over a sixtieth of a second | physics at most {phys_most:.1} ms, gases {gas_most:.1} ms and their grids to show {shown_most:.1} ms ({:.2} ms a step) | {} bodies ({} awake), {} contacts, {} chunks held, {} puffs over {} cells | {landed} pieces and {loose} whole things came loose",
            total / steps.max(1) as f32, dearest.0, dearest.1, shown_all / steps.max(1) as f32, p.bodies, p.awake, p.contacts, p.chunks, g.volumes, g.cells,
        );
    };
    // (each blast: its middle and its radius, voxels)
    let mut blasts: Vec<([f64; 3], f64)> = Vec::new();
    for k in 0..n {
        let yaw = (yaw_deg + (k as f32 - (n as f32 - 1.0) * 0.5) * 7.0).to_radians();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        let dir = Vec3::new(yaw.cos() * cp, sp, yaw.sin() * cp);
        let Some((hit, _)) = breaker.look(cam_pos, dir, 600.0) else {
            log::warn!("blast {}: nothing within 600 m that way", k + 1);
            continue;
        };
        // (its dust and smoke are let out with its change: `Change::apply`)
        breaker.dig(hit, 12.0, 22.0, 240);
        blasts.push(((hit / f64::from(VOXEL_SIZE_M)).to_array(), (12.0 / VOXEL_SIZE_M) as f64));
        // (LV_BLAST_STEPS: so many steps from one blast to the next, not
        // two seconds of them - 20 is three blasts a second. A dig is a
        // thread's work, some tenths of a second of the clock's time,
        // and here the steps do not wait for the clock: its pieces come
        // as many steps late as the steps are quick.)
        let between = std::env::var("LV_BLAST_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
        run(&mut sim, &breaker, between, &format!("blast {} at {:.0},{:.0},{:.0}", k + 1, hit.x, hit.y, hit.z));
    }
    run(&mut sim, &breaker, 600, "ten seconds on");
    let wall = began.elapsed().as_secs_f32();
    let (late_timed, steps_timed) = (late_all, steps_all);
    // ... and, not timed: every dig heard out, and every body let come
    // to rest (a minute at the most), for the count of what became of
    // them.
    let mut more = 0;
    loop {
        for change in breaker.fallen(more == 0) {
            pieces_all += change.models.len();
            wholes_all += change.wholes;
            change.apply(&mut sim.world);
        }
        if more >= 3600 || (more >= 60 && sim.world.read::<voxel_sim::physics::RigidBody>().is_empty()) {
            break;
        }
        sim.step();
        more += 1;
        // (the working out of where a fallen tree lies is a thread's)
        if sim.world.read::<voxel_sim::rubble::Fallen>().iter().any(|(_, f)| f.stage == 1) {
            std::thread::sleep(std::time::Duration::from_micros(500));
        }
    }
    let mut failed: Vec<String> = Vec::new();
    {
        let (poses, sleeps, bodies) = (
            sim.world.read::<voxel_sim::physics::Pose>(),
            sim.world.read::<voxel_sim::physics::Sleep>(),
            sim.world.read::<voxel_sim::physics::RigidBody>(),
        );
        let fallen = sim.world.read::<voxel_sim::rubble::Fallen>();
        log::info!(
            "{:.1} s more, not timed, and {} bodies are left ({} of them things that came down whole); the edit layer holds {:?} (chunks, of mixed materials, shapes)",
            more as f32 / 60.0,
            bodies.len(),
            fallen.len(),
            edits.read(|l| l.size()),
        );
        for (e, b) in bodies.iter().take(12) {
            let (Some(p), Some(s)) = (poses.get(e), sleeps.get(e)) else { continue };
            let v = sim.world.get::<voxel_sim::physics::Velocity>(e).map_or((0.0, 0.0), |v| (v.lin.length(), v.ang.length()));
            // (how it lies, and whether a dig is still afoot about it)
            let lies = voxel_sim::physics::lies(&mut sim.world.resource_mut::<voxel_sim::voxels::WorldVoxels>(), p, &b.shape);
            let at = [p.pos.x, p.pos.y, p.pos.z].map(|c| (c / VOXEL_SIZE_M as f64) as i64);
            let afoot = edits.afoot(at.map(|c| c - 16), at.map(|c| c + 16));
            let rubble = sim.world.get::<voxel_sim::rubble::Rubble>(e).map(|r| (r.asleep_s, r.age_s));
            log::info!("    it lies {lies:?}; a dig afoot there: {afoot}; as rubble (seconds still, seconds old): {rubble:?}");
            log::info!(
                "  left: {} at {:.1},{:.1},{:.1}, {}, going {:.2} m/s and turning {:.2} rad/s{}",
                if b.model >= voxel_engine::bodies::PREFAB_BASE { "a tree" } else { "a piece" },
                p.pos.x,
                p.pos.y,
                p.pos.z,
                if s.asleep { "asleep" } else { "awake" },
                v.0,
                v.1,
                fallen.get(e).map_or(String::new(), |f| format!(", {:.0} s down, still {:.1} s", f.age_s, f.still_s)),
            );
        }
        if !bodies.is_empty() {
            failed.push(format!("{} bodies never came to rest", bodies.len()));
        }
    }
    {
        // what was written into the world: was any of it in the air, or
        // on the move - and does any of it hang now, over a later crater?
        let census = sim.world.resource::<voxel_sim::rubble::Census>();
        let phase = *sim.world.resource::<voxel_sim::voxels::WorldVoxels>().phases();
        let hang = breaker.settled().map_or([0, 0], |s| s.hanging(&edits, &phase));
        log::info!(
            "written into the world: {} pieces ({} moving, {} with nothing under them within two voxels, {} of those with nothing within half a metre; {} hang now) and {} things come down whole ({} moving, {} with nothing under them within two voxels, {} of those with nothing within half a metre; {} hang now); {} pieces and {} whole things more were taken away unwritten, for want of room",
            census.written[0], census.moving[0], census.unheld[0], census.adrift[0], hang[0],
            census.written[1], census.moving[1], census.unheld[1], census.adrift[1], hang[1],
            census.dropped[0], census.dropped[1],
        );
        log::info!(
            "{} pieces and {} whole things were found still with nothing of the world under them, and woken instead of written; {} whole things were written only after {} s down, lying less still than is asked at first; {} were written where nothing bore them under their middle, to come down again in pieces",
            census.refused[0], census.refused[1], census.late, 20, census.broke,
        );
        // (how the trees lie: how far from level, and how long each was
        // a body)
        let steep = census.lain.iter().filter(|l| l.1 > 0.75).count();
        let longest = census.lain.iter().map(|l| l.2).fold(0f32, f32::max);
        let mut ages: Vec<f32> = census.lain.iter().map(|l| l.2).collect();
        ages.sort_by(|a, b| a.total_cmp(b));
        log::info!(
            "of the {} whole things written, {} lie steeper than 49 degrees (the hillside is of 33); they were bodies for {:.1} s at the middle, {:.1} s at the longest",
            census.lain.len(),
            steep,
            ages.get(ages.len() / 2).copied().unwrap_or(0.0),
            longest,
        );
        log::info!(
            "{} pieces and {} whole things were made bodies: {} and {} of them are written, {} slots for pieces' models are free of {}",
            pieces_all,
            wholes_all,
            census.written[0],
            census.written[1],
            breaker.slots().free(),
            breaker.slots().len(),
        );
        // What the searches left: asked again of every blast's rim, with
        // nothing taken to stand for being large - a thing that is not
        // the ground and reaches none, a lump of the ground that is
        // joined to nothing deep.
        let left = voxel_sim::fracture::left_hanging(&edits, &phase, breaker.settled().map(|s| &**s), &blasts, &breaker.limits());
        log::info!(
            "left by the searches: {} things that are not the ground and reach none, {} lumps that are joined to nothing that stands{}",
            left.0.len(),
            left.1.len(),
            left.0.iter().chain(&left.1).take(8).map(|t| format!("; {t}")).collect::<String>(),
        );
        if census.moving != [0, 0] || census.unheld != [0, 0] {
            failed.push(format!("{:?} things were written moving, {:?} with nothing under them", census.moving, census.unheld));
        }
        if hang != [0, 0] {
            failed.push(format!("{hang:?} things that were written hang now"));
            for what in breaker.settled().map(|s| s.hangers(&edits, &phase)).unwrap_or_default().iter().take(6) {
                log::info!("  hangs: {what}");
            }
            for (at, up, age) in &census.lain {
                log::info!("  a tree was written at {:.1},{:.1},{:.1}: {:.0} degrees from level, {age:.1} s after it was cut", at[0], at[1], at[2], up.asin().to_degrees());
            }
        }
        if census.dropped != [0, 0] {
            failed.push(format!("{:?} bodies were taken away unwritten", census.dropped));
        }
        if !left.0.is_empty() || !left.1.is_empty() {
            failed.push(format!("the searches left {} things and {} lumps of the ground hanging", left.0.len(), left.1.len()));
        }
        if census.written[0] as usize != pieces_all || census.written[1] as usize != wholes_all {
            failed.push(format!(
                "of {pieces_all} pieces and {wholes_all} whole things made bodies, {} and {} were written",
                census.written[0], census.written[1]
            ));
        }
    }
    {
        let sleeps = sim.world.read::<voxel_sim::physics::Sleep>();
        let wet = sleeps.iter().filter(|(_, s)| s.wet).count();
        let loose = sim.world.has_resource::<voxel_sim::fluid::Flow>() && sim.world.resource::<voxel_sim::fluid::Flow>().awake() > 0;
        log::info!("{wet} of {} bodies have liquid by them; liquid is on the move: {loose}", sleeps.len());
    }
    log::info!(
        "at most {bodies_most} bodies at once, {wholes_most} of them things come down whole; {late_timed} steps of {steps_timed} took longer than a sixtieth of a second"
    );
    {
        // (what the liquid cost: all of a step, the bodies' share of it,
        // the sheets' - and how many bodies had a sheet about them)
        let n = steps_all.max(1) as f32;
        let sheets = sim.world.has_resource::<voxel_sim::sheet::Sheeted>().then(|| {
            let s = sim.world.resource::<voxel_sim::sheet::Sheeted>();
            format!(
                "; the sheets {:.3} ms a step (the dearest {sheet_most:.1}): {} tiles, {} cells wet, ground asked for {} times off the thread; at most {sheeted_most} bodies at once had a sheet's liquid about them; water shouldered aside {} times",
                sheet_all / n, s.stats.tiles, s.stats.wet_cells, s.stats.asked, s.sheets.shoulders
            )
        });
        log::info!("a step {:.2} ms all told, the bodies {:.2} ms of it{}", all_ms / n, phys_all / n, sheets.unwrap_or_default());
    }
    log::info!(
        "{steps_timed} steps ({:.0} s of the simulation's time) took {wall:.1} s, {:.1} s of it waiting for ground under liquid and {:.1} s for digs' threads: {}",
        steps_timed as f32 / 60.0,
        waited / 1e3,
        dug_wait / 1e3,
        if wall - (waited + dug_wait) / 1e3 > steps_timed as f32 / 60.0 { "it fell behind" } else { "it kept up" }
    );
    anyhow::ensure!(failed.is_empty(), "FAILED: {}", failed.join("; "));
    Ok(())
}

/// CPU-only check of the streamer: start from the world built at `from`,
/// move the camera by `delta`, let the streamer settle, and compare the
/// result node for node with a world built from scratch at the new place.
fn stream_test(
    world: World,
    trees: Vec<TreeDesc>,
    registry: &MaterialRegistry,
    gen_angle: f64,
    from: DVec3,
    delta: Vec3,
    far_root: Option<u32>,
    // (--edit-test: the world's changed voxels, and the material of the
    // scene's that what the test builds is made of)
    edits: Option<(Arc<voxel_engine::edit::Edited>, u8)>,
) -> Result<()> {
    let to = from + delta.as_dvec3();
    let near_units = trees[0].units_per_m;
    let params: Vec<(Arc<dyn VoxelSource + Send + Sync>, BuildParams)> = trees
        .iter()
        .map(|t| {
            let a = to.to_array();
            (
                t.window(),
                BuildParams {
                    depth: t.depth,
                    anchor_vox: [0, 1, 2].map(|i| a[i] * t.units_per_m + t.offset[i]),
                    gen_angle,
                    prefabs: None,
                },
            )
        })
        .collect();
    // (diagnostic, LV_NODE="x,y,z,size" in the near tree's units: the
    // nodes of the tree as it was built, from the root down to that
    // block - what each is, how finely it is known and how far from the
    // anchor - and what the rule that cuts the tree says of the block)
    if let Ok(spec) = std::env::var("LV_NODE") {
        use voxel_engine::world::{homog_res, META_HOMOG, META_LEAF};
        let v: Vec<i64> = spec.split(',').map(|s| s.parse().unwrap()).collect();
        let (target, tsize) = ([v[0], v[1], v[2]], v[3]);
        let (mut idx, mut o, mut s) = (trees[0].root as usize, [0i64; 3], 4i64.pow(trees[0].depth));
        let a = { let f = from.to_array(); [0, 1, 2].map(|i| f[i] * trees[0].units_per_m + trees[0].offset[i]) };
        log::info!("gen_angle {gen_angle:.9}, anchor {a:?}");
        for sz in [256i64, 64, 16] {
            let o = target.map(|t| t.div_euclid(sz) * sz);
            log::info!(
                "lod_cut of {o:?} size {sz}: {} ({:.1} units off, its cells {} against {:.3})",
                voxel_engine::world::lod_cut(&a, gen_angle, o, sz),
                voxel_engine::world::aabb_dist(&a, o, sz),
                sz / 4,
                voxel_engine::world::aabb_dist(&a, o, sz) * gen_angle
            );
        }
        loop {
            let n = world.nodes[idx];
            let kind = if n.meta & META_LEAF != 0 { "leaf" } else if n.meta & META_HOMOG != 0 { "homog" } else { "inner" };
            log::info!("node at {o:?} size {s}: {kind}, res {}, {:.1} units from the anchor", homog_res(n.meta), voxel_engine::world::aabb_dist(&a, o, s));
            if s <= tsize || kind != "inner" {
                break;
            }
            let cell = s / 4;
            let c = [0, 1, 2].map(|i| (target[i] - o[i]) / cell);
            let bit = c[0] + 4 * c[1] + 16 * c[2];
            let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
            if mask >> bit & 1 == 0 {
                log::info!("  ... and its slot there is empty");
                break;
            }
            idx = (n.base + (mask & ((1u64 << bit) - 1)).count_ones()) as usize;
            o = [0, 1, 2].map(|i| o[i] + c[i] * cell);
            s = cell;
        }
    }
    let roots: Vec<(u32, i64)> = trees.iter().map(|t| (t.root, 4i64.pow(t.depth))).collect();
    let tables: Vec<_> = trees.iter().map(|t| t.prefabs.clone()).collect();
    let node_cap = (world.nodes.len() as f64 * 1.5) as u32 + (4 << 20);
    let mat_cap = (world.material_count as f64 * 1.5) as u32 + (64 << 20);
    let normals: Vec<u16> = bytemuck::cast_slice(&world.normals_packed).to_vec();
    let sampled = vec![gen_angle; trees.len()];
    let streamer = Streamer::from_generated(StreamInit {
        nodes: world.nodes,
        normals,
        mats_used: world.material_count as u32,
        node_cap,
        mat_cap,
        trees,
        registry: registry.clone(),
        gen_angle,
        built_for: from.to_array(),
        hysteresis: Some(1.0),
    }, sampled);
    // (--edit-test) Before the camera goes: a few voxels put in the air
    // where it is going, forty metres over the ground there - a piece of
    // a wall, with nothing of the world's in its cell - and the streamer
    // told. From here they are in a cell of whatever size the tree has
    // that far off; when the camera has come they must be in the tree as
    // a fresh build has them. (With `--stream-test 6000,0,0` that cell
    // is of four metres. Cells larger than a chunk took no note of
    // voxels changed one by one: the cell was empty, a streamer looks
    // again only into cells that have something, and the wall was never
    // in the tree again - `edit::EditLayer::put`.)
    if let Some((edits, stone)) = &edits {
        let (vx, vz) = (((to.x as f64 + 12.0) * near_units) as i64, ((to.z as f64 + 5.0) * near_units) as i64);
        let top = ((to.y as f64 + 4000.0) * near_units) as i64;
        let ground = (0..top).rev().step_by(4).find(|&y| edits.voxel([vx, y, vz]) != 0).unwrap_or(0);
        let wall = [vx, ground + (40.0 * near_units) as i64, vz];
        let stone = *stone;
        edits.edit(|layer| {
            for dy in 0..3 {
                for dx in 0..3 {
                    layer.set([wall[0] + dx, wall[1] + dy, wall[2]], stone);
                }
            }
        });
        let (lo, hi) = voxel_engine::edit::Edited::reach(wall, [wall[0] + 2, wall[1] + 2, wall[2]]);
        streamer.rebuild_world(lo, hi);
        log::info!(
            "a piece of wall put in the air at {:.0},{:.0},{:.0}, {:.0} m from the camera, before it goes there",
            wall[0] as f64 / near_units,
            wall[1] as f64 / near_units,
            wall[2] as f64 / near_units,
            delta.length()
        );
    }
    // The streamer is first given the camera its tree was built for, and
    // let settle there - with the wall, if there is one - before it is
    // sent anywhere: a streamer at work in one place that is then moved,
    // which is every streamer but a test's.
    {
        loop {
            streamer.set_camera(from.to_array());
            streamer.drain(usize::MAX);
            if streamer.settled() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        use std::sync::atomic::Ordering::Relaxed;
        let st = streamer.stats();
        log::info!(
            "settled where it was built for: {} refined, {} coarsened, {} probes found content, {} missed by incremental planning",
            st.refined.load(Relaxed),
            st.coarsened.load(Relaxed),
            st.probed.load(Relaxed),
            st.replanned.load(Relaxed)
        );
    }
    log::info!("streaming from {from:?} to {to:?} ...");
    let t0 = std::time::Instant::now();
    streamer.set_camera(to.to_array());
    let mut bytes = 0usize;
    let mut last = std::time::Instant::now();
    loop {
        // (The camera is said again every time round, as a viewer says it
        // every frame: the streamer takes a velocity from one report to
        // the next and prepares for where the camera is about to be, and
        // it learns that the camera has stopped only by being told the
        // same place twice. Told once, after another place a moment
        // before, it went on preparing for a camera tens of metres ahead
        // for good - and its tree, settled, was that camera's and not a
        // fresh build's. This was "the streamer's round trip".)
        streamer.set_camera(to.to_array());
        bytes += streamer
            .drain(usize::MAX)
            .iter()
            .map(|p| p.blob.len())
            .sum::<usize>();
        if streamer.settled() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        if last.elapsed().as_secs_f32() > 2.0 {
            last = std::time::Instant::now();
            use std::sync::atomic::Ordering::Relaxed;
            let st = streamer.stats();
            log::info!(
                "  {:.0}s: {} refined, {} coarsened, {} pending",
                t0.elapsed().as_secs_f32(),
                st.refined.load(Relaxed),
                st.coarsened.load(Relaxed),
                st.pending.load(Relaxed)
            );
        }
    }
    {
        use std::sync::atomic::Ordering::Relaxed;
        let st = streamer.stats();
        log::info!(
            "settled in {:.2}s (plan {:.2} select {:.2} generate {:.2} apply {:.2}): {} refined, {} coarsened, {} probes found content, {:.1} MB of GPU writes, {} passes, {} out-of-space, {} missed by incremental planning",
            t0.elapsed().as_secs_f32(),
            st.plan_us.load(Relaxed) as f32 * 1e-6,
            st.select_us.load(Relaxed) as f32 * 1e-6,
            st.gen_us.load(Relaxed) as f32 * 1e-6,
            st.apply_us.load(Relaxed) as f32 * 1e-6,
            st.refined.load(Relaxed),
            st.coarsened.load(Relaxed),
            st.probed.load(Relaxed),
            bytes as f64 / 1e6,
            st.passes.load(Relaxed),
            st.out_of_space.load(Relaxed),
            st.replanned.load(Relaxed)
        );
    }
    // (--edit-test) Then the world is changed under the settled tree - a
    // pit dug at the camera's feet, a ball of rock put in the air beside
    // it, a crater blown a few hundred metres off where the tree is
    // coarse, a tree cut through - and the streamer told. What it makes
    // of that must again be what a fresh build of the changed world is.
    // (how far from anything the tree has the far wall of the edits: 0, in a cell)
    let mut far_wall: Option<f32> = None;
    if let Some((edits, stone)) = &edits {
        let stone = *stone;
        let vox = |m: [f64; 3]| m.map(|c| c * near_units);
        let eye = to.to_array();
        // the ground under a point: the first voxel down from well above it
        let ground = |x: f64, z: f64| -> f64 {
            let (vx, vz) = ((x * near_units) as i64, (z * near_units) as i64);
            let top = ((eye[1] + 400.0) * near_units) as i64;
            (0..top).rev().step_by(4).find(|&y| edits.voxel([vx, y, vz]) != 0).unwrap_or(0) as f64 / near_units
        };
        let far = [eye[0] + 260.0, 0.0, eye[2] + 140.0];
        let changes: [([f64; 3], f64, u8); 4] = [
            ([eye[0] + 1.0, ground(eye[0] + 1.0, eye[2] + 2.0), eye[2] + 2.0], 2.3, 0),
            ([eye[0] - 4.0, eye[1] + 1.5, eye[2] + 3.0], 0.9, stone),
            ([far[0], ground(far[0], far[2]) - 2.0, far[2]], 6.0, 0),
            ([eye[0] + 9.0, ground(eye[0] + 9.0, eye[2] - 6.0) + 3.0, eye[2] - 6.0], 2.6, 0),
        ];
        use std::sync::atomic::Ordering::Relaxed;
        let settle = |what: &str, t1: std::time::Instant, before: u64| {
            let mut bytes = 0usize;
            loop {
                streamer.set_camera(eye);
                bytes += streamer.drain(usize::MAX).iter().map(|p| p.blob.len()).sum::<usize>();
                if streamer.settled() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            log::info!(
                "{what} taken in after {:.1} ms: {} regions built again, {:.2} MB to the GPU",
                t1.elapsed().as_secs_f64() * 1e3,
                streamer.stats().rebuilt.load(Relaxed) - before,
                bytes as f64 / 1e6
            );
        };
        // (one spadeful first, for how long a small change takes)
        let t1 = std::time::Instant::now();
        let spade = [eye[0] + 2.0, ground(eye[0] + 2.0, eye[2] - 1.0), eye[2] - 1.0];
        let (lo, hi) = edits.edit(|layer| layer.fill_sphere(vox(spade), 0.4 * near_units, 0));
        let (lo, hi) = voxel_engine::edit::Edited::reach(lo, hi);
        streamer.rebuild_world(lo, hi);
        settle("a spadeful dug", t1, 0);
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        for (centre, radius, mat) in changes {
            let (lo, hi) = edits.edit(|layer| layer.fill_sphere(vox(centre), radius * near_units, mat));
            let (lo, hi) = voxel_engine::edit::Edited::reach(lo, hi);
            streamer.rebuild_world(lo, hi);
        }
        settle("four larger changes", t1, before);
        // Changes too large to keep voxel by voxel (`edit::Shape`): a
        // crater eighteen metres across near by, a hill put half into
        // it, and a crater sixty metres across six hundred metres off,
        // which is drawn in cells of a metre and more.
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        let near = [eye[0] - 30.0, ground(eye[0] - 30.0, eye[2] + 20.0), eye[2] + 20.0];
        let far = [eye[0] + 420.0, ground(eye[0] + 420.0, eye[2] - 430.0), eye[2] - 430.0];
        for (centre, radius, mat) in [(near, 9.0, 0), ([near[0] + 8.0, near[1] - 1.0, near[2]], 4.0, stone), (far, 30.0, 0)] {
            let (lo, hi) = edits.edit(|layer| layer.fill_sphere(vox(centre), radius * near_units, mat));
            let (lo, hi) = voxel_engine::edit::Edited::reach(lo, hi);
            streamer.rebuild_world(lo, hi);
        }
        settle("two craters and a hill, kept as shapes", t1, before);
        log::info!("edits kept: {:?} (blocks of voxels, of them mixed, shapes)", edits.read(|l| l.size()));
        // And something put in the air and taken away again - a ball of
        // water poured, that has since run off: nothing of it may be left
        // in the tree. (It is put, taken in, and then removed a slice at
        // a time, as a liquid leaves.)
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        let ball = vox([eye[0] + 5.0, eye[1] + 2.5, eye[2] - 3.0]);
        let r = 0.5 * near_units;
        let (lo, hi) = edits.edit(|layer| layer.fill_sphere(ball, r, stone));
        let (rlo, rhi) = voxel_engine::edit::Edited::reach(lo, hi);
        streamer.rebuild_world(rlo, rhi);
        settle("a ball put in the air", t1, before);
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        for y in (lo[1]..=hi[1]).rev() {
            edits.edit(|layer| {
                for z in lo[2]..=hi[2] {
                    for x in lo[0]..=hi[0] {
                        if layer.get([x, y, z]) == Some(stone) {
                            layer.set([x, y, z], 0);
                        }
                    }
                }
            });
            let (slo, shi) = voxel_engine::edit::Edited::reach([lo[0], y, lo[2]], [hi[0], y, hi[2]]);
            streamer.rebuild_world(slo, shi);
            streamer.drain(usize::MAX);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        settle("... and taken away again a layer at a time", t1, before);
        // And a piece of a wall put in the air six kilometres from the
        // camera, where the tree is in cells of four metres and more: it
        // is a cell of the tree there, as soon as the streamer has been
        // told. (`edit::EditLayer::put`. Cells larger than a chunk took
        // no note of voxels changed one by one: this said "nothing within
        // 96 voxels of it", and the wall was in the tree at no distance
        // again once the tree about it had been made coarse - a streamer
        // looks again only into cells that have something.)
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        let (vx, vz) = (((eye[0] + 6000.0) * near_units) as i64, ((eye[2] + 40.0) * near_units) as i64);
        let top = ((eye[1] + 4000.0) * near_units) as i64;
        let under = (0..top).rev().step_by(4).find(|&y| edits.voxel([vx, y, vz]) != 0).unwrap_or(0);
        let wall = [vx, under + (40.0 * near_units) as i64, vz];
        edits.edit(|layer| {
            for dy in 0..3 {
                for dx in 0..3 {
                    layer.set([wall[0] + dx, wall[1] + dy, wall[2]], stone);
                }
            }
        });
        let (lo, hi) = voxel_engine::edit::Edited::reach(wall, [wall[0] + 2, wall[1] + 2, wall[2]]);
        streamer.rebuild_world(lo, hi);
        settle("a piece of wall put in the air six kilometres off", t1, before);
        let clear = streamer.clearance_vox([wall[0] as f64 + 1.5, wall[1] as f64 + 1.5, wall[2] as f64 + 0.5]);
        far_wall = Some(clear);
        // And a place changed many times over while its detail is still
        // coming in - liquid rising in a pit as the camera arrives: the
        // camera goes off 300 m and comes back, and while the tree is made
        // fine again around it a pit near it is filled, a row of voxels at
        // a time, the streamer told of each (LV_TEST_NO_ROWS: of none).
        // (For a day this was not part of the test as run: after the
        // round trip alone the streamed tree was not the fresh build's,
        // by a block some 20 km off that it had finer. That was this
        // test's doing - see where the camera is said again every time
        // round, above. What is left is the streamer's own, and is seen
        // with `--stream-test 6000,0,0 --edit-test`: there the streamed
        // tree comes back from this without a block of a peak twenty
        // kilometres off. Out by the camera's 300 m the block was made
        // coarse, and in cells of sixteen metres the source has nothing
        // in it; a slot that has come back empty is not looked into
        // again when the camera returns, though in cells of four metres
        // there is rock. TODO.md.)
        {
        let before = streamer.stats().rebuilt.load(Relaxed);
        let t1 = std::time::Instant::now();
        let away = [eye[0] + 300.0, eye[1] + 40.0, eye[2] - 200.0];
        streamer.set_camera(away);
        let mut waited = 0;
        while !streamer.settled() && waited < 400 {
            streamer.set_camera(away);
            streamer.drain(usize::MAX);
            std::thread::sleep(std::time::Duration::from_millis(1));
            waited += 1;
        }
        streamer.set_camera(eye);
        let pit = vox(spade).map(|c| c.floor() as i64);
        let rows = if std::env::var_os("LV_TEST_NO_ROWS").is_some() { 0 } else { 120i64 };
        for step in 0..rows {
            // (a row of the pit's floor, then the next, then a layer up)
            let (x, y) = (step % 12 - 6, step / 12 - 6);
            let (lo, hi) = ([pit[0] + x, pit[1] + y, pit[2] - 5], [pit[0] + x, pit[1] + y, pit[2] + 5]);
            edits.edit(|layer| {
                for z in lo[2]..=hi[2] {
                    layer.set([lo[0], lo[1], z], stone);
                }
            });
            let (lo, hi) = voxel_engine::edit::Edited::reach(lo, hi);
            streamer.rebuild_world(lo, hi);
            streamer.set_camera(eye);
            streamer.drain(usize::MAX);
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        settle("a pit filled a row at a time as the tree came back", t1, before);
        }
    }
    let _ = far_root;
    if std::env::var_os("LV_STREAM_ONLY").is_some() {
        return Ok(()); // timing run: skip the comparison builds
    }
    let mut ok = true;
    for (i, ((src, p), (root, size))) in params.iter().zip(&roots).enumerate() {
        let name = if i == 0 { "near" } else { "far" };
        log::info!("building the {name} tree fresh at the destination...");
        let fresh = build_world(src.as_ref(), p, registry);
        // the streamer may have dropped blocks that are empty at a finer
        // resolution; anything else the fresh build has must be there
        let mut padding =
            |origin: [i64; 3], size: i64| empty_when_refined(src.as_ref(), registry, origin, size, 4);
        match streamer.with_nodes(|n| {
            compare_trees(
                n,
                *root,
                tables[i].as_deref(),
                &fresh.nodes,
                0,
                fresh.prefabs.as_deref(),
                *size,
                &mut padding,
            )
        }) {
            Ok((n, skipped)) => log::info!(
                "{name} tree: streamed matches a fresh build ({n} nodes identical; {skipped} blocks of coarse padding the streamer had already resolved to empty)"
            ),
            Err(e) => {
                ok = false;
                log::error!("{name} tree: streamed differs from fresh build: {e}");
            }
        }
    }
    match far_wall {
        Some(clear) if clear > 0.0 => {
            log::error!("the wall six kilometres off is no cell of the streamed tree: nothing within {clear} voxels of it");
            ok = false;
        }
        Some(_) => log::info!("the wall six kilometres off is a cell of the streamed tree"),
        None => {}
    }
    anyhow::ensure!(ok, "stream test failed");
    Ok(())
}

/// `voxel --shift-test`: no GPU. The trees as windows on a world with no
/// edge, moved by the streamer (docs/design/scene-and-entities.md, step
/// 4b, part A; `Streamer::shift`, `Streamer::follow`).
///
/// First, with the camera at rest where the world was built for: the
/// detailed tree's window is moved one shift cell (4,096 m) along each
/// axis and back, in turn, and after each of the six moves the settled
/// tree is compared with one built afresh at that corner - the same
/// content behind a `Windowed`, the anchor in the moved tree's
/// coordinates - as `--stream-test` compares. Then the far tree's, a
/// cell (262 km) east and back.
///
/// Then both trees are let follow the camera, and it is flown 200 km in
/// a straight line, 500 m at a time: a step every 40 ms and not waited
/// for, so that windows come to be moved with batches in flight, and
/// every twentieth step (10 km) waited for until the streamer has
/// settled. Where it ends both trees are compared with fresh builds at
/// the corners they have come to, and the nodes and materials in use
/// with what those builds hold.
///
/// (LV_SHIFT_KM, LV_SHIFT_DIR="x,y,z", LV_SHIFT_STEP_MS,
/// LV_SHIFT_SETTLE_EVERY and LV_SHIFT_FOLLOW: another flight.
/// LV_SHIFT_ONLY=flight or =forced: one part of it.)
///
/// LV_SHIFT_ONLY=round: neither, but a round trip with a shift in the
/// middle of it - the camera six kilometres from the spawn, where
/// `--stream-test 6000,0,0 --edit-test` found a peak that lost its top
/// when the camera went 300 m off and came back (stream.rs, `emptied`);
/// off those 300 m, the detailed window moved a cell while it is there,
/// back, and the tree compared with a fresh build. (It matches - and
/// matches as well with LV_SHIFT_FORGETS, which has the streamer drop
/// what it knew of slots made coarse to nothing when it moves a window:
/// this scene's round trip is not where that shows. A unit test in
/// stream.rs is, with a speck in the air that nothing else leads to.)
fn shift_test(world: World, trees: Vec<TreeDesc>, registry: &MaterialRegistry, gen_angle: f64, from: DVec3) -> Result<()> {
    use std::sync::atomic::Ordering::Relaxed;
    use voxel_engine::window::Windowed;
    use voxel_engine::world::{leaf_bytes, GpuNode, PrefabTable, META_HOMOG, META_LEAF};
    // Each tree as it is handed over: what a fresh build of it at a
    // corner is to be given.
    struct Kept {
        name: &'static str,
        content: Arc<dyn VoxelSource + Send + Sync>,
        depth: u32,
        units_per_m: f64,
        offset: [f64; 3],
        root: u32,
        prefabs: Option<Arc<PrefabTable>>,
    }
    let kept: Vec<Kept> = trees
        .iter()
        .enumerate()
        .map(|(i, t)| Kept {
            name: if i == 0 { "near" } else { "far" },
            content: t.source.clone(),
            depth: t.depth,
            units_per_m: t.units_per_m,
            // (as it would be with the tree's corner at its content's
            // origin: a corner the streamer says is counted from there)
            offset: [0, 1, 2].map(|a| t.offset[a] + t.corner[a] as f64),
            root: t.root,
            prefabs: t.prefabs.clone(),
        })
        .collect();
    // What a tree holds: its root and every record below it (a prefab's
    // own are not its), and its leaves' material bytes.
    fn holds(nodes: &[GpuNode], root: u32, prefabs: Option<&PrefabTable>) -> (usize, usize) {
        let (mut records, mut bytes) = (1usize, 0usize);
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            let n = &nodes[i as usize];
            let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
            if n.meta & META_LEAF != 0 {
                bytes += leaf_bytes(mask, n.meta);
            } else if n.meta & META_HOMOG == 0 && !prefabs.is_some_and(|p| p.is_link(n)) {
                records += mask.count_ones() as usize;
                stack.extend((0..mask.count_ones()).map(|k| n.base + k));
            }
        }
        (records, bytes)
    }
    // (the far tree is not moved in the first part, nor does the camera
    // move: what it holds then is what it was built with)
    let far_holds = kept.get(1).map_or((0, 0), |t| holds(&world.nodes, t.root, None));
    let built = (world.nodes.len(), world.material_count);
    let node_cap = (world.nodes.len() as f64 * 1.5) as u32 + (4 << 20);
    let mat_cap = (world.material_count as f64 * 1.5) as u32 + (64 << 20);
    let normals: Vec<u16> = bytemuck::cast_slice(&world.normals_packed).to_vec();
    let sampled = vec![gen_angle; trees.len()];
    let streamer = Streamer::from_generated(StreamInit {
        nodes: world.nodes,
        normals,
        mats_used: world.material_count as u32,
        node_cap,
        mat_cap,
        trees,
        registry: registry.clone(),
        gen_angle,
        built_for: from.to_array(),
        hysteresis: Some(1.0),
    }, sampled);
    // (the rest of the world as it was built - its materials, a gigabyte
    // - is of no use here, and a fresh build wants the room)
    drop((world.materials_packed, world.normals_packed));
    let st = streamer.stats();
    let only = std::env::var("LV_SHIFT_ONLY").unwrap_or_default();
    let mut ok = true;

    // Say the camera and take what the streamer sends, as a viewer does
    // each frame; of the packets, those that are shifts: their size, and
    // the corners they say. (Said every time round: see `stream_test`.)
    let shift_packets: std::cell::RefCell<Vec<(usize, Vec<[i64; 3]>)>> = Default::default();
    let frame = |cam: [f64; 3]| {
        streamer.set_camera(cam);
        for p in streamer.drain(usize::MAX) {
            if let Some(corners) = &p.corners {
                shift_packets.borrow_mut().push((p.blob.len(), corners.clone()));
            }
        }
    };
    // (Settled, for a camera at rest: the streamer takes it to be at rest
    // once it has been said in one place for a twentieth of a second,
    // and until then prepares for where its last velocity would carry it
    // - a tree settled inside that time is that camera's. So no sooner
    // than a tenth of a second.)
    let settle = |cam: [f64; 3]| {
        let t0 = std::time::Instant::now();
        let mut last = std::time::Instant::now();
        loop {
            frame(cam);
            if streamer.settled() && t0.elapsed().as_millis() > 100 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            if last.elapsed().as_secs_f32() > 5.0 {
                last = std::time::Instant::now();
                log::info!(
                    "  {:.0}s: {} refined, {} coarsened, {} built again, {} pending",
                    t0.elapsed().as_secs_f32(),
                    st.refined.load(Relaxed),
                    st.coarsened.load(Relaxed),
                    st.rebuilt.load(Relaxed),
                    st.pending.load(Relaxed)
                );
            }
        }
        t0.elapsed().as_secs_f64()
    };
    // Tree `i`, settled for `cam`, against one built afresh at the corner
    // it has: whether they match, and what the fresh one holds (nodes,
    // material bytes).
    let compare = |i: usize, cam: [f64; 3]| -> (bool, usize, usize) {
        let t = &kept[i];
        let corner = streamer.corner(i);
        let size = 4i64.pow(t.depth);
        let src = Windowed::new(t.content.clone(), corner);
        let params = BuildParams {
            depth: t.depth,
            // (as `TreeDesc::anchor` has it for a tree that has moved)
            anchor_vox: [0, 1, 2].map(|a| cam[a] * t.units_per_m + (t.offset[a] - corner[a] as f64)),
            gen_angle,
            prefabs: None,
        };
        log::info!("building the {} tree fresh at corner {corner:?} ...", t.name);
        let fresh = build_world(&src, &params, registry);
        let mut padding = |origin: [i64; 3], size: i64| empty_when_refined(&src, registry, origin, size, 4);
        let same = streamer.with_nodes(|n| {
            compare_trees(n, t.root, t.prefabs.as_deref(), &fresh.nodes, 0, fresh.prefabs.as_deref(), size, &mut padding)
        });
        let same = match same {
            Ok((n, skipped)) => {
                log::info!(
                    "{} tree at corner {corner:?}: shifted matches a fresh build ({n} nodes identical; {skipped} blocks of coarse padding the streamer had already resolved to empty)",
                    t.name
                );
                true
            }
            Err(e) => {
                log::error!("{} tree at corner {corner:?}: shifted differs from a fresh build: {e}", t.name);
                false
            }
        };
        (same, fresh.nodes.len(), fresh.material_count)
    };
    let in_use = |what: &str, fresh: (usize, usize)| {
        let (nodes, mats) = (st.nodes_used.load(Relaxed), st.mats_used.load(Relaxed));
        log::info!(
            "{what}: {nodes} nodes and {mats} material bytes in use; the fresh builds hold {} and {} ({:+.3}% and {:+.3}%)",
            fresh.0,
            fresh.1,
            (nodes as f64 / fresh.0 as f64 - 1.0) * 100.0,
            (mats as f64 / fresh.1 as f64 - 1.0) * 100.0
        );
    };

    let eye = from.to_array();
    settle(eye);
    log::info!(
        "settled where it was built for: {} nodes and {} material bytes in use, of {} and {} built; {} refined, {} coarsened, {} probes found content",
        st.nodes_used.load(Relaxed),
        st.mats_used.load(Relaxed),
        built.0,
        built.1,
        st.refined.load(Relaxed),
        st.coarsened.load(Relaxed),
        st.probed.load(Relaxed)
    );
    if only == "round" {
        let there = [eye[0] + 6000.0, eye[1], eye[2]];
        let off = [there[0] + 300.0, there[1] + 40.0, there[2] - 200.0];
        let took = settle(there);
        log::info!("six kilometres on, settled in {took:.1} s; then 300 m off ...");
        settle(off);
        let coarsened = st.coarsened.load(Relaxed);
        streamer.shift(0, [1, 0, 0]);
        settle(off);
        log::info!("... the near window moved a cell there (corner {:?}); and back", streamer.corner(0));
        settle(there);
        log::info!("back: {} blocks made coarse since the shift, {} probes found content in all", st.coarsened.load(Relaxed) - coarsened, st.probed.load(Relaxed));
        let (same, ..) = compare(0, there);
        anyhow::ensure!(same, "shift test failed");
        return Ok(());
    }
    if only != "flight" {
        // (what the tree that is not being moved holds: as it was built)
        let near_holds = (built.0 - far_holds.0, built.1 - far_holds.1);
        let mut moves: Vec<(usize, [i32; 3])> = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]].map(|by| (0, by)).to_vec();
        if kept.len() > 1 {
            moves.extend([(1, [1, 0, 0]), (1, [-1, 0, 0])]);
        }
        for (tree, by) in moves {
            let before = (st.shift_us.load(Relaxed), st.shift_queued.load(Relaxed), st.rebuilt.load(Relaxed), st.shifts.load(Relaxed));
            let planned = st.plan_us.load(Relaxed);
            shift_packets.borrow_mut().clear();
            streamer.shift(tree, by);
            let took = settle(eye);
            let packets = shift_packets.borrow().clone();
            let corners: Vec<[i64; 3]> = (0..kept.len()).map(|i| streamer.corner(i)).collect();
            // (the planning: two plans of both trees from scratch - the
            // one a shift is followed by, and the one the streamer makes
            // of everything before it calls itself settled)
            log::info!(
                "the {} window moved {by:?} cells to {:?}: {:.2} ms of the streamer's thread, {} regions queued to build, a packet of {} bytes; settled {took:.2} s after, {} regions built, {:.0} ms of planning",
                kept[tree].name,
                corners[tree],
                (st.shift_us.load(Relaxed) - before.0) as f64 / 1e3,
                st.shift_queued.load(Relaxed) - before.1,
                packets.first().map_or(0, |p| p.0),
                st.rebuilt.load(Relaxed) - before.2,
                (st.plan_us.load(Relaxed) - planned) as f64 / 1e3
            );
            if st.shifts.load(Relaxed) - before.3 != 1 || packets.len() != 1 || packets[0].1 != corners {
                log::error!("a shift is to be one packet that says the corners {corners:?}: {} made, packets {packets:?}", st.shifts.load(Relaxed) - before.3);
                ok = false;
            }
            let (same, nodes, mats) = compare(tree, eye);
            ok &= same;
            let other = if tree == 0 { far_holds } else { near_holds };
            in_use("after it", (nodes + other.0, mats + other.1));
        }
    }
    if only == "forced" {
        anyhow::ensure!(ok, "shift test failed");
        return Ok(());
    }

    // The windows follow the camera from here.
    let env = |name: &str, or: f64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let km = env("LV_SHIFT_KM", 200.0);
    let dir = std::env::var("LV_SHIFT_DIR")
        .ok()
        .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect::<Vec<f64>>())
        .filter(|v| v.len() == 3)
        .map_or([0.8, 0.0, 0.6], |v| {
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            [v[0] / len, v[1] / len, v[2] / len]
        });
    let step_wait = std::time::Duration::from_millis(env("LV_SHIFT_STEP_MS", 40.0) as u64);
    let settle_every = env("LV_SHIFT_SETTLE_EVERY", 20.0) as u32;
    let before = (st.shifts.load(Relaxed), st.shift_us.load(Relaxed), st.shift_queued.load(Relaxed), st.shift_bytes.load(Relaxed));
    // (LV_SHIFT_FOLLOW="0", "1" or "none": only that tree's window
    // follows, or neither - the same flight with a window held still)
    let follows = std::env::var("LV_SHIFT_FOLLOW").ok();
    for i in 0..kept.len() {
        streamer.follow(i, follows.as_deref().is_none_or(|f| f.split(',').any(|t| t.trim().parse() == Ok(i))));
    }
    let took = settle(eye);
    let corners = || (0..kept.len()).map(|i| streamer.corner(i)).collect::<Vec<[i64; 3]>>();
    log::info!(
        "following: the windows put about the camera in {took:.2} s, {} moves ({:.2} ms of the streamer's thread, {} regions queued to build): the trees' corners {:?}",
        st.shifts.load(Relaxed) - before.0,
        (st.shift_us.load(Relaxed) - before.1) as f64 / 1e3,
        st.shift_queued.load(Relaxed) - before.2,
        corners(),
    );
    let before = (st.shifts.load(Relaxed), st.shift_us.load(Relaxed), st.shift_queued.load(Relaxed), st.shift_bytes.load(Relaxed));
    // (the longest move of the flight, not of what went before it)
    st.shift_worst_us.store(0, Relaxed);
    shift_packets.borrow_mut().clear();
    let steps = (km * 1000.0 / 500.0).round() as u32;
    let at = |i: u32| [0, 1, 2].map(|a| eye[a] + dir[a] * 500.0 * i as f64);
    log::info!("flying {km:.0} km along {dir:?} in {steps} steps of 500 m, one every {step_wait:?}, settled at every {settle_every}th ...");
    let t_flight = std::time::Instant::now();
    let mut settling = 0.0;
    for i in 1..=steps {
        let cam = at(i);
        let t0 = std::time::Instant::now();
        while t0.elapsed() < step_wait {
            frame(cam);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if i % settle_every == 0 || i == steps {
            settling += settle(cam);
            log::info!(
                "  {:.0} km: the trees' corners {:?}; {} moves so far; {} nodes in use, {} out-of-space",
                i as f64 * 0.5,
                corners(),
                st.shifts.load(Relaxed) - before.0,
                st.nodes_used.load(Relaxed),
                st.out_of_space.load(Relaxed)
            );
        }
    }
    let end = at(steps);
    let moves = st.shifts.load(Relaxed) - before.0;
    log::info!(
        "flown in {:.1} s ({settling:.1} s of it waiting to be settled): {moves} moves of the windows, {:.2} ms of the streamer's thread each in the mean and {:.2} ms the longest, {} regions queued to build, {} bytes of packets ({} a move)",
        t_flight.elapsed().as_secs_f64(),
        (st.shift_us.load(Relaxed) - before.1) as f64 / 1e3 / moves.max(1) as f64,
        st.shift_worst_us.load(Relaxed) as f64 / 1e3,
        st.shift_queued.load(Relaxed) - before.2,
        st.shift_bytes.load(Relaxed) - before.3,
        (st.shift_bytes.load(Relaxed) - before.3) / moves.max(1),
    );
    {
        // (every shift's packet seen, in order, and the last says where
        // the trees are)
        let packets = shift_packets.borrow();
        let corners = corners();
        if packets.len() as u64 != moves || packets.last().is_some_and(|p| p.1 != corners) {
            log::error!("{} shift packets for {moves} moves, the last saying {:?} where the trees are at {corners:?}", packets.len(), packets.last().map(|p| &p.1));
            ok = false;
        }
    }
    let mut fresh = (0, 0);
    for i in 0..kept.len() {
        let (same, nodes, mats) = compare(i, end);
        ok &= same;
        fresh = (fresh.0 + nodes, fresh.1 + mats);
    }
    in_use(&format!("after {km:.0} km"), fresh);
    log::info!(
        "in all: {} refined, {} coarsened, {} built again, {} probes found content, {} out-of-space, {} missed by incremental planning",
        st.refined.load(Relaxed),
        st.coarsened.load(Relaxed),
        st.rebuilt.load(Relaxed),
        st.probed.load(Relaxed),
        st.out_of_space.load(Relaxed),
        st.replanned.load(Relaxed)
    );
    anyhow::ensure!(ok, "shift test failed");
    Ok(())
}

/// `LV_TOPS_CHECK=1 voxel --sheet-truth x,z`: no picture and no GPU - the
/// ground a tile of a sheet is armed with (`WorldVoxels::tops`) against
/// the voxels themselves, over the 32 m square at x,z: how much higher
/// than the top of the highest solid voxel of each column, a mean over
/// each metre cell, the ground is found. What a sheet is drawn standing
/// over is this much off.
fn tops_check(
    x: f64,
    z: f64,
    scene: &Scene,
    near_src: &AlpineSource,
) -> Result<()> {
    use voxel_sim::voxels::{Phase, WorldVoxels};
    // (the scene's simulation, for its reading of the world alone: never stepped)
    let sim = scene.simulation()?.sim;
    let mut voxels = sim.world.resource_mut::<WorldVoxels>();
    let v = VOXEL_SIZE_M as f64;
    let (n, cell) = (32usize, 16i64);
    let (x0, z0) = (((x / v) as i64).div_euclid(cell) * cell - 16 * cell, ((z / v) as i64).div_euclid(cell) * cell - 16 * cell);
    let about = (near_src.height_m(x, z, 0.1).0 / v) as i64;
    let (ground, _) = voxels.tops(x0, z0, n, cell, about + 256, about - 768);
    // (what arming a whole tile costs: the second of two, the first being
    // the source's own warming up)
    let mut took = 0.0;
    for _ in 0..2 {
        let began = std::time::Instant::now();
        voxels.tops(x0 - 16 * cell, z0 - 16 * cell, 64, cell, about + 256, about - 768);
        took = began.elapsed().as_secs_f64() * 1e3;
    }
    // each voxel column's own top: the highest solid voxel, looked for
    // from well above what `tops` found down
    let (mut sum, mut worst, mut least, mut cells) = (0f64, f64::MIN, f64::MAX, 0u32);
    let mut hist = [0u32; 10];
    for cz in 0..n {
        for cx in 0..n {
            let found = ground[cx + n * cz] as f64;
            let from = (found / v) as i64 + 24;
            let mut exact = 0f64;
            let mut all = true;
            for dz in 0..cell {
                for dx in 0..cell {
                    let (px, pz) = (x0 + cx as i64 * cell + dx, z0 + cz as i64 * cell + dz);
                    let top = (0..96).map(|k| from - k).find(|&y| voxels.at([px, y, pz]).0 == Phase::Solid);
                    match top {
                        Some(y) => exact += (y + 1) as f64 * v,
                        None => all = false,
                    }
                }
            }
            if !all {
                continue;
            }
            let over = found - exact / (cell * cell) as f64;
            sum += over;
            worst = worst.max(over);
            least = least.min(over);
            cells += 1;
            hist[((over / v).floor().clamp(-1.0, 8.0) + 1.0) as usize] += 1;
        }
    }
    log::info!(
        "tops at {x:.0},{z:.0}: over {cells} metre cells the ground is found {:.1} cm high in the mean ({:.2} voxels), between {:.1} and {:.1} cm; cells by voxels too high (under 0, 0-1, ... 8 and more): {:?}; the ground of a whole tile about it is found in {took:.1} ms",
        sum / cells.max(1) as f64 * 100.0,
        sum / cells.max(1) as f64 / v,
        least * 100.0,
        worst * 100.0,
        hist
    );
    Ok(())
}

/// `--sheet-truth x,z[,r[,dip[,under]]]`: is a sheet's water the lake's?
///
/// The same hollow of water is drawn twice - once as water in the tree (a
/// bowl dug at x,z and filled from below, as `voxel_sim::fluid` fills a
/// crater a lake has broken into), once as a sheet at rest over the same
/// bowl left dry (its tiles made by hand: the level over every cell whose
/// floor lies under it) - from nine cameras, 3, 30 and 300 m off and 60,
/// 30 and 8 degrees down, and how far apart the two pictures are over the
/// water is said for each. What a sheet's water is to look like is not a
/// matter of taste: it is to be this difference, small.
///
/// The bowl is the lowest part of a ball of `r` metres (20) that reaches
/// `dip` metres (4) under the ground; the water stands `under` metres
/// under the ground there (not said, or 0: a hand under the lowest ground
/// at the bowl's rim) - which has to be level thereabouts to hold it. A
/// sixth number is how wide a ride is felled for the cameras to look
/// along (see there). The cameras look along `--yaw`; each picture is
/// `--frames` frames (240 at the least) after the streamer has settled,
/// at whatever share of the image the run traces. The pictures are kept
/// beside `--out`.
/// (LV_TRUTH_FIND: no pictures - level ground near x,z is looked for and
/// said. LV_TRUTH_CAMS=0,4,8: those cameras only, counted near to far and
/// steep to flat. LV_TRUTH_SAME: the water in the tree both times - the
/// pictures' own noise. The place the figures in this repository are of:
/// `--sheet-truth 29660,30670 --yaw 0`.)
///
/// What a sheet is, when it is not made by hand and at rest:
/// - LV_TRUTH_RUNS: the tiles say their liquid is changing (`runs`), as
///   every tile of a stream does - what the resolve makes of that, on
///   water that is in fact still.
/// - LV_TRUTH_SIM: the tiles are the simulation's own. The dry bowl is
///   filled from a spring at its bottom until about as much has come out
///   as the bowl holds under the level, the spring is stopped, and the
///   water left ten seconds to come to rest; what `Sheeted::shots` then
///   hands over is drawn - its banks, its films, what it holds and what
///   it says is level - against the tree's water at the level the
///   simulated water came to stand at.
/// - `--path turn:0.05` (or any path): each picture ends with 64 frames
///   of the camera on that path - the same bowl turning, as a sheet and
///   in the tree, which tells what of a moving picture's look is the
///   sheet's and what is any water's.
#[allow(clippy::too_many_arguments)]
fn sheet_truth(
    spec: &[f32],
    args: &Args,
    gpu: &Gpu,
    gpu_world: &mut GpuWorld,
    renderer: &mut HeadlessRenderer,
    // (the streamer is its: this test makes its frames itself, and digs
    // by hand - `Who::Hand`)
    live: &mut Live,
    edits: &Arc<voxel_engine::edit::Edited>,
    near_src: &AlpineSource,
    fov_y: f32,
    scene: &Scene,
) -> Result<()> {
    use voxel_engine::edit::{Edited, Shape};
    use voxel_engine::sheet::{SheetTile, SHEET_TILE};
    let v = VOXEL_SIZE_M as f64;
    if std::env::var_os("LV_TRUTH_FIND").is_some() {
        // level ground, and little forest on it: by how far the ground
        // departs from level out to the bowl's rim, and how thick the
        // trees stand
        let (x0, z0) = (spec[0] as f64, spec[1] as f64);
        let mut found: Vec<(f64, f64, f64, f64, f64)> = Vec::new();
        for dz in -60..=60i64 {
            for dx in -60..=60i64 {
                let (x, z) = (x0 + dx as f64 * 10.0, z0 + dz as f64 * 10.0);
                let h = near_src.height_m(x, z, 0.1).0;
                if h < near_src.water_level() + 2.0 {
                    continue;
                }
                let (mut off, mut trees) = (0f64, 0f64);
                for k in 0..16 {
                    let a = k as f64 * std::f64::consts::TAU / 16.0;
                    for rr in [5.0, 10.0, 14.0] {
                        let (px, pz) = (x + rr * a.cos(), z + rr * a.sin());
                        let g = near_src.height_m(px, pz, 0.1).0;
                        off = off.max((g - h).abs());
                        trees = trees.max(near_src.forest_density(px, pz, g));
                    }
                }
                found.push((off + 0.5 * trees, x, z, h, trees));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (score, x, z, h, trees) in found.iter().take(12) {
            log::info!(
                "level ground at {x:.0},{z:.0} ({h:.1} m up): within {:.2} m of level over 28 m, forest {trees:.2}",
                score - 0.5 * trees
            );
        }
        return Ok(());
    }
    let (x, z) = (spec[0] as f64, spec[1] as f64);
    let r = spec.get(2).copied().unwrap_or(20.0) as f64;
    let dip = spec.get(3).copied().unwrap_or(4.0) as f64;
    let ground = near_src.height_m(x, z, 0.1).0;
    // (not said: a hand under the lowest ground at the bowl's rim, so that
    // the water has a bank all the way round)
    let under = spec.get(4).map(|&u| u as f64).filter(|&u| u > 0.0).unwrap_or_else(|| {
        let rim = (r * r - (r - dip) * (r - dip)).max(0.0).sqrt();
        let lowest = (0..64)
            .map(|k| {
                let a = k as f64 * std::f64::consts::TAU / 64.0;
                near_src.height_m(x + rim * a.cos(), z + rim * a.sin(), 0.1).0
            })
            .fold(ground, f64::min);
        ground - lowest + 0.2
    });
    // (in voxels: the ball's middle, its radius, and the first voxel that
    // is not water - the level is that voxel's foot)
    let ground_vox = (ground / v).round();
    let (rv, c) = (r / v, [x / v, ground_vox + (r - dip) / v, z / v]);
    let level_vox = ground_vox as i64 - (under / v).round() as i64;
    let level = level_vox as f64 * v;
    // (how far from the middle the water reaches, metres)
    let reach = ((rv * rv - (c[1] - level_vox as f64).powi(2)).max(0.0)).sqrt() * v;
    log::info!(
        "sheet truth: a bowl at {x:.1},{z:.1} (ground {ground:.2} m), {:.2} m deep in the middle under water standing at {level:.3} m, {:.1} m across",
        dip - under,
        2.0 * reach
    );

    // The bowl, dry.
    let ball = Shape::Ball { c, r: rv };
    let dug = edits.edit(|l| l.fill(ball, 0));
    let (lo, hi) = Edited::reach(dug.0, dug.1);
    live.changed(lo, hi, Who::Hand, Some(&mut *renderer));
    // ... and a ride felled through the forest for the cameras to look
    // along, `ride` metres to each side (12; 0: none): everything from
    // knee height over the ground up, in squares along the way from the
    // furthest camera to a little past the bowl. (Level ground in this
    // scene has trees on it, and at eight degrees down a look from thirty
    // metres off met them and not the water. Cut a man's height over the
    // highest ground of squares the ride's width, the trees stood on as
    // crowns on stumps: the ground is not level along three hundred
    // metres of it. No wider than the water: the trees beside it are to
    // go on throwing their shadows across it - where a shadow lies on
    // the water is one of the things the two pictures are to agree on.)
    let ride = spec.get(5).copied().unwrap_or(12.0) as f64;
    if ride > 0.0 {
        let (sy, cy) = (args.yaw_deg as f64).to_radians().sin_cos();
        let (mut all_lo, mut all_hi) = ([i64::MAX; 3], [i64::MIN; 3]);
        let (step, half) = (6.0, 4.5);
        let mut along = -310.0;
        while along <= reach + 30.0 {
            let mut across = -ride;
            while across <= ride {
                let (px, pz) = (x + cy * along - sy * across, z + sy * along + cy * across);
                let mut high = near_src.height_m(px, pz, 0.1).0;
                for i in 0..4 {
                    let (qx, qz) = (px + ((i % 2) as f64 - 0.5) * 2.0 * half, pz + ((i / 2) as f64 - 0.5) * 2.0 * half);
                    high = high.max(near_src.height_m(qx, qz, 0.1).0);
                }
                let lo = [(px - half) / v, (high + 0.5) / v, (pz - half) / v].map(|a| a.floor() as i64);
                let hi = [(px + half) / v, (high + 80.0) / v, (pz + half) / v].map(|a| a.floor() as i64);
                let cut = edits.edit(|l| l.fill(Shape::Box { lo, hi }, 0));
                for a in 0..3 {
                    all_lo[a] = all_lo[a].min(cut.0[a]);
                    all_hi[a] = all_hi[a].max(cut.1[a]);
                }
                across += step;
            }
            along += step;
        }
        let (lo, hi) = Edited::reach(all_lo, all_hi);
        // (of the ride the streamer is told and the renderer is not: so
        // it was written, and so it is kept)
        live.changed(lo, hi, Who::Hand, None::<&mut HeadlessRenderer>);
    }

    // (LV_TRUTH_SIM) The bowl filled by the simulation, and its tiles as
    // the simulation shows them.
    let mut sim_tiles: Option<Vec<SheetTile>> = None;
    let (mut level_vox, mut level, mut reach) = (level_vox, level, reach);
    if std::env::var_os("LV_TRUTH_SIM").is_some() {
        let mut sim = scene.simulation()?.sim;
        // (a ball's cap: as much as lies under the level)
        let h = (level - (ground - dip)).max(0.1);
        let volume = std::f64::consts::PI * h * h * (3.0 * r - h) / 3.0;
        let m3_s = 5.0f32;
        let steps = (volume / m3_s as f64 * 60.0) as u32;
        scene_sim::spring(&mut sim.world, DVec3::new(x, ground - dip + 0.3, z), m3_s);
        let began = std::time::Instant::now();
        for _ in 0..steps {
            sim.step();
        }
        sim.world.resource_mut::<voxel_sim::sheet::Sheeted>().springs.clear();
        for _ in 0..600 {
            sim.step();
        }
        let tiles = scene_sim::sheet_tiles(&sim.world.resource::<voxel_sim::runner::SnapshotOut>().0);
        // where it came to stand: the middle one of the surfaces over
        // its deeper cells, to the voxel
        let mut tops: Vec<f32> = tiles
            .iter()
            .flat_map(|t| t.top.iter().zip(t.deep.iter()).filter(|(_, &d)| d > 0.25).map(|(&h, _)| h))
            .collect();
        anyhow::ensure!(!tops.is_empty(), "the simulated bowl holds no water");
        tops.sort_by(|a, b| a.total_cmp(b));
        let stands = tops[tops.len() / 2] as f64;
        level_vox = (stands / v).round() as i64;
        level = level_vox as f64 * v;
        reach = ((rv * rv - (c[1] - level_vox as f64).powi(2)).max(0.0)).sqrt() * v;
        let (cells, films, banks, runs, levels) = tiles.iter().fold((0u32, 0u32, 0u32, 0u32, 0u32), |a, t| {
            let wet = t.deep.iter().filter(|&&d| d > 0.0).count() as u32;
            let film: u32 = t.film.iter().map(|r| r.count_ones()).sum();
            let bank = t.top.iter().zip(t.deep.iter()).filter(|(h, &d)| h.is_finite() && d <= 0.0).count() as u32;
            (a.0 + wet, a.1 + film, a.2 + bank, a.3 + t.runs as u32, a.4 + t.level.is_some() as u32)
        });
        log::info!(
            "sheet truth, simulated: {volume:.0} m3 from a spring of {m3_s} m3/s over {steps} steps and ten seconds' rest ({:.1} s): {} tiles, {cells} cells under liquid ({films} of them films) and {banks} banks, {runs} tiles that run, {levels} that are one level; its surface stands at {stands:.3} m, between {:.3} and {:.3} over the deeper cells - drawn against the tree's water at {level:.3} m",
            began.elapsed().as_secs_f32(),
            tiles.len(),
            tops[0],
            tops[tops.len() - 1]
        );
        sim_tiles = Some(tiles);
    }

    // The sheet's tiles, by hand: over each metre cell the mean of the
    // bowl's floor under it (as a tile's ground is the mean of the
    // ground's), and the level wherever that is lower.
    let cell_m = 1.0f64;
    let n = SHEET_TILE as i64;
    let tile_m = cell_m * n as f64;
    let floor_at = |px: f64, pz: f64| -> f64 {
        let d2 = (px / v - c[0]).powi(2) + (pz / v - c[2]).powi(2);
        if d2 < rv * rv {
            ((c[1] - (rv * rv - d2).sqrt()) * v).min(ground)
        } else {
            ground
        }
    };
    // (how deep the water lies over the cell `gx`, `gz` - cells from the
    // world's corner; 0: its floor is not under the level)
    let depth_at = |gx: i64, gz: i64| -> f64 {
        let (ox, oz) = (gx as f64 * cell_m, gz as f64 * cell_m);
        let mut sum = 0.0;
        for i in 0..16 {
            sum += floor_at(ox + ((i % 4) as f64 + 0.5) * 0.25 * cell_m, oz + ((i / 4) as f64 + 0.5) * 0.25 * cell_m);
        }
        let d = level - sum / 16.0;
        if d > 1e-3 { d } else { 0.0 }
    };
    let mut tiles: Vec<SheetTile> = Vec::new();
    for kz in ((z - reach - 2.0) / tile_m).floor() as i64..=((z + reach + 2.0) / tile_m).floor() as i64 {
        for kx in ((x - reach - 2.0) / tile_m).floor() as i64..=((x + reach + 2.0) / tile_m).floor() as i64 {
            let mut top = vec![f32::NEG_INFINITY; (n * n) as usize];
            let mut deep = vec![0f32; (n * n) as usize];
            let mut wet = 0;
            for cz in 0..n {
                for cx in 0..n {
                    let (gx, gz) = (kx * n + cx, kz * n + cz);
                    let d = depth_at(gx, gz);
                    // (a dry cell beside the water is its bank: the level
                    // runs on into it - see `SheetTile`)
                    let bank = d == 0.0 && (0..9).any(|i| depth_at(gx + i % 3 - 1, gz + i / 3 - 1) > 0.0);
                    if d > 0.0 || bank {
                        top[(cx + n * cz) as usize] = level as f32;
                        deep[(cx + n * cz) as usize] = d as f32;
                        wet += (d > 0.0) as u32;
                    }
                }
            }
            if wet > 0 {
                tiles.push(SheetTile {
                    key: [kx, kz],
                    version: 1,
                    cell_m: cell_m as f32,
                    span: [level as f32, level as f32],
                    top: top.into(),
                    deep: deep.into(),
                    held: Arc::new([0; 64]),
                    film: Arc::new([0; 64]),
                    level: None,
                    runs: std::env::var_os("LV_TRUTH_RUNS").is_some(),
                    taken: false,
                });
            }
        }
    }
    if let Some(theirs) = sim_tiles {
        tiles = theirs;
    }

    // The cameras: `dist` from the middle of the water's surface, looking
    // at it from `down` degrees over the horizon - and no lower than a
    // man's height over the ground they stand over.
    let aim = DVec3::new(x, level, z);
    let mut cams: Vec<(f32, f32, Camera)> = Vec::new();
    for dist in [3.0f32, 30.0, 300.0] {
        for down in [60.0f32, 30.0, 8.0] {
            let (sy, cy) = args.yaw_deg.to_radians().sin_cos();
            let (sp, cp) = (-down).to_radians().sin_cos();
            let mut pos = aim - Vec3::new(cy * cp, sp, sy * cp).as_dvec3() * f64::from(dist);
            let stands = near_src.height_m(pos.x, pos.z, 0.1).0;
            // (over the bowl itself the ground is the bowl's floor)
            let over_bowl = ((pos.x - x).powi(2) + (pos.z - z).powi(2)).sqrt() < reach;
            if !over_bowl {
                pos.y = pos.y.max(stands + 1.7);
            }
            let to = aim - pos;
            let pitch = to.y.atan2(to.x.hypot(to.z)) as f32;
            cams.push((dist, down, Camera { pos, yaw: args.yaw_deg.to_radians(), pitch, fov_y }));
        }
    }
    let only: Option<Vec<usize>> =
        std::env::var("LV_TRUTH_CAMS").ok().map(|s| s.split(',').filter_map(|k| k.parse().ok()).collect());
    let chosen: Vec<usize> = (0..cams.len()).filter(|i| only.as_ref().is_none_or(|o| o.contains(i))).collect();

    let frames = args.frames.max(240);
    let mut made = 0u64;
    let mut seen = Vec::new();
    let mut shoot = |streamer: &Streamer, renderer: &mut HeadlessRenderer, gpu_world: &mut GpuWorld, camera: Camera| -> Result<Vec<u8>> {
        // (Until the tree has stood still for so many frames - however
        // many that takes. A limit of eight thousand frames in all was
        // met once, on a machine busy with other work: the picture was of
        // the bowl before it was dug, 68/255 from the other. Two minutes
        // by the clock, and said if they run out.)
        let mut at_rest = 0u32;
        let began = std::time::Instant::now();
        while at_rest < frames {
            if began.elapsed().as_secs() > 120 {
                log::warn!("a picture taken with the tree still changing after two minutes: its figures are not to be trusted");
                break;
            }
            streamer.set_camera(camera.pos.to_array());
            streamer.set_view(camera.basis().z_axis.as_dvec3().to_array());
            made += 1;
            if made % 4 == 0 {
                let drawn_at = renderer.inner.take_seen(&mut seen);
                streamer.set_seen(&seen, drawn_at);
            }
            let writes = streamer.drain_some(UPLOAD_SEGMENT as usize / 2);
            let setup = FrameSetup {
                camera,
                lod_bias: args.lod_bias,
                debug: args.debug,
                beam: args.beam,
                checkerboard: !args.no_cb,
                quarter: !args.half,
                eighth: args.eighth,
                sixteenth: args.sixteenth,
                temporal_start: !args.no_ts,
                eye_submerged: streamer.submerged((camera.pos / VOXEL_SIZE_M as f64).to_array()),
                clearance_vox: streamer.clearance_vox((camera.pos / VOXEL_SIZE_M as f64).to_array()),
                time_s: made as f64 / 250.0,
            };
            let still = writes.is_empty() && streamer.settled();
            renderer.render_streamed(gpu, gpu_world, &writes, &setup)?;
            at_rest = if still { at_rest + 1 } else { 0 };
        }
        // (`--path`: then 64 frames of the camera moving so)
        if let Some(path) = &args.path {
            for i in 1..=64 {
                let camera = path_camera(camera, path, i);
                made += 1;
                let writes = streamer.drain_some(UPLOAD_SEGMENT as usize / 2);
                let setup = FrameSetup {
                    camera,
                    lod_bias: args.lod_bias,
                    debug: args.debug,
                    beam: args.beam,
                    checkerboard: !args.no_cb,
                    quarter: !args.half,
                    eighth: args.eighth,
                    sixteenth: args.sixteenth,
                    temporal_start: !args.no_ts,
                    eye_submerged: streamer.submerged((camera.pos / VOXEL_SIZE_M as f64).to_array()),
                    clearance_vox: streamer.clearance_vox((camera.pos / VOXEL_SIZE_M as f64).to_array()),
                    time_s: made as f64 / 250.0,
                };
                renderer.render_streamed(gpu, gpu_world, &writes, &setup)?;
            }
        }
        renderer.read_pixels(gpu)
    };

    // As a sheet over the dry bowl, from each camera; then the bowl filled
    // in the tree, and the same again.
    // (LV_TRUTH_SAME: in the tree both times - how far apart two pictures
    // of the same water are, taken one after the other as these are: what
    // of the difference is the pictures' own noise.)
    let same = std::env::var_os("LV_TRUTH_SAME").is_some();
    let began = std::time::Instant::now();
    let fill_tree = |live: &mut Live, renderer: &mut HeadlessRenderer| {
        let fill = edits.edit(|l| l.fill_from_below(ball, alpine::terrain::mat::WATER));
        if let Some((flo, fhi)) = edits.edit(|l| l.raise(fill, level_vox - 1)) {
            let (lo, hi) = Edited::reach(flo, fhi);
            live.changed(lo, hi, Who::Hand, Some(renderer));
        }
    };
    if same {
        fill_tree(live, renderer);
    } else {
        renderer.set_sheets(tiles);
    }
    let mut as_sheet = Vec::new();
    for &i in &chosen {
        as_sheet.push(shoot(live.streamer(), renderer, gpu_world, cams[i].2)?);
    }
    renderer.set_sheets(Vec::new());
    if !same {
        fill_tree(live, renderer);
    }
    let mut as_tree = Vec::new();
    for &i in &chosen {
        as_tree.push(shoot(live.streamer(), renderer, gpu_world, cams[i].2)?);
    }
    log::info!("{} pictures in {:.1} s", 2 * chosen.len(), began.elapsed().as_secs_f32());

    // How far apart, over the water: the pixels whose rays come down to
    // its level inside its edge (whatever stands in front of it is the
    // same in both, and counts as no difference).
    let (w, h) = (args.width as usize, args.height as usize);
    let stem = args.out.with_extension("");
    let stem = stem.to_string_lossy();
    let mut worst = [0f64; 4];
    for (k, &i) in chosen.iter().enumerate() {
        let (dist, down, cam) = cams[i];
        // (where a path left the camera)
        let cam = args.path.as_ref().map_or(cam, |p| path_camera(cam, p, 64));
        let (a, b) = (&as_tree[k], &as_sheet[k]);
        let name = format!("{stem}_{dist:.0}m_{down:.0}deg");
        save_png(std::path::Path::new(&format!("{name}_tree.png")), args.width, args.height, a)?;
        save_png(std::path::Path::new(&format!("{name}_sheet.png")), args.width, args.height, b)?;
        let basis = cam.basis();
        let (tan, aspect) = ((fov_y * 0.5).tan(), w as f32 / h as f32);
        let mut diff = vec![-1f32; w * h];
        let (mut count, mut sum, mut most, mut over8, mut whole) = (0u64, 0f64, 0u8, 0u64, 0f64);
        for py in 0..h {
            for px in 0..w {
                let at = px + w * py;
                let d = (0..3).map(|ch| a[at * 4 + ch].abs_diff(b[at * 4 + ch])).max().unwrap();
                whole += d as f64;
                let (ux, uy) = ((px as f32 + 0.5) / w as f32 * 2.0 - 1.0, 1.0 - (py as f32 + 0.5) / h as f32 * 2.0);
                let dir = (basis.z_axis + basis.x_axis * (ux * tan * aspect) + basis.y_axis * (uy * tan)).normalize();
                if dir.y >= -1e-4 {
                    continue;
                }
                let t = (level - cam.pos.y) / f64::from(dir.y);
                let p = cam.pos + dir.as_dvec3() * t;
                if ((p.x - x).powi(2) + (p.z - z).powi(2)).sqrt() > reach {
                    continue;
                }
                diff[at] = d as f32;
                count += 1;
                sum += d as f64;
                most = most.max(d);
                over8 += (d > 8) as u64;
            }
        }
        // Patch by patch, eight pixels square and at least a quarter
        // water: how far apart the pixels of the worst are in the mean -
        // and how far apart the patches' own colours are, theirs and the
        // worst's. (The second is the water's look. A bed seen through
        // water is seen where a ray bent at the surface comes to it, in
        // the tree; under a sheet, where the straight ray did: the same
        // voxels a little to one side, which pixel for pixel is a
        // difference and patch for patch is none.)
        let (mut patch, mut tint, mut tints, mut patches) = (0f64, 0f64, 0f64, 0u32);
        for by in (0..h).step_by(8) {
            for bx in (0..w).step_by(8) {
                let (mut s, mut c) = (0f64, 0u32);
                let (mut ca, mut cb) = ([0f64; 3], [0f64; 3]);
                for py in by..(by + 8).min(h) {
                    for px in bx..(bx + 8).min(w) {
                        let at = px + w * py;
                        if diff[at] >= 0.0 {
                            s += diff[at] as f64;
                            c += 1;
                            for ch in 0..3 {
                                ca[ch] += a[at * 4 + ch] as f64;
                                cb[ch] += b[at * 4 + ch] as f64;
                            }
                        }
                    }
                }
                if c >= 16 {
                    patch = patch.max(s / c as f64);
                    let t = (0..3).map(|ch| (ca[ch] - cb[ch]).abs() / c as f64).fold(0.0, f64::max);
                    tint = tint.max(t);
                    tints += t;
                    patches += 1;
                }
            }
        }
        let mean = sum / count.max(1) as f64;
        let look = tints / patches.max(1) as f64;
        worst[0] = worst[0].max(mean);
        worst[1] = worst[1].max(patch);
        worst[2] = worst[2].max(look);
        worst[3] = worst[3].max(tint);
        log::info!(
            "{dist:>3.0} m, {down:>2.0} deg down: the water's {count} px, pixel for pixel: mean {mean:.2}/255, worst patch {patch:.1}, worst pixel {most}, {:.1}% over 8 | patch for patch: mean {look:.2}, worst {tint:.1} | the whole picture {:.2}  [{name}_tree.png, _sheet.png]",
            over8 as f64 * 100.0 / count.max(1) as f64,
            whole / (w * h) as f64
        );
    }
    log::info!(
        "sheet truth, the worst camera's of each: pixel for pixel mean {:.2}/255 and worst patch {:.1}; patch for patch mean {:.2} and worst {:.1} (the aim: a mean under 2, no patch over 8)",
        worst[0], worst[1], worst[2], worst[3]
    );
    Ok(())
}

/// Launch the standard editor, viewer or command line tools.
pub fn run() -> Result<()> {
    journal::init();
    {
        let raw: Vec<String> = std::env::args().collect();
        if raw.len() >= 4 && raw[1] == "--diff" {
            let tol = raw.get(4).and_then(|t| t.parse().ok()).unwrap_or(0);
            let same = diff_images(&raw[2], &raw[3], tol)?;
            std::process::exit(if same { 0 } else { 1 });
        }
    }
    if std::env::args().nth(1).as_deref() == Some("--font-licenses") {
        print!("{}\n{}", include_str!("../assets/fonts/JetBrainsMono-OFL.txt"),
               include_str!("../../voxel-engine/assets/fonts/OFL.txt"));
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--assets") {
        return assets::run(std::env::args().skip(2));
    }
    if matches!(std::env::args().nth(1).as_deref(), Some("--package" | "--verify-package")) {
        return package::run(std::env::args().skip(1));
    }
    if std::env::args().nth(1).as_deref() == Some("--new-scene") {
        return content::new_scene(std::env::args().skip(2));
    }
    if std::env::args().nth(1).as_deref() == Some("--author") {
        let argv: Vec<_> = std::env::args().skip(2).collect();
        anyhow::ensure!(argv.as_slice() == ["alpine"], "usage: voxel --author alpine");
        let (_, root) = find_scene("alpine")?;
        let mut reg = Registry::core();
        alpine::register(&mut reg);
        return alpine::write_setting(&root, &reg);
    }
    execute(parse_args(std::env::args().skip(1)), content::registry(), None)
}

fn execute(mut args: Args, code: Registry, mut client: Option<runtime::Client>) -> Result<()> {
    anyhow::ensure!(!args.profiler || args.edit,"--profiler needs --edit");
    anyhow::ensure!(args.game.is_some() || args.game_load.is_some() || (args.game_save.is_none() && args.game_for_ms.is_none()),
        "--game-save and --game-for-ms require --game or --game-load");
    let game_slot = args.game_load.as_deref().map(|p| {
        if args.game_previous { game::Slot::previous(p, "previous generation requested") }
        else { game::Slot::load(p) }
    }).transpose()?;
    if let Some(slot) = &game_slot {
        if !args.scene_said { args.scene.clone_from(&slot.scene); }
    } else if !args.scene_said {
        if let Some(entry) = package::player_entry()? {
            args.scene = entry;
            if std::env::args_os().len() == 1 { args.view = true; }
        }
    }
    anyhow::ensure!(args.width > 0 && args.height > 0, "--width and --height must be positive");
    anyhow::ensure!(args.walk_step_m.is_finite() && args.walk_step_m >= 0., "--walk-step-m must be a finite, nonnegative height in metres");
    if args.sheet_bench {
        return sheet_bench();
    }

    let (project, scene_file) = find_scene(&args.scene)?;
    let display = args.view.then(|| display::Display::resolve(&project, &args)).transpose()?;
    let gameplay_input = display.as_ref().map(|display| {
        let path = display.preferences.as_ref().map(|p| p.with_file_name("controls.ron"));
        viewer::gameplay_bindings(&project.input, path, args.bench_secs <= 0.)
            .with_context(|| format!("gameplay bindings in {}", project.root.join("project.ron").display()))
    }).transpose()?;
    if let Some(recipe) = &args.import_model {
        let stack = voxel_scene::Stack::open(&scene_file, &code, &Overrides::default())?;
        let out = voxel_scene::import::model(recipe, &stack, &code)?;
        log::info!("wrote {}", out.display());
        return Ok(());
    }
    let variant = |args: &Args| alpine::Variant { seed: args.seed, depth: args.depth, no_placed: args.no_placed,
        no_forest: args.no_forest, scene_forest: args.scene_forest };
    let mut scene = alpine::open(&scene_file, &code, overrides(&args)?, variant(&args))?;
    if let Some(client) = &mut client {
        client.attach(&mut scene)?;
    }
    let bench_lamp = if args.bench_lamp {
        use voxel_scene::{effects::Light, kinds::Transform, Change, Record};
        anyhow::ensure!(args.view && args.bench_secs > 0., "--bench-lamp requires --view --bench SECONDS");
        let lamp = Record::new("bench.carried-light", "Benchmark lamp")
            .with(&Transform { at: scene.start().at, ..Default::default() })?
            .with(&Light { color: [1., 0.6, 0.25], intensity: 160., radius_m: 18. })?;
        let id = lamp.id.id()?;
        scene.apply(Change::Add(lamp))?;
        log::info!("BENCH carrying a point light (radius 18 m) 6 m ahead of the eye");
        Some(id)
    } else {
        None
    };
    for note in scene.notes() {
        log::warn!("{}: {note}", scene_file.display());
    }
    if args.game.is_some() || game_slot.is_some() {
        let latest = game_slot.as_ref().is_some_and(|s| !s.recovered);
        let result = game::run(scene, &args, game_slot);
        let Err(error) = result else { return Ok(()) };
        if !latest || !error.is::<voxel_scene::SessionVoxelRead>() { return Err(error); }
        let path = args.game_load.as_ref().unwrap();
        let saved = game::Slot::previous(path, &format!("{error:#}"))?;
        if !args.scene_said { args.scene.clone_from(&saved.scene); }
        let (older_project, older_scene) = find_scene(&args.scene)?;
        if older_project.root != project.root {
            // Alpine binds project physics once per process. Start the older
            // project as an ordinary previous-generation launch.
            let status = std::process::Command::new(std::env::current_exe()?)
                .args(std::env::args_os().skip(1)).arg("--game-load-previous").arg(path).status()?;
            anyhow::ensure!(status.success(), "recovered project exited with {status}");
            return Ok(());
        }
        let scene = alpine::open(&older_scene, &code, overrides(&args)?, variant(&args))?;
        return game::run(scene, &args, Some(saved));
    }
    if let Some(goal) = args.nav_to {
        use voxel_sim::navigation::{FollowStatus, GroundLimits, GroundStatus};
        let eye = args.pos.unwrap_or_else(|| scene.start().at.into());
        let mut agent = voxel_sim::character::Character::from_eye(eye);
        agent.max_step_m = args.walk_step_m;
        let (mut world, gravity) = scene.character_world()?;
        let mut search = world.ground_path(agent, goal, GroundLimits::default())?;
        while search.advance(&mut world, 8)? == GroundStatus::Searching {}
        let route = search.route().with_context(|| format!("navigation ended {:?} after {} expansions", search.status(), search.expanded()))?;
        let mut next = 0;
        let mut ticks = 0;
        agent.grounded = true;
        loop {
            match route.walk(&mut next, &mut world, &mut agent, 4.5, gravity, 1. / 250.)? {
                FollowStatus::Walking => ticks += 1,
                FollowStatus::Arrived => break,
                status => anyhow::bail!("navigation follower ended {status:?} at waypoint {next}"),
            }
        }
        let arrived = agent.centre_m - DVec3::Y * agent.half_m.y;
        println!("Reached feet {arrived:?}, {} waypoints, {} search expansions, {ticks} character ticks", route.feet_m().len(), search.expanded());
        return Ok(());
    }
    if let Some(path) = &args.audio_out {
        let length = (args.audio_seconds * f64::from(voxel_audio::RATE)).round();
        anyhow::ensure!(length >= 1. && length <= f64::from((u32::MAX - 36) / 4), "audio duration must fit a stereo PCM WAVE file");
        let start = scene.start();
        let yaw = if args.yaw_said { args.yaw_deg } else { start.yaw_deg }.to_radians();
        let listener = voxel_audio::Listener {
            at: args.view_pos.or(args.pos).unwrap_or_else(|| start.at.into()),
            right: DVec3::new(-f64::from(yaw.sin()), 0., f64::from(yaw.cos())),
        };
        let mut mixer = voxel_audio::Mixer::default();
        mixer.sync(scene.audio())?;
        let mut cues = voxel_scene::audio::MarkerSounds::new(4096);
        cues.sync(scene.audio());
        if cues.is_empty() {
            return voxel_audio::render_wave(path, &mut mixer, listener, length as u32);
        }
        let actors = scene.animations()?;
        let meshes = scene.meshes()?;
        return voxel_audio::render_wave_with(path, &mut mixer, listener, length as u32, |mixer, start, len| {
            let at = |i| f64::from(i) / f64::from(voxel_audio::RATE);
            for &shot in cues.between(at(start), at(start + len), Some(&actors), Some(&meshes))? {
                anyhow::ensure!(mixer.play_one_shot(shot), "cannot play audio emitter {}", shot.id);
            }
            Ok(())
        });
    }
    // (the alpine scene's own source, for what is that scene's alone)
    let near_src = alpine::source(&scene)?;
    let registry = scene.materials().clone();
    let tools = viewer_tools::ViewerTools::read(&scene)?;
    let sheet_liquid = scene.role(voxel_scene::kinds::SHEET_LIQUID).unwrap_or(0);
    let size_vox = 4i64.pow(scene.frame().depth);
    let world_m = size_vox as f32 * VOXEL_SIZE_M;

    if args.probe {
        // grid of ground height / forest density around world center,
        // for choosing camera and tour positions
        // (about `--pos`, if one is said: the ground is asked wherever
        // the world goes, and a place a thousand kilometres out is
        // chosen as one at its middle is. Lakes are where the ground is
        // under the water's level, which is said; and with it the place
        // the scene's own start would be looked for from here - the
        // most forested near 1,350 m - and how far the nearest water is.)
        let near_src = alpine_of(&near_src, "--probe")?;
        let c = world_m as f64 * 0.5;
        let (cx, cz) = args.pos.map_or((c, c), |p| (p.x as f64, p.z as f64));
        let level = near_src.water_level();
        log::info!("about {cx:.0},{cz:.0}: ground height / forest density (%), every 500 m; water stands at {level:.1} m");
        for dz in (-16..=16).step_by(2) {
            let mut row = String::new();
            for dx in (-16..=16).step_by(2) {
                let (x, z) = (cx + dx as f64 * 250.0, cz + dz as f64 * 250.0);
                let h = near_src.height_m(x, z, 0.5).0;
                let d = near_src.forest_density(x, z, h);
                row.push_str(&format!("{:5.0}/{:3.0} ", h, d * 100.0));
            }
            log::info!("z{:+05}: {}", dz * 250, row);
        }
        let (mut best, mut wet) = ((cx, cz, f64::MIN), None::<(f64, f64, f64)>);
        for dz in -14..=14 {
            for dx in -14..=14 {
                let (x, z) = (cx + dx as f64 * 220.0, cz + dz as f64 * 220.0);
                let h = near_src.height_m(x, z, 2.0).0;
                let score = near_src.forest_density(x, z, h) * 3.0 - (h - 1350.0).abs() / 1500.0;
                if score > best.2 {
                    best = (x, z, score);
                }
            }
        }
        for dz in -40..=40 {
            for dx in -40..=40 {
                let (x, z) = (best.0 + dx as f64 * 50.0, best.1 + dz as f64 * 50.0);
                let far = ((dx * dx + dz * dz) as f64).sqrt() * 50.0;
                if near_src.height_m(x, z, 2.0).0 < level - 1.0 && wet.is_none_or(|w| far < w.2) {
                    wet = Some((x, z, far));
                }
            }
        }
        let y = near_src.height_m(best.0, best.1, 0.1).0 + 24.0;
        log::info!(
            "the most forested place near 1,350 m within 3 km: --pos {:.0},{:.1},{:.0} (forest {:.0}%); the nearest water within 2 km of it: {}",
            best.0,
            y,
            best.1,
            near_src.forest_density(best.0, best.1, y - 24.0) * 100.0,
            wet.map_or("none".to_string(), |w| format!("{:.0} m off, at {:.0},{:.0}", w.2, w.0, w.1))
        );
        return Ok(());
    }

    // The ground under a place, as the scene's generator says it (how
    // finely it is asked is part of the question).
    let ground = scene.terrain()?;
    let height = |x: f64, z: f64, step_m: f64, what: &str| -> Result<f64> {
        let ground = ground.as_ref().ok_or_else(|| anyhow::anyhow!("{what}: this scene's ground says nothing of its height"))?;
        Ok(ground.height_m(x, z, step_m))
    };

    let fov_y = scene.start().fov_deg.to_radians();
    let pix_angle = 2.0 * (fov_y * 0.5).tan() / args.height as f32;
    // where the world is built around: --pos, or where the scene starts
    // (for the alpine scene, a place its maker looks for: above the most
    // forested spot near the world's centre)
    let pos = DVec3::from(scene.anchor());
    // what the scene has besides voxels
    let effects = if args.no_effects {
        voxel_engine::effects::Effects::default()
    } else {
        scene.effects().clone()
    };
    // (--gen-bias: the size on screen, in pixels, of the voxels the
    // world is generated down to around its build point. SMALLER IS
    // FINER, and a world twice as fine is about four times the blocks:
    // 0.25 is sixteen times the default world, which no desktop holds.)
    if args.gen_bias < 0.99 {
        log::warn!(
            "--gen-bias {}: a world about {:.0} times as large as the default (smaller is finer)",
            args.gen_bias,
            1.0 / (args.gen_bias * args.gen_bias)
        );
    }
    let gen_angle = (pix_angle * args.gen_bias) as f64;
    // the scene's guided tour, if it has one, and (--tour-stop) one stop
    // of it to stand at
    let tour = scene.tour()?;
    let vista = if args.vista { scene.view("vista")? } else { None };
    let spawns = scene.stage().carrying::<voxel_scene::kinds::Spawn>()?;
    anyhow::ensure!(!args.bench_screenshot || (args.view && args.bench_secs > 0.),
        "--bench-screenshot needs --view or --edit and --bench SECONDS");
    if args.bench_orders {
        anyhow::ensure!(args.view && !args.edit && args.bench_secs > 0., "--bench-orders requires --view --bench SECONDS");
        anyhow::ensure!(args.animation_time.is_none(), "--bench-orders needs a moving simulation, remove --animation-time");
    }
    if args.bench_tripod {
        anyhow::ensure!(args.view && args.bench_secs > 0., "--bench-tripod requires --view --bench SECONDS");
        anyhow::ensure!(args.bench_speed.is_none() && args.bench_agl.is_none(), "--bench-tripod holds position and cannot set a flight speed or altitude");
        log::info!("BENCH tripod, holding the exact start point while looking around");
    }
    let bench_sun = if args.bench_sun {
        anyhow::ensure!(args.view && args.bench_secs > 0., "--bench-sun requires --view --bench SECONDS");
        let (record, sun) = scene.stage().carrying::<voxel_scene::kinds::Sun>()?
            .into_iter().next().context("--bench-sun needs an active Sun")?;
        log::info!("BENCH rotating {:?} at 12 degrees per second", record.id.0);
        Some((record.id.id()?, sun))
    } else {
        None
    };
    let mut flight = scene.stage().part::<Flight>(spawns[0].0)?.unwrap_or_default();
    if let Some(speed) = args.bench_speed {
        flight.speed_m_s = speed;
    }
    if let Some(height) = args.bench_agl {
        flight.over_ground_m = height;
    }
    let mut args = args;
    if !args.yaw_said {
        args.yaw_deg = vista.map_or_else(|| if args.vista { 225.0 } else { scene.start().yaw_deg }, |v| v.yaw_deg);
    }
    if !args.pitch_said {
        args.pitch_deg = vista.map_or_else(|| if args.vista { -6.0 } else { scene.start().pitch_deg }, |v| v.pitch_deg);
    }
    if let Some(stop) = args.tour_stop.and_then(|n| tour.get(n.wrapping_sub(1))) {
        log::info!(
            "tour stop: {} (--view-pos {:.1},{:.1},{:.1} --yaw {:.1} --pitch {:.1})",
            stop.caption, stop.pos[0], stop.pos[1], stop.pos[2], stop.yaw_deg, stop.pitch_deg
        );
        args.view_pos = Some(DVec3::from(stop.pos));
        args.yaw_deg = stop.yaw_deg;
        args.pitch_deg = stop.pitch_deg;
    }
    let args = args;
    if let Some(path) = &args.depth_out {
        anyhow::ensure!(!args.view, "--depth-out is a headless capture option");
        anyhow::ensure!(path != &args.out, "--depth-out and --out must be distinct files");
    }
    // where the camera starts: the build anchor unless told otherwise
    let cam_pos = {
        let mut p = args.view_pos.or(args.pos).unwrap_or_else(|| DVec3::from(scene.start().at));
        if let Some(agl) = args.agl {
            p.y = height(p.x, p.z, 0.1, "--agl")? + agl as f64;
        }
        if args.vista {
            if let Some(view) = vista.filter(|_| args.view_pos.is_none()) {
                p = DVec3::from(view.at);
            } else {
                p.y = height(p.x, p.z, 0.1, "--vista")? + VISTA_AGL_M as f64;
            }
        }
        p
    };

    // The world at full detail, if the cache has it. If it has not, and a
    // person is waiting rather than a measurement: one built `quick_bias`
    // times coarser - at 4, three seconds' work where the full world is
    // forty - which the streamer refines while it is shown, what is on
    // screen first (near the camera it is at full detail as it is: every
    // ring of detail is simply that many times nearer). The full world
    // is built in the background once that has settled, for the next
    // start. Why not always so: a benchmark flown while the streamer is
    // still making up the difference measures that.
    let may_quick = args.quick_bias > 1.0
        && !args.no_stream
        && args.stream_test.is_none() && !args.shift_test
        && args.quick_start.unwrap_or(args.view && args.bench_secs <= 0.0);
    // The scene's trees, from the cache or built (voxel-scene, scene.rs):
    // the near one of its voxel stack, and the far one if its world has
    // one and `--no-far` does not say otherwise. (For the alpine scene
    // the stack is its ground with everything that stands on it placed
    // through the engine's placement layer - or, by `--scene-forest` and
    // `--no-placed`, as the terrain generator draws it.)
    let t_world = std::time::Instant::now();
    let open = OpenOptions {
        cache_dir: project.cache_dir.clone(),
        gen_angle,
        quick: may_quick.then_some(args.quick_bias as f64),
    };
    // A scripted camera flight streams the same authored world as the
    // viewer. Geometry diagnostics and frozen snapshots start fully built.
    let scripted_view = args.path.is_some() && args.stream_test.is_none() && !args.shift_test;
    let cached_start = (args.view || scripted_view) && args.debug == 0.0 && !args.no_stream
        && std::env::var_os("LV_WORLD_HASH").is_none();
    // CPU diagnostics remain usable without a display or Vulkan. A live
    // streamed viewer can consult the actual device before inflating caches.
    let cpu_only = args.stream_test.is_some() || args.shift_test || args.spring_test > 0.0
        || args.blast_test > 0 || args.hang_test || args.lake_test > 0.0
        || std::env::var_os("LV_REGION").is_some()
        || (args.sheet_truth.is_some() && std::env::var_os("LV_TOPS_CHECK").is_some());
    let start_gpu = || -> Result<_> {
        let mut event_loop = args.view.then(winit::event_loop::EventLoop::new).transpose()?;
        let plan = world_budget::DisplayPlan::new(
            event_loop.as_mut().filter(|_| !args.fixed_resolution), [args.width, args.height],
        )?;
        Ok((event_loop, Gpu::new(args.view)?, plan))
    };
    let adapt = may_quick && cached_start && args.view && args.bench_secs <= 0.0 && !cpu_only;
    let early_gpu = adapt.then(start_gpu).transpose()?;
    let budget = |gpu: &Gpu, plan: world_budget::DisplayPlan| gpu.memory_available().map(|free| {
        plan.budget(free).with_actors(client.as_ref().and_then(|c| c.actors.as_ref()))
    });
    let headroom = client.as_ref().map_or(0, |c| c.game.transition_headroom());
    let (built, placements, shared_materials) = if let Some((_, gpu, plan)) = &early_gpu {
        world_budget::streamed(&scene, &open, || budget(gpu, *plan).map(|b| b.initial_cut(headroom)))?
    } else {
        let (mut built, placements) = if cached_start {
            scene.build_streamed_voxels(&open)?
        } else {
            (scene.build_voxels(&open)?, Vec::new())
        };
        let shared = if args.view && !args.no_stream && !cpu_only && std::env::var_os("LV_WORLD_HASH").is_none() {
            world_budget::compact(&mut built)
        } else {
            voxel_engine::stream::SharedMaterials::default()
        };
        (built, placements, shared)
    };
    // ... and over all of it the voxels that have been changed since:
    // what is dug, built or broken in the world. The tree, the simulation
    // and everything else that reads the world read it through this.
    let edits = scene.voxels()?;
    // (what a quick start has yet to build - `deferred` - and how much
    // room each tree will want once it is all there)
    let (world, trees, far_root, world_info, room, deferred) =
        (built.world, built.trees, built.far_root, built.info, built.room, built.deferred);

    if let Ok(spec) = std::env::var("LV_REGION") {
        // diagnostic: what does a region hold at each resolution?
        // LV_REGION="tree,x,y,z,size" in tree units
        let v: Vec<i64> = spec.split(',').map(|s| s.parse().unwrap()).collect();
        let (t, origin, size) = (&trees[v[0] as usize], [v[1], v[2], v[3]], v[4]);
        log::info!("region {origin:?} size {size}: classify {:?}", t.source.classify(origin, size));
        let mut cell = size / 4;
        while cell >= 1 {
            // union of occupancy over the region at this cell size, per y layer
            let n = size / cell;
            let mut layers = vec![0u32; n as usize];
            let mut matc = std::collections::BTreeMap::<u8, u32>::new();
            for bz in 0..n / 4 {
                for by in 0..n / 4 {
                    for bx in 0..n / 4 {
                        let o = [
                            origin[0] + bx * 4 * cell,
                            origin[1] + by * 4 * cell,
                            origin[2] + bz * 4 * cell,
                        ];
                        let mut mats = [0u8; 64];
                        let mut nrm = [0f32; 3];
                        let m = t.source.sample_block(o, cell, &mut mats, &mut nrm);
                        for bit in 0..64 {
                            if m & (1 << bit) != 0 {
                                layers[(by * 4 + ((bit >> 2) & 3)) as usize] += 1;
                                *matc.entry(mats[bit as usize]).or_default() += 1;
                            }
                        }
                    }
                }
            }
            log::info!("  cell {cell}: filled per y layer {layers:?}, materials {matc:?}");
            if n >= 64 {
                break;
            }
            cell /= 4;
        }
        return Ok(());
    }

    if let (Some(spec), true) = (&args.sheet_truth, std::env::var_os("LV_TOPS_CHECK").is_some()) {
        return tops_check(spec[0] as f64, spec[1] as f64, &scene, alpine_of(&near_src, "LV_TOPS_CHECK")?);
    }
    if let Some(delta) = args.stream_test {
        // (--edit-test: what it builds, it builds of the rock the viewer builds with)
        let edits = if args.edit_test { Some((edits, tools.build_material(&scene)?)) } else { None };
        return stream_test(world, trees, &registry, gen_angle, pos, delta, far_root, edits);
    }
    if args.shift_test {
        return shift_test(world, trees, &registry, gen_angle, pos);
    }
    if args.spring_test > 0.0 {
        return spring_test(args.spring_test, args.spring, args.pour, &scene, cam_pos, args.yaw_deg, args.pitch_deg);
    }
    if args.blast_test > 0 {
        return blast_test(args.blast_test, &scene, edits, cam_pos, args.yaw_deg, args.pitch_deg, args.spring_at.map(|at| (at, args.spring)));
    }
    if args.hang_test {
        return hang_test(&scene, edits, cam_pos, args.yaw_deg, args.pitch_deg);
    }
    if args.lake_test > 0.0 {
        let radius = if args.dig > 0.0 { args.dig } else { 8.0 };
        return lake_test(args.lake_test, radius, args.bodies, alpine_of(&near_src, "--lake-test")?, &scene, cam_pos);
    }

    // (the scene's sun and air, with what `--sun-az`, `--sun-el`, `--haze`
    // and `--exposure` said over them)
    let env = scene.env();
    // (the wind the simulation's gases drift on: made of the wind that is
    // shown - the scene's, or none with `--no-effects`)
    let scene_wind = Vec3::from(voxel_scene::sim::gas_wind(effects.wind.as_ref()));

    let animations = scene.animations()?;
    let meshes = scene.meshes()?;
    let formations = animation::Formations::new(scene.crowd()?);
    let (event_loop, mut gpu, plan) = match early_gpu { Some(device) => device, None => start_gpu()? };
    let budget = budget(&gpu, plan);
    // Speculative growth for a larger window needs a known heap ceiling.
    let room = plan.room(&world, room, !args.no_stream && budget.is_some());
    let budget = budget.map(|b| b.leave_for_next(&world, headroom));
    let [node_cap, mat_cap] = world_budget::capacities(&world, room, budget, adapt, gpu.props.limits.max_storage_buffer_range)
        .context("initial world allocation at the requested render resolution and quality")?;
    if !deferred.is_empty() {
        log::info!(
            "no world at full detail in the cache: begun {:.1} s after it was asked for from one {}x coarser, which sharpens as it is shown; the full one is built in the background once it has, for the next start (--full-start: build it first, as before)",
            t_world.elapsed().as_secs_f32(),
            args.quick_bias
        );
    }
    // (to be called once the streamer has made up the difference)
    let after_settle: Option<viewer::AfterSettle> = (!deferred.is_empty()).then(|| {
        let reg = registry.clone();
        Box::new(move || voxel_engine::cache::build_in_background(deferred, reg).ok()) as viewer::AfterSettle
    });
    let mut gpu_world = GpuWorld::new(&mut gpu, &world, node_cap, mat_cap)
        .with_context(|| format!("uploading world geometry ({node_cap} node slots, {mat_cap} material bytes) at {}x{}", args.width, args.height))?;
    log::info!(
        "world on GPU: {:.2} GB in use, {:.2} GB reserved",
        (world.nodes.len() * 18 + world.material_count) as f64 / 1e9,
        gpu_world.bytes() as f64 / 1e9
    );
    // Upload is complete. Release the larger material pool before
    // converting the packed normals and growing the CPU tree.
    drop(world.materials_packed);
    let near_prefabs = world.prefabs;
    let init = StreamInit {
        nodes: world.nodes,
        normals: world_budget::stream_normals(world.normals_packed, gpu_world.node_cap),
        mats_used: world.material_count as u32,
        node_cap: gpu_world.node_cap,
        mat_cap: gpu_world.mat_cap,
        trees,
        registry: registry.clone(),
        gen_angle,
        built_for: pos.to_array(),
        // without hysteresis a settled tree is exactly a fresh build
        hysteresis: args.exact_stream.then_some(1.0),
    };
    let streamer = Streamer::from_shared(init, built.sampled_angles, shared_materials);
    live::queue_placements(&streamer, placements, cam_pos.to_array());
    // The trees are windows on the world, and follow the camera: of a
    // scene whose world has no edge (`Scene::follows`), and unless told
    // not to. What draws them takes where each stands with the
    // streamer's packets (`TraceRenderer::take_window`).
    if scene.follows() && !args.no_follow {
        for tree in 0..1 + far_root.is_some() as usize {
            streamer.follow(tree, true);
        }
    }
    let streaming = !args.no_stream;
    let cam = Camera {
        pos: cam_pos,
        yaw: args.yaw_deg.to_radians(),
        pitch: args.pitch_deg.to_radians(),
        fov_y,
    };

    #[cfg(debug_assertions)]
    let effects_builds = voxel_scene::effects::build_count();
    if let Some(gameplay_input) = gameplay_input {
        // What the viewer's frames are made with: the streamer and, on a
        // thread of its own, the scene's simulation if it runs one.
        let mut live = Live::new(
            streamer,
            live::Options {
                streaming,
                // (LV_NO_SEEN is read by a run without a window alone)
                seen: true,
                // (experiment: LV_QUIET_SETTLE leaves the picture's
                // history alone where rubble has settled)
                quiet_settle: std::env::var_os("LV_QUIET_SETTLE").is_some(),
            },
        );
        live.animation.actors = animations;
        live.animation.meshes = meshes;
        live.animation.formations = formations;
        live.animation.time_override = args.animation_time;
        // An editor preview must not step the authored world during
        // swapchain and shader creation before the first frame.
        if args.edit { live.edit_mode(true); }
        if args.no_sim {
        } else if !scene.simulates() {
            log::info!("the scene \"{}\" names no simulation: the viewer runs without one", scene.name());
        } else {
            live.simulate(scene_sim::simulation(&scene)?, Run::Apart, env.sun_dir, scene_wind);
            if args.bodies > 0 {
                // (`--bodies <n>`: a heap of them ahead, to begin with)
                let (sy, cy) = args.yaw_deg.to_radians().sin_cos();
                live.heap(args.bodies, cam_pos + Vec3::new(cy, 0.0, sy).as_dvec3() * 7.0 + DVec3::Y * 1.5);
            }
        }
        let result = viewer::run(
            event_loop.expect("interactive event loop"), gpu,
            gpu_world,
            live,
            viewer::ViewerConfig {
                walk_step_m: args.walk_step_m,
                client,
                hud: args.hud,
                edit: args.edit,
                profiler: args.profiler,
                allow_follow: !args.no_follow,
                allow_sim: !args.no_sim,
                no_far: args.no_far,
                prefabs: near_prefabs.clone(),
                generation_angle: gen_angle,
                generation_height: args.height,
                frame_reserve: plan.frame(),
                follow: scene.follows() && !args.no_follow,
                exact_stream: args.exact_stream,
                tour: if args.tour { tour } else { Vec::new() },
                effects,
                effects_enabled: !args.no_effects,
                width: args.width,
                height: args.height,
                lod_bias: args.lod_bias,
                debug: args.debug,
                beam: args.beam,
                display: display.expect("viewer display options"),
                temporal_start: !args.no_ts,
                bench_secs: args.bench_secs,
                bench_sun,
                bench_lamp,
                bench_tripod: args.bench_tripod,
                bench_orders: args.bench_orders,
                bench_screenshot: args.bench_screenshot,
                formation_demo: args.formation_demo || args.bench_orders,
                after_settle,
                exit_after_s: args.exit_after_s,
                world: world_info,
                ground: match ground.clone() {
                    Some(ground) => Arc::new(move |x, z| ground.height_m(x, z, 1.0)),
                    // (a scene whose ground says nothing of its height:
                    // what flies over it flies as over a plain at 0 m)
                    None => Arc::new(|_, _| 0.0),
                },
                flight,
                build_with: tools.build_material(&scene).map_err(|error| error.to_string()),
                dig: tools.dig,
                sheet_liquid,
                env,
                light_budget: args.light_budget,
                start_camera: cam,
            },
            scene,
            gameplay_input,
        );
        #[cfg(debug_assertions)]
        if args.bench_secs > 0.0 {
            assert_eq!(voxel_scene::effects::build_count(), effects_builds, "effects rebuilt during the benchmark flight");
        }
        return result;
    }

    // What the frames of a run without a window are made with: the
    // streamer and, if the run asks for one (`--bodies`, `--dig` and the
    // like, below), the scene's simulation, stepped here.
    // (diagnostic: LV_NO_SEEN keeps what the rays met from the streamer)
    let no_seen = std::env::var_os("LV_NO_SEEN").is_some();
    // (LV_QUIET_SETTLE is the viewer's experiment, and is not read here)
    let mut live = Live::new(streamer, live::Options { streaming, seen: !no_seen, quiet_settle: false });
    live.animation.actors = animations;
    live.animation.meshes = meshes;
    live.animation.formations = formations;
    live.animation.time_override = args.animation_time;

    let mut renderer = HeadlessRenderer::for_world(&mut gpu, args.width, args.height, &gpu_world)?;
    renderer.sheet_material = sheet_liquid;
    renderer.inner.bind_world(
        &gpu,
        &gpu_world.nodes,
        &gpu_world.mats,
        &gpu_world.normals,
        world_info,
    );
    renderer.inner.set_materials(&mut gpu, &registry)?;
    renderer.inner.set_local_lights(&mut gpu, scene.local_lights().1)?;
    renderer.inner.set_environment(env);
    // (what a dig throws up is looked for by name, further down)
    let thrown: Vec<(String, usize)> =
        effects.particle_effects.iter().enumerate().map(|(i, e)| (e.name.clone(), i)).collect();
    let effects_too = effects.clone();
    renderer.set_effects(&mut gpu, effects)?;
    renderer.inner.light_budget = args.light_budget;

    // (diagnostic, LV_SHEET_PLANE=<metres>: a sheet lying on the scene's
    // own lake, that deep, in tiles made by hand - every tile within a
    // kilometre and a half of the camera whose ground is all under the
    // lake, each of them one level all over: what the pass makes of a
    // tile that is a plane, and of the tree's own water under a sheet's
    // surface, and what a picture full of such tiles costs it. With no
    // simulation in the run.)
    if let Some(over) = std::env::var("LV_SHEET_PLANE").ok().and_then(|v| v.parse::<f64>().ok()) {
        use voxel_engine::sheet::{SheetTile, SHEET_TILE};
        let near_src = alpine_of(&near_src, "LV_SHEET_PLANE")?;
        let lake = near_src.water_level();
        let v = VOXEL_SIZE_M as f64;
        let level = (((lake + over) / v).round() * v) as f32;
        let (n, tile_m) = (SHEET_TILE as i64, SHEET_TILE as f64);
        let eye = [(cam_pos.x / tile_m).floor() as i64, (cam_pos.z / tile_m).floor() as i64];
        let mut tiles = Vec::new();
        for kz in eye[1] - 24..=eye[1] + 24 {
            for kx in eye[0] - 24..=eye[0] + 24 {
                // (all of it under the lake: asked at nine places first)
                let under = |fx: f64, fz: f64| near_src.height_m((kx as f64 + fx) * tile_m, (kz as f64 + fz) * tile_m, 0.1).0 < lake - 0.3;
                if !(0..9).all(|i| under((i % 3) as f64 * 0.5, (i / 3) as f64 * 0.5)) {
                    continue;
                }
                let deep: Vec<f32> = (0..n * n)
                    .map(|c| {
                        let (px, pz) = ((kx * n + c % n) as f64 + 0.5, (kz * n + c / n) as f64 + 0.5);
                        level - near_src.height_m(px, pz, 0.1).0 as f32
                    })
                    .collect();
                if deep.iter().any(|&d| d <= over as f32) {
                    continue;
                }
                tiles.push(SheetTile {
                    key: [kx, kz],
                    version: 1,
                    cell_m: 1.0,
                    span: [level, level],
                    top: vec![level; (n * n) as usize].into(),
                    deep: deep.into(),
                    held: Arc::new([0; 64]),
                    film: Arc::new([0; 64]),
                    level: std::env::var_os("LV_SHEET_PLANE_CELLS").is_none().then_some(level),
                    runs: false,
                    taken: false,
                });
            }
        }
        let nearest = tiles.iter().min_by_key(|t| (t.key[0] - eye[0]).abs().max((t.key[1] - eye[1]).abs())).map(|t| t.key);
        log::info!(
            "a sheet {over} m deep over the lake (level {lake:.2} m, the sheet's {level:.3}): {} tiles, the nearest {:?} (tiles of {tile_m} m; the camera's {:?})",
            tiles.len(),
            nearest,
            eye
        );
        renderer.set_sheets(tiles);
    }

    if let Some(spec) = &args.sheet_truth {
        sheet_truth(spec, &args, &gpu, &mut gpu_world, &mut renderer, &mut live, &edits, alpine_of(&near_src, "--sheet-truth")?, fov_y, &scene)?;
        drop(live);
        renderer.destroy(&mut gpu);
        gpu_world.destroy(&mut gpu);
        return Ok(());
    }

    // `--bodies <n>`: that many bodies let fall seven metres ahead of
    // the camera and simulated for `--sim-steps` steps (six seconds,
    // unless said) before the first frame; one step more each frame.
    // `--dig <r>`: before that, everything within r metres of where the
    // camera looks is taken out of the world, and what was solid there
    // breaks into pieces.
    let mut bursts: Vec<(usize, [f64; 3], f32)> = Vec::new();
    // (what there is of a simulation is `live`'s: this is said where one
    // is taken for granted)
    const HERE: &str = "the simulation of a run without a window is stepped here";
    let requested_sim = args.bodies > 0 || args.dig > 0.0 || !args.dig_then.is_empty() || args.pour > 0.0
        || args.bridge > 0.0 || args.cloth || args.lump || args.spring_at.is_some();
    let run_simulation = requested_sim || (!args.no_sim && !args.emitter_test && scene.has_sim_entities());
    let triangles = &live.animation.meshes;
    renderer.set_meshes(&mut gpu, &triangles.assets().map(|a| a.geometry()).collect::<Vec<_>>(), triangles.joint_count())?;
    let units = &live.animation.formations.units;
    renderer.set_crowd(&mut gpu, units.models(), units.len())?;
    if !run_simulation && !live.animation.actors.actors.is_empty() {
        renderer.set_body_models(&live.render_models())?;
    }
    if run_simulation {
        let pre_steps = args.sim_steps.unwrap_or(if requested_sim { 360 } else { 0 });
        // (the breaker is one for every dig of the run: it keeps count of
        // the slots its pieces' models are in)
        live.simulate(scene_sim::simulation(&scene)?, Run::Here, env.sun_dir, scene_wind);
        // (What is set up in it before the first frame is done by hand,
        // here, between the calls that are `Live`'s: what digs have done
        // handed on, and the steps before the first frame.)
        renderer.set_body_models(&live.render_models())?;
        let (sim, breaker, _) = live.here().expect(HERE);
        if let Some(table) = near_prefabs.as_deref() {
            renderer.set_body_prefabs(&mut gpu, table)?;
        }
        let (sy, cy) = args.yaw_deg.to_radians().sin_cos();
        if args.pour > 0.0 {
            // (`--pour <r>`: a ball of water r metres in radius let go a
            // little over where the camera looks)
            let (sp, cp) = args.pitch_deg.to_radians().sin_cos();
            match breaker.look(cam_pos, Vec3::new(cy * cp, sp, sy * cp), 200.0) {
                Some((_, before)) => {
                    // (as a sheet: no voxel of the world is made water
                    // for it, and nothing is to be built again)
                    let m3 = scene_sim::pour(&mut sim.world, before + DVec3::Y * f64::from(args.pour + 0.3), args.pour)?;
                    log::info!("poured a ball of {:.1} m of water ({m3:.1} m3) at {:.1},{:.1},{:.1}", args.pour, before.x, before.y, before.z);
                }
                None => log::warn!("--pour: nothing within 200 m of where the camera looks"),
            }
        }
        // (`--dig-row <n>`: n of them side by side, a few degrees apart)
        for k in 0..if args.dig > 0.0 { args.dig_row.max(1) } else { 0 } {
            let (sp, cp) = args.pitch_deg.to_radians().sin_cos();
            let (sy, cy) = (args.yaw_deg + (k as f32 - (args.dig_row.max(1) as f32 - 1.0) * 0.5) * 6.0).to_radians().sin_cos();
            let dir = Vec3::new(cy * cp, sp, sy * cp);
            let breaker = live.breaker().expect(HERE);
            match args.dig_at.map(|at| (at, at)).or_else(|| breaker.look(cam_pos, dir, 600.0)) {
                Some((hit, _)) => {
                    let t = std::time::Instant::now();
                    // (its dust and smoke - gases, in the simulation - are
                    // let out with its change: `Change::apply`)
                    breaker.dig(hit, args.dig, (2.0 + 3.0 * args.dig).min(24.0), if args.dig > 4.0 { 240 } else { 96 });
                    // (and throws up what the viewer's dig does - when the
                    // simulation sets off: see LV_SIM_AFTER)
                    for (name, scale) in scene_sim::dig_throws(&tools.dig, args.dig) {
                        if let Some((_, effect)) = thrown.iter().find(|(n, _)| n == name) {
                            bursts.push((*effect, (hit + DVec3::Y * 0.2).to_array(), scale));
                        }
                    }
                    // The dig's own change and what it cut loose (waited
                    // for here: a run without a window is to be the same
                    // every time). Of each, this: the models of its
                    // pieces to what draws bodies, its rubble to be
                    // thrown up with the dig's, and what is said of it.
                    // The rest is `Live`'s - the streamer, the renderer
                    // and the simulation told.
                    live.land(true, &mut renderer, &mut |change, renderer| {
                        for (slot, shape) in &change.models {
                            renderer.set_body_model(*slot, shape.dims, &shape.mats)?;
                        }
                        scene_sim::throw_rubble(&tools.dig, &effects_too, &change.thrown, |e, at, scale| bursts.push((e, at, scale)));
                        match change.dug {
                            Some(ms) => log::info!(
                                "dug {:.1} m at {:.1},{:.1},{:.1}: {} pieces broke off ({:.1} ms; edits kept: {:?})",
                                args.dig, hit.x, hit.y, hit.z, change.models.len(), ms, edits.read(|l| l.size())
                            ),
                            None => log::info!(
                                "cut loose: {} whole, and {} pieces ({:.1} ms after the dig began)",
                                change.wholes,
                                change.models.len(),
                                t.elapsed().as_secs_f64() * 1e3
                            ),
                        }
                        Ok(())
                    })?;
                }
                None => log::warn!("--dig: nothing within 600 m of where the camera looks"),
            }
        }
        let (sim, _, library) = live.here().expect(HERE);
        let ahead = Vec3::new(cy, 0.0, sy);
        let side = Vec3::new(-sy, 0.0, cy).as_dvec3();
        let mut at = cam_pos + ahead.as_dvec3() * 7.0 + DVec3::Y * 1.5;
        if args.bridge > 0.0 {
            let mid = cam_pos + ahead.as_dvec3() * 10.0 - DVec3::Y * 2.0;
            let half = side * (0.5 * f64::from(args.bridge));
            let n = scene_sim::lay_bridge(&mut sim.world, library, mid - half, mid + half);
            log::info!("a bridge of {n} planks, {:.1} m long", args.bridge);
            at = mid + DVec3::Y * 2.0;
        }
        if args.cloth {
            scene_sim::hang_cloth(&mut sim.world, library, cam_pos + ahead.as_dvec3() * 8.0 + DVec3::Y * 1.0, -ahead);
        }
        if args.lump {
            scene_sim::drop_lump(&mut sim.world, library, cam_pos + ahead.as_dvec3() * 6.0 + side * 2.5 + DVec3::Y * 1.0);
        }
        if let Some(at) = args.spring_at {
            scene_sim::spring(&mut sim.world, at, args.spring);
            log::info!("a spring of {} m3/s at {:.0},{:.0},{:.0}", args.spring, at.x, at.y, at.z);
        }
        scene_sim::drop_heap(&mut sim.world, args.bodies, at);
        if pre_steps == 0 { sim.extract(); }
        let began = std::time::Instant::now();
        let (mut worst, mut total) = (0f32, 0f32);
        for _ in 0..pre_steps {
            // (a step, and what it changed of the world handed on)
            live.step(&mut renderer);
            let ms = live.sim().expect(HERE).world.resource::<voxel_sim::physics::PhysStats>().step_ms;
            worst = worst.max(ms);
            total += ms;
        }
        let sim = live.sim().expect(HERE);
        let st = sim.world.resource::<voxel_sim::runner::SnapshotOut>().0.stats;
        log::info!(
            "simulation: {} bodies, {} steps in {:.2} s ({:.2} ms a step, worst {:.2}); {} awake, {} contacts, {} chunks of the world asked for",
            st.bodies, pre_steps, began.elapsed().as_secs_f32(),
            total / pre_steps.max(1) as f32, worst, st.awake, st.contacts, st.chunks
        );
        if sim.world.has_resource::<voxel_sim::fluid::Flow>() {
            let flow = sim.world.resource::<voxel_sim::fluid::Flow>();
            if flow.steps > 0 {
                let v = VOXEL_SIZE_M as f64;
                log::info!(
                    "liquids: {} steps, {} voxels changed, {} let out of the world's own{}; {} still awake",
                    flow.steps,
                    flow.moved,
                    flow.made(),
                    flow.extent().map_or(String::new(), |(lo, hi)| format!(
                        " (between {:.1},{:.2},{:.1} and {:.1},{:.2},{:.1} m)",
                        lo[0] as f64 * v, lo[1] as f64 * v, lo[2] as f64 * v,
                        (hi[0] + 1) as f64 * v, (hi[1] + 1) as f64 * v, (hi[2] + 1) as f64 * v
                    )),
                    flow.awake()
                );
            }
        }
        {
            // (where they ended up: a body far below the rest has left the world)
            let poses = sim.world.read::<voxel_sim::physics::Pose>();
            let sleeps = sim.world.read::<voxel_sim::physics::Sleep>();
            let mut ys: Vec<(f64, bool)> =
                poses.iter().map(|(e, p)| (p.pos.y, sleeps.get(e).is_some_and(|s| s.asleep))).collect();
            ys.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let (Some(lo), Some(hi)) = (ys.first(), ys.last()) {
                log::info!(
                    "bodies between {:.2} m and {:.2} m up; the five lowest: {}",
                    lo.0,
                    hi.0,
                    ys.iter().take(5).map(|(y, a)| format!("{y:.2}{}", if *a { " asleep" } else { "" })).collect::<Vec<_>>().join(", ")
                );
            }
        }
    }

    // diagnostic: LV_REPLAY=file renders the exact cameras a viewer run
    // recorded (hex bits: pos xyz in f64, then yaw, pitch and clearance
    // in f32, per line)
    let replay: Vec<(Camera, f32)> = std::env::var("LV_REPLAY")
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|text| text.lines().filter_map(|line| replay_camera(line, fov_y)).collect())
        .unwrap_or_default();
    let frames_set_up = std::cell::Cell::new(0u64);
    let setup_for = |camera: Camera, streamer: &Streamer| FrameSetup {
        camera,
        lod_bias: args.lod_bias,
        debug: args.debug,
        beam: args.beam,
        checkerboard: !args.no_cb,
        quarter: !args.half,
                eighth: args.eighth,
        sixteenth: args.sixteenth,
        temporal_start: !args.no_ts,
        eye_submerged: streamer.submerged((camera.pos / VOXEL_SIZE_M as f64).to_array()),
        clearance_vox: streamer.clearance_vox((camera.pos / VOXEL_SIZE_M as f64).to_array()),
        // (a frame is 1/250 s: the same run draws the same particles)
        time_s: {
            frames_set_up.set(frames_set_up.get() + 1);
            frames_set_up.get() as f64 / 250.0
        },
    };
    log::info!(
        "camera at {:.3},{:.3},{:.3} (world built around {:.0},{:.0},{:.0}), world {world_m:.0} m, clearance {:.2} m",
        cam.pos.x,
        cam.pos.y,
        cam.pos.z,
        pos.x,
        pos.y,
        pos.z,
        setup_for(cam, live.streamer()).clearance_vox * VOXEL_SIZE_M
    );
    // A detached diagnostic camera can look down at a tree built for
    // a high flyover. Frozen snapshots cannot request the missing grass.
    if !streaming && cam.pos.distance(pos) * gen_angle >= 4. * VOXEL_SIZE_M as f64 {
        log::warn!(
            "streaming is disabled {:.1} m from the build point. Nearby voxels may be coarse. \
             Use --pos to build around the camera or replace --no-stream with --settle-first",
            cam.pos.distance(pos)
        );
    }
    if args.emitter_test {
        // (`--emitter-test`, emitter_test.rs: the same frames several
        // times over, each with a renderer of its own, made as the one
        // above was. The test edits the loaded scene and discards it.)
        renderer.destroy(&mut gpu);
        let mut scene = scene;
        let mut renderer_for = |gpu: &mut Gpu, width, height| -> Result<HeadlessRenderer> {
            let mut renderer = HeadlessRenderer::for_world(gpu, width, height, &gpu_world)?;
            renderer.inner.bind_world(gpu, &gpu_world.nodes, &gpu_world.mats, &gpu_world.normals, world_info);
            if let Err(error) = renderer.inner.set_materials(gpu, &registry) {
                renderer.destroy(gpu);
                return Err(error);
            }
            renderer.inner.set_environment(env);
            Ok(renderer)
        };
        // (a frame is 1/250 s, by its number: every run draws the same times)
        let setup = |frame: u32| FrameSetup { time_s: frame as f64 / 250.0, ..setup_for(cam, live.streamer()) };
        let result = emitter_test::run(&mut scene, &mut gpu, &mut renderer_for, (args.width, args.height), &setup, args.frames, &args.out);
        drop(live);
        gpu_world.destroy(&mut gpu);
        return result;
    }
    // one frame: tell the streamer where we are, apply what it has, render
    // (LV_SIM_AFTER=n: the simulation stands still for the first n frames -
    // what a dig set going begins once the detail around it has streamed
    // in, as it does for someone playing)
    let sim_after: u32 = std::env::var("LV_SIM_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    // (LV_SIM_UNTIL=n: ... and stands still again from frame n on, so
    // that what flickers in a picture of it is the picture's doing)
    let sim_until: u32 = std::env::var("LV_SIM_UNTIL").ok().and_then(|v| v.parse().ok()).unwrap_or(u32::MAX);
    let mut gas_most = (0u32, 0u32, 0f32, 0u32, 0f32);
    let mut gas_all: Vec<f32> = Vec::new();
    let mut frames_made = 0u32;
    // (LV_SIM_EVERY=n: a step of the simulation every n frames, not every
    // frame - as for someone playing at n times sixty frames a second:
    // how much of a pixel's wait between its samples the simulation
    // moves on is what shows of it in a picture traced sparsely)
    let sim_every: u32 = std::env::var("LV_SIM_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let dig_then = args.dig_then.clone();
    let mut hud = args.hud.then(hud::Hud::default);
    let mut frame = |live: &mut Live, renderer: &mut HeadlessRenderer, gpu: &mut Gpu, camera: Camera| -> Result<PassTimes> {
        frames_made += 1;
        if frames_made > sim_after {
            for (effect, at, scale) in bursts.drain(..) {
                renderer.burst(effect, at, scale);
            }
        }
        // (does the simulation, if there is one, go a step with this
        // frame? - LV_SIM_AFTER, LV_SIM_UNTIL, LV_SIM_EVERY, above)
        let running = frames_made > sim_after && frames_made <= sim_until;
        let steps = running && frames_made % sim_every == 0;
        let mut now = 0.0;
        if let (true, Some((sim, breaker, _))) = (steps, live.here()) {
            // (`--dig-then`: the digs whose time has come)
            let half = 0.5 * sim.dt();
            now = sim.world.resource::<voxel_sim::app::Time>().step as f32 * sim.dt();
            for (at, radius, _) in dig_then.iter().filter(|d| d.2 >= now - half && d.2 < now + half) {
                breaker.dig(*at, *radius, (2.0 + 3.0 * radius).min(24.0), if *radius > 4.0 { 240 } else { 96 });
                for (name, scale) in scene_sim::dig_throws(&tools.dig, *radius) {
                    if let Some((_, effect)) = thrown.iter().find(|(n, _)| n == name) {
                        renderer.burst(*effect, (*at + DVec3::Y * 0.2).to_array(), scale);
                    }
                }
                log::info!("at {now:.1} s: dug {radius:.1} m at {:.1},{:.1},{:.1}", at.x, at.y, at.z);
            }
        }
        // (as far past the last step as this frame is: the gases are
        // drawn between their last two states, as a viewer draws them)
        let on = if running { (frames_made % sim_every) as f32 / sim_every as f32 } else { 1.0 };
        // The frame itself (`Live::frame`): on a frame that steps, what
        // digs have done - of each, the models of its pieces to what
        // draws bodies, its rubble thrown up, and what is said of it are
        // this run's, here - the step, and what it changed; the lists of
        // what is drawn; then the streamer told of the camera, and its
        // writes.
        let writes = live.frame(&camera, Pace::Here { step: steps, on }, renderer, &mut |change, renderer| {
            for (slot, shape) in &change.models {
                renderer.set_body_model(*slot, shape.dims, &shape.mats)?;
            }
            scene_sim::throw_rubble(&tools.dig, &effects_too, &change.thrown, |e, at, scale| renderer.burst(e, at, scale));
            if change.dug.is_none() {
                log::info!("at {now:.1} s: cut loose: {} whole, and {} pieces", change.wholes, change.models.len());
            }
            Ok(())
        })?;
        if let (true, Some(sim)) = (steps, live.sim()) {
            // (what the gases cost at their most, said once at the end)
            let g = scene_sim::gas_stats(&sim.world);
            if g.step_ms > gas_most.2 {
                gas_most = (g.volumes, g.cells, g.step_ms, g.asked, g.ask_ms);
            }
            if g.volumes > 0 {
                gas_all.push(g.step_ms);
            }
        }
        let setup = setup_for(camera, live.streamer());
        if live.simulated() || !live.animation.actors.actors.is_empty() || !live.animation.meshes.actors().is_empty() || live.animation.formations.any() {
            renderer.set_bodies(live.render_bodies(camera.pos, setup.time_s)?.to_vec());
            renderer.set_mesh_frame(live.animation.poses.frame())?;
            if live.animation.formations.any() {
                live.animation.collect_units(camera, [renderer.inner.width, renderer.inner.height])?;
                renderer.set_crowd_frame(&live.animation.formations.frame)?;
            }
        }
        if live.simulated() {
            // (diagnostic: with LV_NO_GAS_DRAW there are none in the list)
            renderer.set_gases(std::mem::take(&mut live.gases));
            renderer.set_sheets(std::mem::take(&mut live.sheets));
        }
        if let Some(hud) = &mut hud {
            let size = [renderer.inner.width, renderer.inner.height];
            renderer.set_overlay(gpu, hud.frame(&camera, size, 1., scene.local_lights().1, None))?;
        }
        renderer.render_streamed(gpu, &mut gpu_world, &writes, &setup)
    };

    if !replay.is_empty() {
        for (i, (camera, clr)) in replay.iter().enumerate() {
            let mut setup = setup_for(*camera, live.streamer());
            setup.clearance_vox = *clr;
            if let Some(overlay) = &mut hud {
                renderer.set_overlay(&mut gpu, overlay.frame(camera, [args.width, args.height], 1., scene.local_lights().1, None))?;
            }
            let t = renderer.render_streamed(&gpu, &mut gpu_world, &[], &setup)?;
            log::info!(
                "replay frame {i}: pos {:?} yaw {:.4} pitch {:.4} clearance {:.2} -> trace {:.2} ms (total {:.2})",
                camera.pos, camera.yaw.to_degrees(), camera.pitch.to_degrees(), clr, t.trace, t.total()
            );
        }
        let pixels = renderer.read_pixels(&gpu)?;
        save_png(&args.out, args.width, args.height, &pixels)?;
        return Ok(());
    }
    if args.yaw_sweep {
        for yaw_deg in (0..360).step_by(45) {
            let camera = Camera {
                yaw: (yaw_deg as f32).to_radians(),
                ..cam
            };
            let mut times = Vec::new();
            for _ in 0..32 {
                times.push(frame(&mut live, &mut renderer, &mut gpu, camera)?);
            }
            let s = steady(&times);
            log::info!(
                "yaw {:3}: first {:.2} ms | steady {:.2} ms (trace {:.2} light {:.2} shade {:.2} resolve {:.2})",
                yaw_deg, times[0].total(), s.total(), s.trace, s.light, s.shade, s.resolve
            );
        }
    } else {
        let mut ray_stats = [0u64; 128];
        let mut ray_frames = 0u32;
        let mut times = Vec::with_capacity(args.frames as usize);
        let mut camera = cam;
        let mut worst_px: Vec<f32> = Vec::new();
        let t_path = std::time::Instant::now();
        let stop_slow: f64 = std::env::var("LV_STOP_SLOW_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(f64::MAX);
        // (how long each frame took by the clock, this loop's work and the
        // wait for the GPU together: frames follow one another without
        // pause, so this is the rate frames are made at with no window
        // to show them in)
        let mut walls: Vec<f32> = Vec::with_capacity(args.frames as usize);
        let frame_times_path = std::env::var_os("LV_FRAME_TIMES");
        let mut stream_times = Vec::new();
        let mut wall = std::time::Instant::now();
        let slow_last: Option<(u32, u64)> = std::env::var("LV_SLOW_LAST").ok().and_then(|v| {
            let (n, ms) = v.split_once(':')?;
            Some((n.parse().ok()?, ms.parse().ok()?))
        });
        // (diagnostic, LV_SEQ=<prefix>:<every>[:<from>]: a picture every
        // so many frames from frame `from` on, as <prefix>_<frame>.png -
        // what moves in a picture is judged from a run of them, not from
        // its last frame; LV_SEQ_CROP=x,y,w,h keeps that much of each)
        let seq: Option<(String, u32, u32)> = std::env::var("LV_SEQ").ok().and_then(|v| {
            let mut it = v.split(':');
            let prefix = it.next()?.to_string();
            let every: u32 = it.next()?.parse().ok()?;
            let from: u32 = it.next().and_then(|f| f.parse().ok()).unwrap_or(0);
            Some((prefix, every.max(1), from))
        });
        let seq_crop: Option<[u32; 4]> = std::env::var("LV_SEQ_CROP").ok().and_then(|v| {
            let n: Vec<u32> = v.split(',').filter_map(|c| c.parse().ok()).collect();
            (n.len() == 4).then(|| [n[0], n[1], n[2], n[3]])
        });
        // (`--path bench`: where its f32 steps are counted from)
        let bench_from = glam::DVec3::from(world_info.corners[0].map(|c| c as f64 * VOXEL_SIZE_M as f64));
        // (`--shift-at`: the frames each forced move's packet was applied
        // in, and - from a dozen frames before the first - how far each
        // frame is from the one before it)
        let watch_from = args.shift_at.iter().map(|s| s.0).min().map(|f| f.saturating_sub(12)).or(args.watch.map(|w| w.0));
        // (... to sixty frames past the last: a picture read back every
        // frame is forty milliseconds of each)
        let watch_upto = args.shift_at.iter().map(|s| s.0).max().map_or(args.watch.map_or(0, |w| w.1), |f| f + 60);
        if args.settle_first && streaming {
            // For frame-for-frame captures, both runs must finish warm-up
            // at the same simulation tick even if their streamers land
            // the last work at different times.
            let fixed = std::env::var("LV_SETTLE_FRAMES").ok()
                .map(|value| value.parse::<u32>()).transpose()
                .context("LV_SETTLE_FRAMES must be a positive frame count")?;
            anyhow::ensure!(fixed != Some(0), "LV_SETTLE_FRAMES must be positive");
            let mut held = 0u32;
            let limit = fixed.unwrap_or(60_000);
            while held < limit {
                frame(&mut live, &mut renderer, &mut gpu, camera)?;
                held += 1;
                if fixed.is_none() && held % 3000 == 0 && live.streamer().settled() {
                    break;
                }
            }
            anyhow::ensure!(live.streamer().settled(), "streamer still busy after {held} warm-up frames");
            log::info!("--settle-first: the streamer caught up with the first view in {held} frames");
        }
        let mut watched: Option<Vec<u8>> = None;
        let mut moved_at: Vec<u32> = Vec::new();
        for i in 0..args.frames.max(1) {
            for (_, by, tree) in args.shift_at.iter().filter(|s| s.0 == i) {
                log::info!("frame {i}: tree {tree}'s window asked to move {by:?} shift cells");
                live.streamer().shift(*tree, *by);
            }
            let corners_before = renderer.inner.corners();
            if let Some(p) = &args.path {
                if let Some(speed) = p.strip_prefix("bench:") {
                    // The viewer's benchmark flight: forward with a slow
                    // weave, following the terrain. `bench:<m/s>` at a
                    // fixed 100 fps; `bench:<m/s>@<fps>` at another rate.
                    // (The weave goes by time: only `bench:40@<the
                    // viewer's frame rate>` flies the track the viewer's
                    // `--bench` does. `bench:16.7` covers the same
                    // distance in as many frames, on another track.)
                    let (speed, fps) = speed.split_once('@').unwrap_or((speed, "100"));
                    let (speed, step): (f32, f32) =
                        (speed.parse().unwrap_or(flight.speed_m_s), 1.0 / fps.parse().unwrap_or(100.0f32));
                    let t = i as f32 * step;
                    camera.yaw = cam.yaw + flight.weave_rad * (t * 0.17).sin();
                    let (sy, cy) = camera.yaw.sin_cos();
                    let heading = Vec3::new(cy, 0.0, sy);
                    // (Each frame's place is the last one's and a step,
                    // rounded to f32 as it was when the camera was one:
                    // the flight this is measured against is that one,
                    // frame for frame. In f32 from where the detailed
                    // tree was built, which at the scene's own start is
                    // the world's origin, as it was - and a thousand
                    // kilometres out is still a step of millimetres.)
                    let mut at = (camera.pos - bench_from).as_vec3();
                    at += heading * speed * step;
                    let q = at;
                    let mut g = height(q.x as f64 + bench_from.x, q.z as f64 + bench_from.z, 1.0, "--path bench")?;
                    for ahead in flight.look_ahead_m {
                        let a = q + heading * ahead;
                        g = g.max(height(a.x as f64 + bench_from.x, a.z as f64 + bench_from.z, 1.0, "--path bench")?);
                    }
                    at.y += ((g - bench_from.y) as f32 + flight.over_ground_m - at.y) * (step * 1.5).min(1.0);
                    camera.pos = bench_from + at.as_dvec3();
                    camera.pitch = cam.pitch + 0.05 * (t * 0.23).sin();
                } else {
                    camera = path_camera(cam, p, i);
                }
            }
            if let Some((n, ms)) = slow_last {
                // (diagnostic, LV_SLOW_LAST=<frames>:<ms>: the last frames
                // of the path with a pause before each - the same steps
                // of the camera, and a streamer with all the time it
                // wants: the moving picture as it is with no lag)
                if i + n >= args.frames {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
            }
            times.push(frame(&mut live, &mut renderer, &mut gpu, camera)?);
            walls.push(wall.elapsed().as_secs_f32() * 1e3);
            if frame_times_path.is_some() {
                use std::sync::atomic::Ordering::Relaxed;
                let streamer = live.streamer();
                let stats = streamer.stats();
                stream_times.push((stats.rebuilt.load(Relaxed), stats.queued_bytes.load(Relaxed), streamer.settled()));
            }
            let corners = renderer.inner.corners();
            if corners != corners_before {
                moved_at.push(i);
                log::info!(
                    "frame {i}: a window's move applied: the trees' corners {:?} (shift cells: {:?}, {:?}); the frame {:.2} ms of the GPU, {:.2} ms by the clock",
                    corners,
                    corners[0].map(|c| c / (world_info.root_size_vox as i64 / 16).max(1)),
                    corners[1].map(|c| c / (world_info.far_size as i64 / 16).max(1)),
                    times.last().unwrap().total(),
                    walls.last().unwrap()
                );
            }
            if watch_from.is_some_and(|from| i >= from && i <= watch_upto) {
                let px = renderer.read_pixels(&gpu)?;
                if let Some(before) = &watched {
                    let n = (args.width * args.height) as f64;
                    let (mut sum, mut over, mut most) = (0u64, 0u64, 0u8);
                    for (a, b) in before.chunks_exact(4).zip(px.chunks_exact(4)) {
                        let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                        sum += d as u64;
                        over += (d > 8) as u64;
                        most = most.max(d);
                    }
                    // (at rest N: the frame was drawn as the Nth with
                    // neither the camera moved nor the world edited
                    // within sight; 0: as one in which either was)
                    log::info!(
                        "frame {i} against the one before: mean {:.4}/255, {:.4}% of pixels beyond 8, most {most}, at rest {}{}",
                        sum as f64 / n,
                        over as f64 * 100.0 / n,
                        renderer.inner.at_rest(),
                        if corners != corners_before { "  <- the move" } else { "" }
                    );
                }
                watched = Some(px);
            }
            if let Some((prefix, every, from)) = &seq {
                if i >= *from && (i - *from) % *every == 0 {
                    let px = renderer.read_pixels(&gpu)?;
                    let name = format!("{prefix}_{i:05}.png");
                    match seq_crop {
                        Some([x, y, w, h]) => {
                            let (w, h) = (w.min(args.width - x.min(args.width)), h.min(args.height - y.min(args.height)));
                            let mut part = Vec::with_capacity((w * h * 4) as usize);
                            for row in y..y + h {
                                let a = ((row * args.width + x) * 4) as usize;
                                part.extend_from_slice(&px[a..a + (w * 4) as usize]);
                            }
                            save_png(std::path::Path::new(&name), w, h, &part)?;
                        }
                        None => save_png(std::path::Path::new(&name), args.width, args.height, &px)?,
                    }
                }
            }
            wall = std::time::Instant::now();
            if args.debug == 2.0 {
                // what the rays did, over the second half of the run
                let st = renderer.take_trace_stats();
                if i >= args.frames / 2 {
                    let far_before = ray_stats[126];
                    for (a, b) in ray_stats.iter_mut().zip(st) {
                        *a += b as u64;
                    }
                    ray_stats[126] = far_before;
                    ray_stats[127] = st[127] as u64;
                    ray_stats[126] = ray_stats[126].max(st[126] as u64);
                    ray_frames += 1;
                }
            }
            if times.last().unwrap().total() > stop_slow {
                log::warn!(
                    "frame {i} took {:.1} ms at --view-pos {:.3},{:.3},{:.3} --yaw {:.4} --pitch {:.4}: stopping here",
                    times.last().unwrap().total(),
                    camera.pos.x, camera.pos.y, camera.pos.z,
                    camera.yaw.to_degrees(), camera.pitch.to_degrees()
                );
                break;
            }
            worst_px.push(
                live.streamer().stats().worst_px_milli.load(std::sync::atomic::Ordering::Relaxed) as f32
                    / 1000.0,
            );
        }
        for &at in &moved_at {
            // (a window's move in a flight: its frame and the ten after,
            // against the flight's own slowest hundredth)
            let mut all: Vec<f64> = times.iter().map(|t| t.total()).collect();
            all.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p99 = all[(all.len() * 99 / 100).min(all.len() - 1)];
            let mut by_clock = walls.clone();
            by_clock.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let clock99 = by_clock[(by_clock.len() * 99 / 100).min(by_clock.len() - 1)];
            let upto = (at as usize + 11).min(times.len());
            let span: Vec<String> = times[at as usize..upto].iter().map(|t| format!("{:.2}", t.total())).collect();
            let clock: Vec<String> = walls[at as usize..upto].iter().map(|w| format!("{w:.2}")).collect();
            log::info!(
                "the move applied in frame {at}: that frame and the ten after, ms of the GPU: {}; by the clock: {}; the run's slowest hundredth is from {p99:.2} ms of the GPU, {clock99:.2} ms by the clock",
                span.join(" "),
                clock.join(" ")
            );
        }
        if args.path.is_some() && streaming {
            // how far behind the LOD ran while the camera moved
            let secs = t_path.elapsed().as_secs_f32();
            let moved = (camera.pos - cam.pos).length() as f32;
            let mut w = worst_px[worst_px.len() / 4..].to_vec();
            w.sort_by(|a, b| a.partial_cmp(b).unwrap());
            log::info!(
                "flight: {:.0} m in {:.2} s = {:.0} m/s; coarsest waiting block: median {:.2} px, p95 {:.2} px, max {:.2} px",
                moved,
                secs,
                moved / secs,
                w[w.len() / 2],
                w[w.len() * 95 / 100],
                w[w.len() - 1]
            );
        }
        if args.path.is_some() {
            log::info!(
                "path ends at --pos {:.3},{:.3},{:.3} --yaw {:.4} --pitch {:.4}",
                camera.pos.x,
                camera.pos.y,
                camera.pos.z,
                camera.yaw.to_degrees(),
                camera.pitch.to_degrees()
            );
        }
        if let Ok(pre) = std::env::var("LV_PRE_SETTLE") {
            // diagnostic: the frame as it is when the motion stops
            let px = renderer.read_pixels(&gpu)?;
            save_png(std::path::Path::new(&pre), args.width, args.height, &px)?;
        }
        if let (Ok(frozen), true) = (std::env::var("LV_FROZEN"), streaming) {
            // diagnostic: the view the motion ends on, drawn to convergence
            // with the tree as the streamer had left it at that moment.
            // Against the settled frame, that is exactly what its lag
            // costs on screen.
            live.streamer().pause(true);
            for _ in 0..300 {
                frame(&mut live, &mut renderer, &mut gpu, camera)?;
            }
            let px = renderer.read_pixels(&gpu)?;
            save_png(std::path::Path::new(&frozen), args.width, args.height, &px)?;
            live.streamer().pause(false);
        }
        if args.settle && streaming {
            // hold the final view until the LOD has caught up, then long
            // enough for lighting and the temporal resolve to converge
            // (history weighs 0.96 per traced frame: 240 frames leave 0.7%)
            let t0 = std::time::Instant::now();
            let mut extra = 0;
            while !live.streamer().settled() {
                frame(&mut live, &mut renderer, &mut gpu, camera)?;
                extra += 1;
            }
            for _ in 0..240 {
                frame(&mut live, &mut renderer, &mut gpu, camera)?;
            }
            if std::env::var_os("LV_REST_COST").is_some() {
                // diagnostic: what a frame costs at rest in the tree as
                // streaming has left it (tools/measure/long_flight.sh)
                let mut ts = Vec::new();
                for _ in 0..300 {
                    ts.push(frame(&mut live, &mut renderer, &mut gpu, camera)?);
                }
                let m = steady(&ts);
                log::info!(
                    "at rest where the path ended: {:.2} ms (schedule {:.2} trace {:.2} light {:.2} shade {:.2} resolve {:.2})",
                    m.total(), m.schedule, m.trace, m.light, m.shade, m.resolve
                );
            }
            log::info!(
                "LOD settled after {} more frames ({:.2} s)",
                extra,
                t0.elapsed().as_secs_f32()
            );
        }
        if ray_frames > 0 {
            let f = ray_frames as f64;
            for (name, b) in [("pattern rays", 0usize), ("hole rays", 32)] {
                let r = &ray_stats[b..];
                let rays = (r[0] as f64).max(1.0);
                let hist: Vec<String> = (0..24)
                    .map(|k| format!("{:.1}", r[8 + k] as f64 / rays * 100.0))
                    .collect();
                log::info!(
                    "{name}: {:.0} per frame, {:.1} iterations each ({:.1} going down a level, {:.1} of those before the first step; {:.1} levels climbed), lanes busy {:.0}% (subgroups of {}), {:.1}% continued in the far tree, {:.1}% with a gap",
                    r[0] as f64 / f,
                    r[1] as f64 / rays,
                    r[3] as f64 / rays,
                    r[4] as f64 / rays,
                    r[5] as f64 / rays,
                    r[1] as f64 / (r[2] as f64).max(1.0) * 100.0,
                    ray_stats[127],
                    r[6] as f64 / rays * 100.0,
                    r[7] as f64 / rays * 100.0,
                );
                log::info!("{name}: % of rays by iterations, eight to a bin: {}", hist.join(" "));
            }
            let pair = |n: usize, c: usize, s: usize| -> String {
                let total: u64 = ray_stats[c..c + n].iter().sum();
                (0..n)
                    .map(|k| {
                        format!(
                            "{:.0}%:{:.0}",
                            ray_stats[c + k] as f64 / (total as f64).max(1.0) * 100.0,
                            ray_stats[s + k] as f64 / (ray_stats[c + k] as f64).max(1.0)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            if ray_stats[112] > 0 {
                log::info!(
                    "{:.1}% of rays went through transparent matter, {:.1} iterations each inside it",
                    ray_stats[112] as f64 / (ray_stats[0] as f64).max(1.0) * 100.0,
                    ray_stats[113] as f64 / ray_stats[112] as f64
                );
            }
            let far_m = f32::from_bits(ray_stats[126] as u32) as f64 * VOXEL_SIZE_M as f64;
            log::info!(
                "farthest surface on screen: {:.0} km ({:.0} miles)",
                far_m / 1000.0,
                far_m / 1609.344
            );
            log::info!(
                "by how far short of the hit the ray started, in footprints (<2, <4, ... >=128), share:iterations {}",
                pair(8, 64, 72)
            );
        }
        if let Some(path) = frame_times_path {
            // CPU wall intervals, GPU passes and the streamer's state after
            // each displayed frame, including the first overlay uploads.
            let mut out = String::from("frame,total,schedule,trace,light,shade,resolve,effects,wall_ms,rebuilt,queued_bytes,settled\n");
            for (i, (t, &(rebuilt, queued, settled))) in times.iter().zip(&stream_times).enumerate() {
                out += &format!(
                    "{i},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{rebuilt},{queued},{settled}\n",
                    t.total(), t.schedule, t.trace, t.light, t.shade, t.resolve, t.effects, walls[i]
                );
            }
            std::fs::write(path, out)?;
        }
        let s = steady(&times);
        let mut totals: Vec<f64> = times[times.len() / 2..].iter().map(|t| t.total()).collect();
        totals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        if walls.len() > 200 && args.path.is_some() {
            // (past the first tenth: the tree settling in)
            let mut w = walls[walls.len() / 10..].to_vec();
            w.sort_by(|a, b| a.total_cmp(b));
            let mean = w.iter().sum::<f32>() / w.len() as f32;
            let low = w[((w.len() * 99).div_ceil(100)).saturating_sub(1)];
            log::info!(
                "by the clock, frame after frame with no window: avg {:.0} fps ({:.2} ms) | 1% low {:.0} fps ({:.2} ms)",
                1e3 / mean,
                mean,
                1e3 / low,
                low
            );
        }
        log::info!(
            "{} frame(s) @ {}x{}: first {:.2} ms | steady {:.2} ms = {:.0} fps, p99 {:.2} ms (pyramid {:.2} beam {:.2} schedule {:.2} trace {:.2} light {:.2} shade {:.2} resolve {:.2} effects {:.2})",
            times.len(), args.width, args.height, times[0].total(),
            s.total(), 1000.0 / s.total(),
            totals[((totals.len() as f64 * 0.99) as usize).min(totals.len() - 1)],
            s.pyramid, s.beam, s.schedule, s.trace, s.light, s.shade, s.resolve, s.effects
        );
        if s.sheet > 0.004 {
            // (with liquid lying in sheets: what laying it in costs, and
            // the rays up off water - both within `trace`)
            log::info!("of the trace: sheets laid in {:.3} ms, mirrored rays {:.3} ms", s.sheet, s.trace_parts[4]);
        }
        if s.effects > 0.0 {
            // (what is drawn over the frame, part by part - and each
            // part in the slowest hundredth of the frames by it)
            let worst = |k: usize| {
                let mut v: Vec<f64> = times.iter().map(|t| t.effects_parts[k]).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                v[((v.len() as f64 * 0.99) as usize).min(v.len() - 1)]
            };
            log::info!(
                "of effects: the gases' picture {:.3} ms (p99 {:.3}), bodies {:.3}, the gases laid over the frame {:.3} (p99 {:.3}), particles {:.3}",
                s.effects_parts[0], worst(0), s.effects_parts[1], s.effects_parts[2], worst(2),
                (s.effects - s.effects_parts.iter().sum::<f64>() - s.hud).max(0.0)
            );
        }
        if args.hud {
            let mut costs: Vec<_> = times[times.len() / 2..].iter().map(|t| t.hud).collect();
            costs.sort_by(f64::total_cmp);
            log::info!("HUD GPU {:.3} ms median, {:.3} ms p99", s.hud, costs[(costs.len() * 99 / 100).min(costs.len() - 1)]);
        }
        if let Ok(path) = std::env::var("LV_DUMP_TIMES") {
            // diagnostic: per-frame pass times, one line a frame
            let text: String = times
                .iter()
                .map(|t| {
                    // (after the total: the trace's parts, as the viewer
                    // writes them)
                    // (... and last, the pass that lays sheets of liquid in)
                    format!(
                        "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\n",
                        t.schedule, t.trace, t.light, t.shade, t.resolve, t.total(),
                        t.trace_parts[0], t.trace_parts[1], t.trace_parts[2], t.trace_parts[3], t.trace_parts[4], t.sheet
                    )
                })
                .collect();
            let _ = std::fs::write(path, text);
        }
        if times.len() >= 200 {
            // the slowest 1% of frames, pass by pass
            let tail = &times[times.len() / 4..];
            let mut order: Vec<usize> = (0..tail.len()).collect();
            order.sort_by(|&a, &b| tail[b].total().partial_cmp(&tail[a].total()).unwrap());
            let worst = &order[..(order.len() / 100).max(1)];
            let m = |f: fn(&PassTimes) -> f64| worst.iter().map(|&i| f(&tail[i])).sum::<f64>() / worst.len() as f64;
            log::info!(
                "slowest 1% of frames: total {:.2} ms (pyramid {:.2} schedule {:.2} trace {:.2} light {:.2} shade {:.2} resolve {:.2})",
                m(|t| t.total()), m(|t| t.pyramid), m(|t| t.schedule), m(|t| t.trace), m(|t| t.light), m(|t| t.shade), m(|t| t.resolve)
            );
        }
        {
            use std::sync::atomic::Ordering::Relaxed;
            let st = live.streamer().stats();
            if std::env::var_os("LV_STREAM_STATS").is_some() {
                // (diagnostic: what the streamer did, whatever it did)
                log::info!(
                    "streamer: {} refined, {} coarsened, {} probes found something, {} rebuilt, {} pending, {} passes; plan {:.2} select {:.2} generate {:.2} apply {:.2} s",
                    st.refined.load(Relaxed), st.coarsened.load(Relaxed), st.probed.load(Relaxed), st.rebuilt.load(Relaxed),
                    st.pending.load(Relaxed), st.passes.load(Relaxed),
                    st.plan_us.load(Relaxed) as f64 * 1e-6, st.select_us.load(Relaxed) as f64 * 1e-6,
                    st.gen_us.load(Relaxed) as f64 * 1e-6, st.apply_us.load(Relaxed) as f64 * 1e-6
                );
            }
            if st.refined.load(Relaxed) + st.coarsened.load(Relaxed) > 0 {
                log::info!(
                    "lod stream: {} refined, {} coarsened, {} pending, {} out-of-space | streamer time: plan {:.2} select {:.2} generate {:.2} apply {:.2} pack {:.2} s over {} passes, {} missed by incremental planning",
                    st.refined.load(Relaxed),
                    st.coarsened.load(Relaxed),
                    st.pending.load(Relaxed),
                    st.out_of_space.load(Relaxed),
                    st.plan_us.load(Relaxed) as f32 * 1e-6,
                    st.select_us.load(Relaxed) as f32 * 1e-6,
                    st.gen_us.load(Relaxed) as f32 * 1e-6,
                    st.apply_us.load(Relaxed) as f32 * 1e-6,
                    st.pack_us.load(Relaxed) as f32 * 1e-6,
                    st.passes.load(Relaxed),
                    st.replanned.load(Relaxed),
                );
            }
        }
        let mut pixels = renderer.read_pixels(&gpu)?;
        if args.flicker > 0 {
            // Temporal stability at rest: how much each pixel changes from
            // one frame to the next once everything has converged. Output
            // is a heat map of the mean change (x8, white = 32/255).
            let n = (args.width * args.height) as usize;
            let mut acc = vec![0u32; n];
            let mut prev = pixels.clone();
            // (With a simple --path, the camera goes on along it: how much
            // the picture changes from frame to frame in a slow move, of
            // which what the move itself changes is the smallest part.)
            // (With a simple --path, the camera goes on along it, and what
            // is measured is how a pixel flashes as the picture moves: half
            // its difference from the mean of the frames before and after,
            // which a picture sliding evenly across the screen keeps
            // small and a pixel that jumps and comes back does not.)
            let moving = args.path.as_deref().filter(|p| !p.starts_with("bench:"));
            let mut before: Option<Vec<u8>> = None;
            for k in 0..args.flicker {
                let camera = moving.map_or(camera, |p| path_camera(cam, p, args.frames + k));
                frame(&mut live, &mut renderer, &mut gpu, camera)?;
                let cur = renderer.read_pixels(&gpu)?;
                if moving.is_some() {
                    if let Some(b0) = &before {
                        for (i, ((a, b), c)) in
                            b0.chunks_exact(4).zip(prev.chunks_exact(4)).zip(cur.chunks_exact(4)).enumerate()
                        {
                            acc[i] += (0..3)
                                .map(|ch| (a[ch] as i32 + c[ch] as i32 - 2 * b[ch] as i32).unsigned_abs() / 2)
                                .max()
                                .unwrap();
                        }
                    }
                    before = Some(std::mem::replace(&mut prev, cur));
                } else {
                    for (i, (a, b)) in prev.chunks_exact(4).zip(cur.chunks_exact(4)).enumerate() {
                        acc[i] += (0..3).map(|c| a[c].abs_diff(b[c]) as u32).max().unwrap();
                    }
                    prev = cur;
                }
            }
            let f = args.flicker as f64;
            let mut vals: Vec<f64> = acc.iter().map(|&a| a as f64 / f).collect();
            for (px, v) in pixels.chunks_exact_mut(4).zip(&vals) {
                let h = (v * 8.0).min(255.0) as u8;
                px[0] = h;
                px[1] = h;
                px[2] = h;
            }
            let mean = vals.iter().sum::<f64>() / n as f64;
            let over2 = vals.iter().filter(|&&v| v > 2.0).count() as f64 * 100.0 / n as f64;
            let over8 = vals.iter().filter(|&&v| v > 8.0).count() as f64 * 100.0 / n as f64;
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            log::info!(
                "flicker over {} frames: mean {:.3}/255 per frame, p99 {:.2}, {:.2}% of pixels > 2, {:.3}% > 8",
                args.flicker, mean, vals[(n as f64 * 0.99) as usize], over2, over8
            );
        }
        if let (Some(sim), Some(breaker)) = (live.sim(), live.breaker()) {
            // (LV_SAY_LAIN: where each thing that came down whole was
            // written, how far from level it lies and how long it was
            // a body - to put a camera by one)
            if std::env::var_os("LV_SAY_LAIN").is_some() && sim.world.has_resource::<voxel_sim::rubble::Census>() {
                let census = sim.world.resource::<voxel_sim::rubble::Census>();
                let phase = *sim.world.resource::<voxel_sim::voxels::WorldVoxels>().phases();
                for (at, up, age) in &census.lain {
                    log::info!("a tree lies at {:.1},{:.1},{:.1}: {:.0} degrees from level, {age:.1} s after it was cut", at[0], at[1], at[2], up.asin().to_degrees());
                }
                let st = *sim.world.resource::<voxel_sim::physics::PhysStats>();
                log::info!(
                    "written: {:?} pieces and whole things ({:?} moving, {:?} with nothing under them; {:?} hang now); {} bodies are left ({} awake, {} of them whole things); {} slots free",
                    census.written,
                    census.moving,
                    census.unheld,
                    breaker.settled().map_or([0, 0], |s| s.hanging(&edits, &phase)),
                    st.bodies,
                    st.awake,
                    sim.world.read::<voxel_sim::rubble::Fallen>().len(),
                    breaker.slots().free(),
                );
            }
            // (LV_PROBE=x,y,z,r: what stands within r metres of there
            // that is not the ground - each column of it: where, from
            // how high to how high, of what material, and whether it
            // was put there since the world was made)
            if let Some(v) = std::env::var("LV_PROBE").ok().map(|v| v.split(',').filter_map(|c| c.parse::<f64>().ok()).collect::<Vec<_>>()).filter(|v| v.len() == 4) {
                let phase = *sim.world.resource::<voxel_sim::voxels::WorldVoxels>().phases();
                let mut r = voxel_sim::fracture::Reader::over(&edits, &phase);
                let c = [v[0], v[1], v[2]].map(|m| (m / VOXEL_SIZE_M as f64) as i64);
                let n = (v[3] / VOXEL_SIZE_M as f64) as i64;
                let mut said = 0;
                for dz in (-n..=n).step_by(2) {
                    for dx in (-n..=n).step_by(2) {
                        let mut runs: Vec<(i64, i64, u8, bool)> = Vec::new();
                        for dy in -n..=n {
                            let p = [c[0] + dx, c[1] + dy, c[2] + dz];
                            let (m, ground) = r.at(p);
                            if m == 0 || ground || phase[m as usize] != voxel_sim::voxels::Phase::Solid {
                                continue;
                            }
                            let edited = r.edited(p);
                            match runs.last_mut() {
                                Some(run) if run.1 == dy - 1 && run.2 == m && run.3 == edited => run.1 = dy,
                                _ => runs.push((dy, dy, m, edited)),
                            }
                        }
                        if !runs.is_empty() && said < 60 {
                            said += 1;
                            log::info!("probe: at {dx},{dz} voxels from there: {:?} (from, to, material, put there since)", runs);
                        }
                    }
                }
            }
            if sim.world.has_resource::<voxel_sim::fluid::Flow>() {
                let flow = sim.world.resource::<voxel_sim::fluid::Flow>();
                if flow.steps > 0 {
                    log::info!(
                        "liquids, in all: {} steps, {} voxels changed, {} let out of the world's own, {} still awake; the streamer built {} regions again for all changes",
                        flow.steps, flow.moved, flow.made(), flow.awake(),
                        live.streamer().stats().rebuilt.load(std::sync::atomic::Ordering::Relaxed)
                    );
                }
            }
        }
        save_png(&args.out, args.width, args.height, &pixels)?;
        if gas_most.2 > 0.0 {
            log::info!(
                "gases: at their dearest {} puff(s) over {} cells, {:.2} ms of a step ({} cells asked about in {:.2} ms of it); over the {} steps there were any, {:.2} ms a step, the dearest but ten {:.2}",
                gas_most.0, gas_most.1, gas_most.2, gas_most.3, gas_most.4,
                gas_all.len(),
                gas_all.iter().sum::<f32>() / gas_all.len().max(1) as f32,
                {
                    gas_all.sort_by(|a, b| b.total_cmp(a));
                    gas_all.get(10).copied().unwrap_or(0.0)
                }
            );
        }
        log::info!("wrote {}", args.out.display());
    }

    if let Some(path) = &args.depth_out {
        let mut depth = renderer.read_world_depth(&gpu)?;
        let hits = depth.iter().filter(|m| m.is_finite()).count();
        let far = depth.iter().filter(|m| m.is_finite() && **m >= 50_000.).count();
        let max_m = depth.iter().copied().filter(|m| m.is_finite()).fold(0f32, f32::max);
        if cfg!(target_endian = "big") {
            for v in &mut depth { *v = f32::from_bits(v.to_bits().swap_bytes()); }
        }
        std::fs::write(path, bytemuck::cast_slice(&depth))?;
        log::info!("world depth: {hits} hits, {far} at least 50 km, furthest {max_m:.1} m, wrote {}", path.display());
    }
    #[cfg(debug_assertions)]
    if args.path.as_deref().is_some_and(|p| p.starts_with("bench:")) {
        assert_eq!(voxel_scene::effects::build_count(), effects_builds, "effects rebuilt during the benchmark flight");
    }
    // (the streamer goes before the world it was building; with it, the
    // simulation, if there was one)
    live.animation.formations.report();
    drop(live);
    renderer.destroy(&mut gpu);
    gpu_world.destroy(&mut gpu);
    // (a quick start asked for with no window: the full world is built
    // before leaving, so that the cache has it)
    if let Some(job) = after_settle {
        if let Some(h) = job() {
            let _ = h.join();
        }
    }
    Ok(())
}
