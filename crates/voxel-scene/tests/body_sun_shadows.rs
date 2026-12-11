//! Posed voxel bodies casting sun and point-light shadows on one another.
use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use voxel_engine::{
    bodies::BodyInstance,
    edit::Shape,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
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
