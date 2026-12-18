//! Opt-in visibility experiments. No changes to the renderer or its shader build.
//! See tests/visibility/README.md for fixture and timing definitions.
#[path = "visibility/fixture.rs"]
mod fixture;
#[path = "visibility/gpu.rs"]
mod gpu;
#[path = "visibility/primary.rs"]
mod primary;
#[path = "visibility/replay.rs"]
mod replay;

use anyhow::{ensure, Context, Result};
use fixture::{Page, BRICKS, N};
use glam::DVec3;
use gpu::{Bench, Case, Pass};
use std::env;
use voxel_engine::{
    atmosphere::Environment,
    gpu::Gpu,
    gpu_world::GpuWorld,
    material::{Material, MaterialRegistry},
    renderer::{TraceRenderer, WorldInfo},
    types::{Camera, FrameSetup},
    world::{build_world, BuildParams},
};

const PIXELS: u32 = 2560 * 1440;
const SUN: &str = include_str!("visibility/sun.comp");
const D112: [u32; 3] = [1, 1, 2];
const D234: [u32; 3] = [2, 3, 4];

fn bins(dir: [u32; 3]) -> u32 {
    let [a, b, c] = if dir == D112 { [2, 3, 3] } else { [5, 3, 7] };
    let [x, y, z] = [a, b, c].map(|v| v * (N as u32) + 1);
    x * y + x * z + y * z
}

fn upload(b: &mut Bench, offset: u32, rays: &[[u32; 4]]) -> Result<()> {
    // Pack three unsigned Q10 coordinates into eight bytes. Both
    // algorithms read identical data and write one uint per sample.
    let coords: Vec<_> = rays
        .iter()
        .map(|&[x, y, z, _]| [x | (y << 18), z | ((y >> 14) << 18)])
        .collect();
    b.upload(8 * u64::from(offset), bytemuck::cast_slice(&coords))
}

