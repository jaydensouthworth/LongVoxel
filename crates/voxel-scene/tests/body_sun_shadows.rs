//! Posed voxel bodies casting sun and point-light shadows on other bodies and terrain.
use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use voxel_engine::{
    bodies::BodyInstance,
    edit::Shape,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    local_light::PointLight,
    types::{Camera, FrameSetup},
    VOXEL_SIZE_M,
};
use voxel_scene::{Layer, OpenOptions, Overrides, Registry, Scene, Stack};

const RECEIVER: [u32; 3] = [4, 40, 64];
const CASTER: [u32; 3] = [2, 20, 20];

fn instance(model: u32, dims: [u32; 3], position: Vec3, angle: f32, slot: u32) -> BodyInstance {
    BodyInstance {
        model: model as f32,
        pos: position.into(),
        com: dims.map(|d| d as f32 * VOXEL_SIZE_M * 0.5),
        rot: Quat::from_rotation_x(angle).into(),
        slot: slot as f32,
        ..Default::default()
    }
}

fn receiver() -> BodyInstance {
    instance(0, RECEIVER, Vec3::new(6., 0., 0.), 0., 0)
}

fn caster(z: f32, angle: f32, slot: u32) -> BodyInstance {
    instance(1, CASTER, Vec3::new(4.5, 1.375, z), angle, slot)
}

fn sun() -> Vec3 {
    Vec3::new(-1., 1., 0.).normalize()
}

struct Fixture {
    renderer: HeadlessRenderer,
    setup: FrameSetup,
    world: GpuWorld,
    scene: Scene,
    lamp: Option<Vec3>,
}

