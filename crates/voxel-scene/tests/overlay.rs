//! Pixels from the same overlay draw list on streamed and ordinary frames.
use anyhow::Result;
use glam::{DVec3, Vec2};
use std::path::Path;
use voxel_engine::{
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    overlay::{Overlay, OverlayFont, OverlayView},
    types::{Camera, FrameSetup},
};
use voxel_scene::{OpenOptions, Overrides, Registry, Scene};

#[test]
#[ignore = "requires a Vulkan GPU"]
fn ordered_shapes_text_and_world_lines_leave_scene_history_clean() -> Result<()> {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/walker/walker.scene.ron");
    let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-hud-tests"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let mut world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let (w, h) = (240, 144);
    let mut r = HeadlessRenderer::new(&mut gpu, w, h)?;
    r.inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    r.inner.set_materials(&mut gpu, scene.materials())?;
    r.inner.set_environment(scene.env());
    let camera = Camera {
        pos: DVec3::new(32., 9., 32.),
        yaw: 0.,
        pitch: 0.,
        fov_y: 60f32.to_radians(),
    };
    let setup = FrameSetup {
        camera,
        lod_bias: 1.,
        debug: 0.,
        beam: false,
        checkerboard: false,
        quarter: true,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 16.,
        time_s: 0.,
    };
    for _ in 0..32 {
        r.render(&gpu, &setup)?;
    }
    let clear = r.read_pixels(&gpu)?;
    let px = |img: &[u8], x: u32, y: u32| -> [u8; 3] {
        let i = ((y * w + x) * 4) as usize;
        img[i..i + 3].try_into().unwrap()
    };
    let mut list = Overlay::default();
    list.rect(
        Vec2::new(10., 10.),
        Vec2::new(80., 45.),
        [32, 126, 198, 255],
    );
    list.rect(Vec2::new(36., 12.), Vec2::new(20., 22.), [224, 42, 6, 128]);
    let view = OverlayView::new(&camera, [w, h]);
    list.world_line(
        &view,
        camera.pos + DVec3::new(4., 0., -6.),
        camera.pos + DVec3::new(4., 0., 6.),
        2.,
        [25, 240, 86, 255],
    );
    list.rect(Vec2::new(108., 10.), Vec2::new(116., 50.), [0, 0, 0, 255]);
    let mut font = OverlayFont::default();
    font.text(
        &mut list,
        Vec2::new(112., 10.),
        16,
        "World Δ\n−204.8 km",
        [245, 245, 245, 255],
    );
    r.set_overlay(&mut gpu, &list)?;
    for streamed in [true, false] {
        let times = if streamed {
            r.render_streamed(&gpu, &mut world, &[], &setup)?
        } else {
            let voxels = [2u8; 64];
            r.set_body_models(&[([4, 4, 4], &voxels)])?;
            r.set_bodies(vec![voxel_engine::bodies::BodyInstance {
                pos: [2., 0., 0.],
                rot: [0., 0., 0., 1.],
                ..Default::default()
            }]);
            r.render(&gpu, &setup)?
        };
        assert!(times.hud > 0. && times.effects >= times.hud);
        if streamed {
            assert_eq!(times.effects_parts[1], 0.);
        }

        let drawn = r.read_pixels(&gpu)?;
        assert_eq!(px(&drawn, 16, 16), [32, 126, 198]);
        let blended = px(&drawn, 46, 22);
        assert!(
            blended
                .into_iter()
                .zip([128, 84, 102])
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "{blended:?}"
        );
        for x in [0, 1, 50, 120, 238, 239] {
            assert_eq!(px(&drawn, x, 72), [25, 240, 86]);
        }
        for y in [10..28, 28..47] {
            let shaded: Vec<_> = y
                .flat_map(|y| (110..224).map(move |x| (x, y)))
                .map(|(x, y)| px(&drawn, x, y)[0])
                .collect();
            assert!(shaded.iter().filter(|&&v| v > 180).count() > 20);
            assert!(shaded.iter().filter(|&&v| v > 0 && v < 180).count() > 20);
        }
    }
    list.clear();
    r.set_overlay(&mut gpu, &list)?;
    r.set_bodies(Vec::new());
    assert_eq!(r.render(&gpu, &setup)?.hud, 0.);
    let restored = r.read_pixels(&gpu)?;
    for (x, y) in [(16, 16), (46, 22), (114, 15), (134, 36), (50, 72)] {
        assert!(px(&clear, x, y)
            .into_iter()
            .zip(px(&restored, x, y))
            .all(|(a, b)| a.abs_diff(b) <= 3));
    }
    r.destroy(&mut gpu);
    world.destroy(&mut gpu);
    Ok(())
}