fn projections(b: &mut Bench, page: &Page, name: &str, dir: [u32; 3], rounds: usize) -> Result<()> {
    let tag = if dir == D112 { "D112" } else { "D234" };
    let count = bins(dir);
    let bytes = 4 * u64::from(count);
    let build = [
        Pass {
            pipeline: b.compile(SUN, &["EXTRACT", tag])?,
            groups: BRICKS / 64,
            args: [0; 4],
        },
        Pass {
            pipeline: b.compile(SUN, &["EMIT", tag])?,
            groups: BRICKS / 64,
            args: [0; 4],
        },
        Pass {
            pipeline: b.compile(SUN, &["PACK", tag])?,
            groups: count.div_ceil(128),
            args: [0; 4],
        },
    ];
    let query = [
        b.compile(SUN, &["WALK", tag])?,
        b.compile(SUN, &[tag])?,
        b.compile(SUN, &["PACKED", tag])?,
    ];
    let label = format!("{name} {tag}");
    println!(
        "{label} packed_bytes={} scratch_bytes={}",
        4 * count.div_ceil(2),
        bytes + 8 * u64::from(BRICKS)
    );
    let build32 = Case {
        clear_bytes: bytes,
        ..Case::new("build32", &build[..2])
    };
    let build16 = Case {
        clear_bytes: bytes,
        ..Case::new("build16", &build)
    };
    b.measure(&label, &[build32, build16], rounds)?;
    let oracle = b.compile(SUN, &["ORACLE", tag])?;
    let edges = Page::boundaries();
    upload(b, 0, &edges)?;
    let n = edges.len() as u32;
    let pass = [Pass {
        pipeline: query[2],
        groups: n.div_ceil(64),
        args: [n, 0, 0, 0],
    }];
    let output = b.read(&Case::new("edges", &pass), edges.len())?;
    for (r, answer) in edges.into_iter().zip(output) {
        ensure!(
            answer == page.visible(r, dir),
            "{label} projection failed at boundary {r:?}"
        );
    }
    println!("{label} checked_boundaries={n}");
    for (width, height) in [(512, 256), (1024, 512), (2560, 1440)] {
        let n = width * height;
        let [walk, wide, packed] = query.map(|pipeline| {
            [0, 1, 2, 3].map(|phase| Pass {
                pipeline,
                groups: n / 64,
                args: [n, n * phase, 0, 0],
            })
        });
        let mut ties = 0;
        let mut blocked = 0;
        // Reuse the extraction scratch buffer only for these untimed
        // checks. Timed builds always regenerate it from the GPU tree.
        b.upload_masks(page.masks())?;
        for phase in 0..4 {
            let rays = page.receivers(
                width as usize,
                height as usize,
                phase as u32,
                name == "canopy",
            );
            upload(b, walk[phase].args[1], &rays)?;
            let run = |p: &Pass| b.read(&Case::new("check", std::slice::from_ref(p)), n as usize);
            let reference = run(&walk[phase])?;
            let projected = run(&wide[phase])?;
            let exact = run(&Pass {
                pipeline: oracle,
                ..walk[phase]
            })?;
            ensure!(
                run(&packed[phase])? == projected,
                "{label} depth packing changed results"
            );
            // Resolve every disagreement independently. The existing walk
            // can count a zero-length contact after a coarse empty skip.
            for (i, &r) in rays.iter().enumerate() {
                ensure!(
                    projected[i] == exact[i],
                    "{label} exact grid disagreement at {r:?}"
                );
                let different = reference[i] != projected[i];
                if different || i % 251 == 0 {
                    let truth = page.visible(r, dir);
                    ensure!(
                        projected[i] == truth,
                        "{label} ray {r:?} engine {} projection {} oracle {truth}",
                        reference[i],
                        projected[i]
                    );
                    if different {
                        ensure!(
                            dir == D112 && r[0] % 1024 == r[1] % 1024,
                            "{label} non-tie mismatch {r:?}"
                        );
                        ties += 1;
                    }
                }
            }
            blocked += projected.iter().filter(|&&v| v == 0).count();
        }
        println!(
            "{label} checked={} engine_tie_differences={ties} blocked={blocked}",
            4 * n
        );
        let row = format!("{label} rays={n}");
        let cold = [build.as_slice(), &packed[..1]].concat();
        let four = [build.as_slice(), packed.as_slice()].concat();
        let times = b.measure(
            &row,
            &[
                Case::new("walk", &walk[..1]),
                Case::new("map32", &wide[..1]),
                Case::new("map16", &packed[..1]),
                Case {
                    clear_bytes: bytes,
                    ..Case::new("build+one", &cold)
                },
                Case::new("walk4", &walk),
                Case {
                    clear_bytes: bytes,
                    ..Case::new("build+four", &four)
                },
            ],
            rounds,
        )?;
        println!(
            "{row} warm32={:.3}x warm16={:.3}x cold16={:.3}x four16={:.3}x",
            times[0] / times[1],
            times[0] / times[2],
            times[0] / times[3],
            times[4] / times[5]
        );
    }
    Ok(())
}

fn setup() -> FrameSetup {
    FrameSetup {
        camera: Camera {
            pos: DVec3::new(8., 12., 2.),
            yaw: 1.53,
            pitch: -0.81,
            fov_y: 1.1,
        },
        lod_bias: 1.,
        debug: 0.,
        beam: true,
        checkerboard: true,
        quarter: true,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 0.,
        time_s: 0.,
    }
}

// A separate reference flight through the original renderer. The test
// kernels only read its final queue after the timed frames have completed.
fn flight(b: &mut Bench, view: &mut TraceRenderer, name: &str, rounds: usize) -> Result<()> {
    let mut total = Vec::new();
    let mut lighting = Vec::new();
    let mut trace = Vec::new();
    let mut no_light = Vec::new();
    const WARMUP: usize = 24;
    for i in 0..rounds + WARMUP {
        let mut frame = setup();
        let time = i as f64 / 180.;
        frame.time_s = time;
        frame.camera.pos.x += 1.4 * (1.25 * time).sin();
        frame.camera.yaw += (0.09 * (1.25 * time).sin()) as f32;
        let mut recorded = None;
        b.gpu.one_shot(|d, cb| {
            let result = view.record(d, cb, &frame, true);
            if let Ok(parity) = result {
                view.timed_effects(d, cb, parity, true, |_| {});
            }
            recorded = Some(result);
        })?;
        let parity = recorded.context("frame skipped")??;
        b.frame = view.frame_set(parity);
        let time = view
            .read_times(b.gpu, parity, false)?
            .context("frame timestamps missing")?;
        if i >= WARMUP {
            total.push(time.total());
            lighting.push(time.light);
            trace.push(time.trace);
            no_light.push(time.total() - time.light);
        }
    }
    for (pass, mut data) in [
        ("total", total),
        ("lighting", lighting),
        ("trace", trace),
        ("minus_lighting", no_light),
    ] {
        data.sort_by(f64::total_cmp);
        let mid = (data[rounds / 2] + data[(rounds - 1) / 2]) * 0.5;
        let p99 = data[(rounds * 99).div_ceil(100) - 1];
        println!("{name} quarter-1440p {pass} n={rounds} median_ms={mid:.5} p99_ms={p99:.5}");
    }
    Ok(())
}