impl Fixture {
    fn new(gpu: &mut Gpu, x: f64, w: u32, h: u32) -> Result<Self> {
        let camera = DVec3::new(x + 0.25, 3., -x - 0.375);
        let registry = Registry::core();
        let over = Overrides {
            anchor: Some(camera.to_array()),
            ..Default::default()
        };
        let layer = Layer::parse(
            std::path::Path::new("body-sun.scene.ron"),
            r#"(
            format:1,name:"body-sun",role:Scene,
            defs:{
                "world":{"main":(voxel_m:0.0625,depth:5,block:16)},
                "material":{
                    "floor":(id:1,look:Hard(albedo:(0.16,0.12,0.10))),
                    "receiver":(id:2,look:Hard(albedo:(0.35,0.24,0.14))),
                    "caster":(id:3,look:Hard(albedo:(0.04,0.04,0.04))),
                    "clear":(id:4,look:Clear(scatter:(0.,0.,0.),absorb:(0.,0.,0.),f0:0.04)),
                },
                "layer":{"ground":(is:Generator(kind:"core:flat",with:(top_m:0.,surface:"floor")))},
            },
            entities:[(id:"camera",parts:{"Transform":(at:(0.,3.,0.)),"Spawn":(),"View":()})],
        )"#,
        )?;
        let scene = Scene::of(
            Stack::open_layer(layer, &registry, &over)?,
            &registry,
            &over,
        )?;
        let mut r = HeadlessRenderer::new(gpu, w, h)?;
        let mut env = scene.env();
        env.sun_dir = sun();
        env.haze = 0.;
        r.inner.set_environment(env);
        let world = Self::upload(gpu, &mut r, &scene)?;
        r.inner.set_materials(gpu, scene.materials())?;
        let a = vec![2; RECEIVER.iter().product::<u32>() as usize];
        let b: Vec<u8> = (0..CASTER.iter().product::<u32>())
            .map(|i| {
                let y = (i / CASTER[0]) % CASTER[1];
                let z = i / (CASTER[0] * CASTER[1]);
                if y >= 10 && z >= 10 {
                    0
                } else {
                    3
                }
            })
            .collect();
        let clear = vec![4; b.len()];
        r.set_body_models(&[(RECEIVER, &a), (CASTER, &b), (CASTER, &clear)])?;
        let setup = FrameSetup {
            camera: Camera {
                pos: camera,
                yaw: 0.,
                pitch: 0.,
                fov_y: 60f32.to_radians(),
            },
            lod_bias: 1.,
            debug: 0.,
            beam: false,
            checkerboard: false,
            quarter: true,
            eighth: false,
            sixteenth: false,
            temporal_start: true,
            eye_submerged: false,
            clearance_vox: 32.,
            time_s: 0.,
        };
        Ok(Self {
            renderer: r,
            setup,
            world,
            scene,
            lamp: None,
        })
    }

    fn upload(gpu: &mut Gpu, r: &mut HeadlessRenderer, scene: &Scene) -> Result<GpuWorld> {
        let built = scene.build_voxels(&OpenOptions {
            cache_dir: std::env::temp_dir().join("longvoxel-body-sun-room"),
            gen_angle: 0.001,
            quick: None,
        })?;
        let world = GpuWorld::new(gpu, &built.world, 64, 256)?;
        r.inner
            .bind_world(gpu, &world.nodes, &world.mats, &world.normals, built.info);
        Ok(world)
    }

    fn point_light(&mut self, gpu: &mut Gpu, lamp: Vec3) -> Result<()> {
        let mut env = self.scene.env();
        env.sun_dir = -Vec3::Y;
        env.haze = 0.;
        self.renderer.inner.set_environment(env);
        self.lamp = Some(lamp);
        self.renderer.inner.set_local_lights(
            gpu,
            &[voxel_engine::local_light::PointLight {
                position: (self.setup.camera.pos + lamp.as_dvec3()).to_array(),
                color: [1., 0.15, 0.04],
                intensity: 75.,
                radius_m: 18.,
            }],
        )
    }

    fn snap(
        &mut self,
        gpu: &Gpu,
        tag: &str,
        bodies: Vec<BodyInstance>,
        frames: u32,
    ) -> Result<Vec<u8>> {
        self.renderer.set_bodies(bodies);
        for _ in 0..frames {
            self.renderer.render(gpu, &self.setup)?;
        }
        let data = self.renderer.read_pixels(gpu)?;
        if let Some(path) = std::env::var_os("LV_BODY_SHADOW_IMAGES") {
            std::fs::create_dir_all(&path)?;
            let name = format!("{}-{tag}.png", self.setup.camera.pos.x.floor());
            save_png(
                &std::path::Path::new(&path).join(name),
                self.renderer.inner.width,
                self.renderer.inner.height,
                &data,
            )?;
        }
        Ok(data)
    }

    fn terrain_wall(&mut self, gpu: &mut Gpu) -> Result<()> {
        let pos = self.setup.camera.pos;
        let grid = |d: DVec3| ((pos + d) * 16.).floor().as_i64vec3().to_array();
        self.scene.voxels()?.edit(|v| {
            v.fill(
                Shape::Box {
                    lo: grid(DVec3::new(2.5, 1.5, -3.)),
                    hi: grid(DVec3::new(3., 5., 3.)),
                },
                1,
            )
        });
        let world = Self::upload(gpu, &mut self.renderer, &self.scene)?;
        std::mem::replace(&mut self.world, world).destroy(gpu);
        Ok(())
    }

    fn destroy(self, gpu: &mut Gpu) {
        self.renderer.destroy(gpu);
        self.world.destroy(gpu);
    }
}

// Independent ray/box oracle. The opaque L is the union of two rectangular
// voxel regions. A third box is the missing corner.
fn hits(b: &BodyInstance, origin: Vec3, dir: Vec3, max_t: f32, filled: bool) -> bool {
    let inverse = Quat::from_array(b.rot).conjugate();
    let local = (inverse * (origin - Vec3::from(b.pos)) + Vec3::from(b.com)) / VOXEL_SIZE_M;
    let ray = (inverse * dir) / VOXEL_SIZE_M;
    let slab = |lo: Vec3, hi: Vec3| {
        let (mut t0, mut t1) = (0f32, max_t);
        for i in 0..3 {
            if ray[i].abs() < 1e-6 {
                if local[i] < lo[i] || local[i] > hi[i] {
                    return false;
                }
            } else {
                let a = (lo[i] - local[i]) / ray[i];
                let b = (hi[i] - local[i]) / ray[i];
                t0 = t0.max(a.min(b));
                t1 = t1.min(a.max(b));
            }
        }
        t1 > t0 + 1e-5
    };
    if filled {
        slab(Vec3::ZERO, Vec3::new(2., 10., 20.)) || slab(Vec3::ZERO, Vec3::new(2., 20., 10.))
    } else {
        slab(Vec3::new(0., 10., 10.), Vec3::new(2., 20., 20.))
    }
}

fn check_shadow(
    f: &Fixture,
    receiver: &BodyInstance,
    lit: &[u8],
    actual: &[u8],
    bodies: &[BodyInstance],
    tag: &str,
) -> (usize, usize, usize) {
    let w = f.renderer.inner.width;
    let h = f.renderer.inner.height;
    let focal = h as f32 * 0.5 / (f.setup.camera.fov_y * 0.5).tan();
    let (mut dark, mut should, mut wrong, mut hole, mut total) = (0, 0, 0, 0, 0);
    for y in 2..RECEIVER[1] - 2 {
        for z in 2..RECEIVER[2] - 2 {
            let face = Vec3::new(0., y as f32 + 0.5, z as f32 + 0.5) * VOXEL_SIZE_M;
            let at = Vec3::from(receiver.pos)
                + Quat::from_array(receiver.rot) * (face - Vec3::from(receiver.com));
            let px = (w as f32 * 0.5 + focal * at.z / at.x).floor() as usize;
            let py = (h as f32 * 0.5 - focal * at.y / at.x).floor() as usize;
            let eye_ray = Vec3::new(
                focal,
                h as f32 * 0.5 - (py as f32 + 0.5),
                (px as f32 + 0.5) - w as f32 * 0.5,
            )
            .normalize();
            // The eye ray starts at the pixel centre. The shadow ray starts
            // at the centre of the receiver's voxel face.
            if bodies.iter().any(|b| {
                hits(b, Vec3::ZERO, eye_ray, at.x / eye_ray.x, true)
                    || (b.model == 2. && hits(b, Vec3::ZERO, eye_ray, at.x / eye_ray.x, false))
            }) {
                continue;
            }
            let (dir, limit) = if let Some(lamp) = f.lamp {
                ((lamp - at).normalize(), (lamp - at).length())
            } else {
                (sun(), 1e4)
            };
            let expected = bodies
                .iter()
                .any(|b| b.model == 1. && hits(b, at, dir, limit, true));
            if !expected
                && bodies
                    .iter()
                    .any(|b| b.model == 1. && hits(b, at, dir, limit, false))
            {
                hole += 1;
            }
            let k = 4 * (py * w as usize + px);
            let observed = lit[k].saturating_sub(actual[k]) > 12;
            dark += usize::from(observed);
            should += usize::from(expected);
            wrong += usize::from(expected != observed);
            total += 1;
        }
    }
    eprintln!("{tag}: {dark} shadowed / {should} expected, {wrong} disagree among {total} visible voxels, {hole} rays through the hole");
    assert!(
        wrong <= total / 100,
        "{tag}: shadow geometry disagrees at {wrong}/{total} voxel centres"
    );
    (dark, hole, total)
}