fn exercise(
    b: &mut Bench,
    view: &mut TraceRenderer,
    materials: &MaterialRegistry,
    name: &str,
    page: Page,
    rounds: usize,
) -> Result<()> {
    let world = build_world(
        &page,
        &BuildParams {
            depth: 4,
            anchor_vox: [128.; 3],
            gen_angle: 0.,
            prefabs: None,
        },
        materials,
    );
    println!(
        "fixture={name} nodes={} size={}",
        world.nodes.len(),
        world.root_size_vox
    );
    let w = GpuWorld::new(b.gpu, &world, 1, 4)?;
    view.bind_world(
        b.gpu,
        &w.nodes,
        &w.mats,
        &w.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let result = (|| -> Result<()> {
        let suite = env::var("LV_VIS_ONLY").unwrap_or_else(|_| "all".into());
        ensure!(
            matches!(suite.as_str(), "all" | "sun" | "primary" | "jitter"),
            "LV_VIS_ONLY=all, sun, primary or jitter"
        );
        flight(b, view, name, rounds)?;
        if matches!(suite.as_str(), "all" | "sun") {
            projections(b, &page, name, D112, rounds)?;
            replay::run(b, name, rounds)?;
            projections(b, &page, name, D234, rounds)?;
        }
        if matches!(suite.as_str(), "all" | "primary") {
            primary::run(b, &page, name, rounds)?;
        }
        if matches!(suite.as_str(), "all" | "jitter") {
            primary::jitter(b, &page, name, rounds)?;
        }
        Ok(())
    })();
    w.destroy(b.gpu);
    result
}

#[test]
#[ignore = "requires Vulkan timestamps and glslc"]
fn visibility_gpu() -> Result<()> {
    let rounds = env::var("LV_VIS_ROUNDS")
        .unwrap_or_else(|_| "120".into())
        .parse::<usize>()?;
    ensure!((1..=4096).contains(&rounds));
    let mut gpu = Gpu::new(false)?;
    let name = unsafe { std::ffi::CStr::from_ptr(gpu.props.device_name.as_ptr()) };
    println!("GPU={name:?} validation={}", gpu.validation_enabled);
    let mut materials = MaterialRegistry::new();
    materials.set(1, "stone", Material::hard([0.5; 3], 0., 0.));
    let mut view = TraceRenderer::new(&mut gpu, 2560, 1440)?;
    let result = (|| -> Result<()> {
        view.set_materials(&mut gpu, &materials)?;
        let sun = Environment {
            sun_dir: glam::Vec3::new(1., 1., 2.).normalize(),
            sun_radius: 0.021,
            ..Environment::default()
        };
        view.set_environment(sun);
        let mut bench = Bench::new(
            &mut gpu,
            &view,
            [
                4 * 8 * u64::from(PIXELS),
                8 * u64::from(BRICKS),
                6 * u64::from(bins(D234)) + 4,
                4 * u64::from(PIXELS),
            ],
        )?;
        if let Some(path) = env::var_os("LV_VIS_PAGE") {
            let low = env::var("LV_VIS_LOW")?
                .split(',')
                .map(str::parse)
                .collect::<Result<Vec<usize>, _>>()?;
            let page = Page::cached(
                path.as_ref(),
                low.try_into()
                    .ok()
                    .context("set LV_VIS_LOW=x,y,z in voxel units")?,
            )?;
            exercise(&mut bench, &mut view, &materials, "cached", page, rounds)?;
        } else {
            let names =
                env::var("LV_VIS_SCENES").unwrap_or_else(|_| "hills,streets,forest,canopy".into());
            for name in names.split(',') {
                exercise(
                    &mut bench,
                    &mut view,
                    &materials,
                    name,
                    Page::generate(name),
                    rounds,
                )?;
            }
        }
        Ok(())
    })();
    view.destroy(&mut gpu);
    result
}