#[test]
#[ignore = "requires a Vulkan GPU"]
fn posed_bodies_cast_current_sun_shadows_at_both_signed_sites() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    for x in [-204_800., 204_800.] {
        let mut f = Fixture::new(&mut gpu, x, 640, 400)?;
        let r = receiver();
        let lit = f.snap(&gpu, "alone", vec![r], 48)?;
        let a = caster(-0.65, 0., 1);
        let left = f.snap(&gpu, "left", vec![r, a], 1)?;
        let (dark, hole, _) = check_shadow(&f, &r, &lit, &left, &[a], "left");
        assert!(dark > 100 && hole > 20);
        for i in 1..=12 {
            let t = i as f32 / 12.;
            f.renderer
                .set_bodies(vec![r, caster(-0.65 + 1.3 * t, 0.8 * t, 1)]);
            f.renderer.render(&gpu, &f.setup)?;
        }
        let b = caster(0.65, 0.8, 1);
        let moved = f.renderer.read_pixels(&gpu)?;
        let (dark, hole, _) = check_shadow(&f, &r, &lit, &moved, &[b], "moved");
        assert!(dark > 100 && hole > 20);
        let c = caster(-0.8, -0.5, 2);
        let crowd = f.snap(&gpu, "two", vec![b, c, r], 1)?;
        let (doubled, _, _) = check_shadow(&f, &r, &lit, &crowd, &[b, c], "two casters");
        assert!(doubled > dark + 100);
        let gone = f.snap(&gpu, "removed", vec![r], 1)?;
        assert_eq!(check_shadow(&f, &r, &lit, &gone, &[], "after removal").0, 0);
        let clear = BodyInstance { model: 2., ..a };
        let transparent = f.snap(&gpu, "clear", vec![r, clear], 1)?;
        assert_eq!(
            check_shadow(&f, &r, &lit, &transparent, &[clear], "clear caster").0,
            0
        );
        let tilted = BodyInstance {
            rot: Quat::from_rotation_x(-0.23).into(),
            ..r
        };
        let tilted_lit = f.snap(&gpu, "tilted-alone", vec![tilted], 1)?;
        let tilted_shadow = f.snap(&gpu, "tilted-shadow", vec![tilted, b], 1)?;
        assert!(
            check_shadow(
                &f,
                &tilted,
                &tilted_lit,
                &tilted_shadow,
                &[b],
                "rotated receiver"
            )
            .0 > 100
        );
        f.terrain_wall(&mut gpu)?;
        // Move the slot so the ordinary terrain-light cache is sampled anew.
        let r = BodyInstance { slot: 3., ..r };
        let roof = f.snap(&gpu, "wall", vec![r], 8)?;
        let both = f.snap(&gpu, "wall-and-body", vec![r, b], 1)?;
        assert!(
            roof[4 * (200 * 640 + 320)].saturating_add(12) < lit[4 * (200 * 640 + 320)],
            "terrain wall must shade the receiver"
        );
        assert_eq!(
            check_shadow(
                &f,
                &r,
                &roof,
                &both,
                &[BodyInstance { model: 2., ..b }],
                "terrain-shaded receiver"
            )
            .0,
            0
        );
        f.destroy(&mut gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires a Vulkan GPU"]
fn moving_bodies_shadow_the_segment_to_a_local_light_at_signed_sites() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    for site in [-204_800., 204_800.] {
        let mut f = Fixture::new(&mut gpu, site, 640, 400)?;
        let r = receiver();
        let lamp = Vec3::new(2., 3.5, 0.);
        f.point_light(&mut gpu, lamp)?;
        let lit = f.snap(&gpu, "point-lit", vec![r], 24)?;
        let a = caster(-0.4, 0., 1);
        let shadow = f.snap(&gpu, "point-shadow", vec![r, a], 1)?;
        let (n, hole, _) = check_shadow(&f, &r, &lit, &shadow, &[a], "point light");
        assert!(n > 100 && hole > 20);

        // A second posed caster and a different light location change the
        // projected shadow and preserve both models' holes.
        let b = caster(0.65, 0.8, 2);
        let moved_lamp = lamp + Vec3::new(0., 0.2, -1.);
        f.point_light(&mut gpu, moved_lamp)?;
        let next = f.snap(&gpu, "point-moved", vec![r], 1)?;
        let both = f.snap(&gpu, "point-two", vec![r, b, a], 1)?;
        assert!(
            check_shadow(
                &f,
                &r,
                &next,
                &both,
                &[a, b],
                "moving light and two casters"
            )
            .0 > n
        );
        let gone = f.snap(&gpu, "point-removed", vec![r], 1)?;
        assert_eq!(check_shadow(&f, &r, &next, &gone, &[], "removed").0, 0);
        let center = Vec3::from(r.pos);
        let behind = BodyInstance {
            pos: (moved_lamp + 0.3 * (moved_lamp - center)).into(),
            ..a
        };
        let ray = (moved_lamp - center).normalize();
        assert!(
            hits(&behind, center, ray, 100., true),
            "control caster intersects an unbounded ray"
        );
        assert!(!hits(
            &behind,
            center,
            ray,
            center.distance(moved_lamp),
            true
        ));
        let clear = BodyInstance { model: 2., ..b };
        let controls = f.snap(&gpu, "point-controls", vec![r, behind, clear], 1)?;
        assert_eq!(
            check_shadow(
                &f,
                &r,
                &next,
                &controls,
                &[behind, clear],
                "beyond lamp and transparent"
            )
            .0,
            0
        );
        let tilted = BodyInstance {
            rot: Quat::from_rotation_x(0.25).into(),
            ..r
        };
        let tilted_lit = f.snap(&gpu, "point-tilted-lit", vec![tilted], 1)?;
        let tilted_dark = f.snap(&gpu, "point-tilted-shadow", vec![tilted, a], 1)?;
        assert!(
            check_shadow(
                &f,
                &tilted,
                &tilted_lit,
                &tilted_dark,
                &[a],
                "rotated local-light receiver"
            )
            .0 > 100
        );
        // Switch pipelines on consecutive frames while keeping the same receiver.
        let middle = 4 * ((f.renderer.inner.height / 2 * f.renderer.inner.width
            + f.renderer.inner.width / 2) as usize);
        f.renderer.inner.set_local_lights(&mut gpu, &[])?;
        let off = f.snap(&gpu, "point-off", vec![r], 1)?;
        assert!(next[middle].saturating_sub(off[middle]) > 40, "lamp off");
        f.point_light(&mut gpu, moved_lamp)?;
        let on = f.snap(&gpu, "point-on", vec![r], 1)?;
        assert!(on[middle].abs_diff(next[middle]) <= 2, "lamp restored");
        f.destroy(&mut gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires a Vulkan GPU"]
fn body_shadow_gpu_times() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let mut f = Fixture::new(&mut gpu, 204_800., 2560, 1440)?;
    if std::env::var_os("LV_BODY_POINT_BENCH").is_some() {
        f.point_light(&mut gpu, Vec3::new(2., 3.5, 0.))?;
    }
    let r = receiver();
    let a = caster(-0.65, 0., 1);
    let mut crowd = vec![r, a, caster(0.65, 0.8, 2)];
    for i in 3..128 {
        crowd.push(instance(
            1,
            CASTER,
            Vec3::new(-12. - i as f32, 1., 30. + i as f32),
            0.,
            i,
        ));
    }
    for (name, bodies) in [
        ("empty", vec![]),
        ("receiver", vec![r]),
        ("one", vec![r, a]),
        ("crowd", crowd),
        ("empty-warm", vec![]),
    ] {
        f.renderer.set_bodies(bodies);
        let mut times = Vec::new();
        for i in 0..260 {
            let t = f.renderer.render(&gpu, &f.setup)?;
            if i >= 60 {
                times.push([t.effects_parts[1], t.total()]);
            }
        }
        for (k, pass) in ["bodies", "frame"].iter().enumerate() {
            let mut data: Vec<_> = times.iter().map(|p| p[k]).collect();
            data.sort_by(f64::total_cmp);
            eprintln!(
                "{name} {pass} GPU p50/p99 {:.3}/{:.3} ms",
                data[100], data[197]
            );
        }
    }
    f.destroy(&mut gpu);
    Ok(())
}

fn terrain_room(f: &mut Fixture, gpu: &mut Gpu) -> Result<()> {
    use voxel_scene::{Change, Target};
    let eye = f.setup.camera.pos;
    let cell = |v: [f64; 3]| {
        ((eye + DVec3::from_array(v)) * 16.)
            .floor()
            .as_i64vec3()
            .to_array()
    };
    f.scene.voxels()?.edit(|e| {
        e.fill(
            Shape::Box {
                lo: cell([6., -2., -3.]),
                hi: cell([6.25, 2., 3.]),
            },
            2,
        );
        e.fill(
            Shape::Box {
                lo: cell([4., -1.5, -2.]),
                hi: cell([6., -1.25, 2.]),
            },
            3,
        );
    });
    f.scene.apply(Change::Set {
        target: Target::Def("material".into(), "caster".into()),
        kind: String::new(),
        field: "emission".into(),
        value: Some(voxel_scene::file::raw("1.5")?),
    })?;
    let wall = Fixture::upload(gpu, &mut f.renderer, &f.scene)?;
    std::mem::replace(&mut f.world, wall).destroy(gpu);
    f.renderer.inner.set_materials(gpu, f.scene.materials())?;
    let mut env = f.scene.env();
    env.sun_dir = -Vec3::Y;
    env.sun_intensity = 0.;
    env.haze = 0.;
    f.renderer.inner.set_environment(env);
    Ok(())
}

// A uniformly emitting cavity makes indirect irradiance reproducible. Every
// cosine-hemisphere ray from the centre of the receiver hits the same radiance.
fn enclose_in_emission(f: &mut Fixture, gpu: &mut Gpu) -> Result<()> {
    let eye = f.setup.camera.pos;
    let cell = |p: [f64; 3]| {
        ((eye + DVec3::from_array(p)) * 16.)
            .floor()
            .as_i64vec3()
            .to_array()
    };
    f.scene.voxels()?.edit(|e| {
        for (lo, hi) in [
            ([-1.5, -2.5, -3.5], [-1.25, 2.5, 3.5]),
            ([-1.5, -2.5, -3.5], [6.25, -2.25, 3.5]),
            ([-1.5, 2.25, -3.5], [6.25, 2.5, 3.5]),
            ([-1.5, -2.5, -3.5], [6.25, 2.5, -3.25]),
            ([-1.5, -2.5, 3.25], [6.25, 2.5, 3.5]),
        ] {
            e.fill(
                Shape::Box {
                    lo: cell(lo),
                    hi: cell(hi),
                },
                3,
            );
        }
    });
    let world = Fixture::upload(gpu, &mut f.renderer, &f.scene)?;
    std::mem::replace(&mut f.world, world).destroy(gpu);
    f.scene.apply(voxel_scene::Change::Set {
        target: voxel_scene::Target::Def("material".into(), "caster".into()),
        kind: String::new(),
        field: "look".into(),
        value: Some(voxel_scene::file::raw("Hard(albedo:(0.10,0.55,0.08))")?),
    })?;
    f.renderer.inner.set_materials(gpu, f.scene.materials())?;
    Ok(())
}

fn terrain_lamp(eye: DVec3, z: f64, colour: [f32; 3]) -> PointLight {
    PointLight {
        position: (eye + DVec3::new(3., 2., z)).into(),
        color: colour,
        intensity: 55.,
        radius_m: 12.,
    }
}

// Compare actual pixels with independent finite ray / rotated-box intersections.
// Skip pixels crossed by an edge, where coverage depends on subpixel sampling.
fn check_terrain_silhouette(
    f: &Fixture,
    body: &BodyInstance,
    lamp: Vec3,
    lit: &[u8],
    shadow: &[u8],
) {
    let width = f.renderer.inner.width;
    let height = f.renderer.inner.height;
    let focal = height as f32 * 0.5 / (0.5 * f.setup.camera.fov_y).tan();
    let (mut tested, mut expected, mut wrong) = (0, 0, 0);
    for py in 75..125 {
        for px in 126..195 {
            let samples = [(0.5, 0.5), (0., 0.), (1., 0.), (0., 1.), (1., 1.)].map(|(dx, dy)| {
                Vec3::new(
                    focal,
                    height as f32 * 0.5 - (py as f32 + dy),
                    px as f32 + dx - width as f32 * 0.5,
                ) * (6. / focal)
            });
            if samples.iter().any(|p| hits(body, Vec3::ZERO, *p, 1., true)) {
                continue;
            }
            let blocked = samples.map(|p| hits(body, p, lamp - p, 1., true));
            if blocked.iter().any(|&b| b != blocked[0]) {
                continue;
            }
            let k = (4 * (py * width + px)) as usize;
            let observed = lit[k].saturating_sub(shadow[k]) > 25;
            tested += 1;
            expected += usize::from(blocked[0]);
            wrong += usize::from(observed != blocked[0]);
        }
    }
    eprintln!("terrain silhouette: {expected} shadowed, {wrong} mismatches in {tested} pixels");
    assert!(expected > 1000 && tested - expected > 400 && wrong <= tested / 100);
}

/// One receiver in the terrain. The red and blue lamps illuminate it from
/// opposite sides. Only the segment to the red lamp intersects the posed L.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn terrain_point_shadows_preserve_other_lamps_and_follow_current_poses() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    for x in [-204_800., 204_800.] {
        let mut f = Fixture::new(&mut gpu, x, 320, 200)?;
        f.setup.quarter = false;
        terrain_room(&mut f, &mut gpu)?;
        let eye = f.setup.camera.pos;
        let lamp = |z, colour| terrain_lamp(eye, z, colour);
        let red = lamp(2., [1., 0., 0.]);
        let blue = lamp(-2., [0., 0., 1.]);
        let object = BodyInstance {
            pos: [4.5, 1.25, 1.],
            ..caster(0., 0.35, 0)
        };
        let patch = |a: &[u8], radius: usize| -> [f64; 3] {
            let mut sum = [0.; 3];
            let area = (2 * radius + 1).pow(2) as f64;
            for y in 100 - radius..=100 + radius {
                for x in 160 - radius..=160 + radius {
                    let k = 4 * (320 * y + x);
                    for c in 0..3 {
                        sum[c] += f64::from(a[k + c]) / area;
                    }
                }
            }
            sum
        };
        let avg = |pixels: &[u8]| patch(pixels, 2);
        f.renderer.inner.set_local_lights(&mut gpu, &[blue])?;
        let blue_only = avg(&f.snap(&gpu, "terrain-blue", vec![], 96)?);
        f.renderer.inner.set_local_lights(&mut gpu, &[red, blue])?;
        let lit_pixels = f.snap(&gpu, "terrain-lit", vec![], 96)?;
        let shadow_pixels = f.snap(&gpu, "terrain-shadow", vec![object], 1)?;
        check_terrain_silhouette(
            &f,
            &object,
            Vec3::new(3., 2., 2.),
            &lit_pixels,
            &shadow_pixels,
        );
        let both = avg(&lit_pixels);
        let shadow = avg(&shadow_pixels);
        let other_side = BodyInstance {
            pos: [4.5, 1.25, -1.],
            rot: Quat::from_rotation_x(-0.35).into(),
            ..object
        };
        let moved = avg(&f.snap(&gpu, "terrain-moved-body", vec![other_side], 1)?);
        assert!((moved[0] - both[0]).abs() < 6. && shadow[2] - moved[2] > 100.);
        let gone = avg(&f.snap(&gpu, "terrain-gone", vec![], 1)?);
        let beyond = BodyInstance {
            pos: [1.5, 3., 3.],
            ..object
        };
        let behind = avg(&f.snap(&gpu, "terrain-beyond", vec![beyond], 1)?);
        let transparent = avg(&f.snap(
            &gpu,
            "terrain-glass",
            vec![BodyInstance {
                model: 2.,
                ..object
            }],
            1,
        )?);
        eprintln!("site {x} m: blue {blue_only:?}, both {both:?}, shadow {shadow:?}, first frame after removal {gone:?}, beyond {behind:?}, glass {transparent:?}");
        assert!(both[0] - blue_only[0] > 35.);
        assert!(both[0] - shadow[0] > 35.);
        assert!(
            (0..3).all(|c| (shadow[c] - blue_only[c]).abs() < 6.),
            "unblocked light and ambient survive"
        );
        for lit in [gone, behind, transparent] {
            assert!(
                (0..3).all(|c| (both[c] - lit[c]).abs() < 6.),
                "finite segment and immediate removal"
            );
        }
        f.setup.checkerboard = true;
        f.setup.quarter = true;
        let quarter_dark = avg(&f.snap(&gpu, "terrain-quarter-shadow", vec![object], 8)?);
        let quarter_gone = avg(&f.snap(&gpu, "terrain-quarter-gone", vec![], 4)?);
        eprintln!(
            "quarter-rate shadow {quarter_dark:?}, four frames after removal {quarter_gone:?}"
        );
        assert!(quarter_gone[0] - quarter_dark[0] > 100.);
        assert!((0..3).all(|c| (both[c] - quarter_gone[c]).abs() < 7.));
        f.setup.checkerboard = false;
        f.setup.quarter = false;
        f.renderer
            .inner
            .set_local_lights(&mut gpu, &[lamp(-1.5, [1., 0., 0.]), blue])?;
        let moved_light = avg(&f.snap(&gpu, "terrain-moved-lamp", vec![object], 96)?);
        assert!(moved_light[0] - shadow[0] > 35.);
        f.renderer.inner.set_local_lights(&mut gpu, &[])?;
        let ambient_pixels = f.snap(&gpu, "terrain-ambient", vec![], 96)?;
        let ambient = avg(&ambient_pixels);
        let with_body = avg(&f.snap(&gpu, "terrain-no-lamp", vec![object], 1)?);
        assert!((0..3).all(|c| (ambient[c] - with_body[c]).abs() < 5.));
        enclose_in_emission(&mut f, &mut gpu)?;
        let glow = patch(&f.snap(&gpu, "terrain-cavity-emission", vec![], 96)?, 8);
        f.renderer.inner.set_local_lights(&mut gpu, &[red])?;
        let red_only = patch(&f.snap(&gpu, "terrain-red", vec![], 96)?, 8);
        let only_blocked = patch(&f.snap(&gpu, "terrain-red-blocked", vec![object], 1)?, 8);
        f.scene.apply(voxel_scene::Change::Set {
            target: voxel_scene::Target::Def("material".into(), "caster".into()),
            kind: String::new(),
            field: "emission".into(),
            value: Some(voxel_scene::file::raw("0.0")?),
        })?;
        f.renderer
            .inner
            .set_materials(&mut gpu, f.scene.materials())?;
        let dark = patch(&f.snap(&gpu, "terrain-cavity-dark", vec![object], 96)?, 8);
        eprintln!("cavity emission {glow:?}, unblocked red {red_only:?}, blocked red {only_blocked:?}, dark {dark:?}");
        assert!(glow[0] - dark[0] > 20. && glow[1] - dark[1] > 45. && glow[2] - dark[2] > 15.);
        assert!(glow[1] - glow[0] > 15.);
        assert!(red_only[0] - only_blocked[0] > 70.);
        assert!((0..3).all(|c| (glow[c] - only_blocked[c]).abs() < 6.));
        assert!((1..3).all(|c| (red_only[c] - only_blocked[c]).abs() < 4.));
        f.destroy(&mut gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn terrain_point_shadow_gpu_times() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let mut f = Fixture::new(&mut gpu, 204_800., 2560, 1440)?;
    f.setup.checkerboard = true;
    f.setup.quarter = true;
    terrain_room(&mut f, &mut gpu)?;
    let eye = f.setup.camera.pos;
    for count in [0, 1, 2, 8] {
        let lights: Vec<_> = (0..count)
            .map(|i| {
                let side = if i % 2 == 0 { 1. } else { -1. };
                terrain_lamp(
                    eye,
                    side * (2. + f64::from(i / 2) * 0.25),
                    if side > 0. {
                        [1., 0.1, 0.]
                    } else {
                        [0., 0.1, 1.]
                    },
                )
            })
            .collect();
        f.renderer.inner.set_local_lights(&mut gpu, &lights)?;
        for moving in [false, true] {
            let mut samples = Vec::new();
            for frame in 0..176 {
                if moving {
                    let phase = frame as f32 * 0.05;
                    f.renderer.set_bodies(vec![BodyInstance {
                        pos: [4.5, 1.25, 1. + 0.3 * phase.sin()],
                        ..caster(0., 0.35 + 0.2 * phase.cos(), 0)
                    }]);
                } else if frame == 0 {
                    f.renderer.set_bodies(vec![]);
                }
                let t = f.renderer.render(&gpu, &f.setup)?;
                if frame >= 48 {
                    samples.push(t.total());
                }
            }
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "terrain wall {count} lamps, moving {moving}: frame GPU p50/p99 {:.3}/{:.3} ms",
                samples[64], samples[126]
            );
        }
    }
    f.destroy(&mut gpu);
    Ok(())
}
