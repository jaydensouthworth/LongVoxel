//! Regressions at a sharp shadow edge. The actor is always in the same
//! pose. A small discrete clock step takes the central column of its
//! light grid from shade to sun. Both states must be visible, with no
//! pulse in between or alternating parity after the transition.
use anyhow::Result;
use glam::{DVec3, Quat, Vec2, Vec3};
use voxel_engine::{
    atmosphere::Environment,
    crowd::{Frame, Instance, Model, Paint, Pose, SAMPLES},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    material::{Material, MaterialRegistry},
    renderer::WorldInfo,
    source::{RegionClass, VoxelSource},
    types::{Camera, FrameSetup},
    world::{build_world, BuildParams},
};


// One long, independently moving part. The representative image
// deliberately points it to the *other* side of the body.
fn pole() -> Result<Model> {
    use voxel_engine::crowd::Part;
    let parts = [
        Part { dims: [8, 30, 8], cells: &[1; 1920], voxel_size_m: 0.0625 },
        Part { dims: [1, 32, 1], cells: &[1; 32], voxel_size_m: 0.0625 },
    ];
    let poses: Vec<_> = (0..SAMPLES).flat_map(|i| [
        Pose { translation: Vec3::new(-0.25, 0., -0.25), rotation: Quat::IDENTITY },
        Pose {
            translation: Vec3::new(-0.03125, 0., if i == 0 { -1. } else { 0.92 }),
            rotation: Quat::from_rotation_x(if i == 0 { 0. } else { i as f32 * 0.015 - 0.25 }),
        },
    ]).collect();
    let mut model = Model::bake_tracks_retaining(&parts, &poses, &[0], &[0.; 2], &[1.; SAMPLES*2], &[1])?;
    model.set_paint(1, Paint {
        // A dark matte surface against the sky isolates coverage,
        // even where only one of the four samples touches the pole.
        albedo: Vec3::splat(0.001),
        roughness: 1., f0: 0., wrap: 0.,
    })?;
    model.detail_span(1.875)?;
    Ok(model)
}

struct Awning;

impl VoxelSource for Awning {
    fn classify(&self, [x, y, z]: [i64; 3], size: i64) -> RegionClass {
        if y >= 96 || y + size <= 80 || z >= 128 || x + size <= 96 || x >= 192 {
            RegionClass::Empty
        } else if y >= 80 && y + size <= 96 && z + size <= 128 && x >= 96 && x + size <= 192 {
            RegionClass::Solid(1)
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(
        &self,
        origin: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        _: &mut [f32; 3],
    ) -> u64 {
        let mut mask = 0;
        for (i, m) in mats.iter_mut().enumerate() {
            let p = std::array::from_fn(|d| origin[d] + ((i >> (2 * d)) & 3) as i64 * cell);
            if self.classify(p, 1) == RegionClass::Solid(1) {
                *m = 1;
                mask |= 1u64 << i;
            }
        }
        mask
    }
}

#[test]
#[ignore = "requires a Vulkan device"]
fn clock_step_blends_visibility_at_an_awning_edge() -> Result<()> {
    let mut registry = MaterialRegistry::new();
    registry.set(1, "cover", Material::hard([0.3; 3], 0., 0.));
    let world = build_world(
        &Awning,
        &BuildParams {
            depth: 4,
            anchor_vox: [84., 47., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut poses = [Pose {
        rotation: Quat::IDENTITY,
        translation: Vec3::new(-0.3125, 0., -0.3125),
    }; SAMPLES];
    // Two non-adjacent takes. At one quarter of the change their
    // interpolated position must be exactly the ordinary pose.
    poses[47].translation.z -= 0.0625;
    poses[55].translation.z += 0.1875;
    let mut model = Model::bake(&[([10, 30, 10], &[1; 3000])], &poses)?;
    model.set_paint(
        1,
        Paint {
            albedo: Vec3::new(0.55, 0.19, 0.05),
            roughness: 0.82,
            f0: 0.03,
            wrap: 0.1,
        },
    )?;
    // The same box at both levels gives us a second, independent
    // calibration. Keep the awning test in the ordinary mesh band.
    model.refine(0.021, |surface| surface.stamp(
        0,
        voxel_engine::crowd::Part {
            dims: [10, 30, 10],
            cells: &[1; 3000],
            voxel_size_m: 0.0625,
        },
        0.,
        [&[]; 3],
        |xyz| Vec3::from_array(xyz.map(|x| x as f32 * 0.0625))
    ))?;
    let models = [model, pole()?];
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    const W: u32 = 320;
    const H: u32 = 180;
    let mut view = HeadlessRenderer::new(&mut gpu, W, H)?;
    view.inner.bind_world(
        &gpu,
        &buffers.nodes,
        &buffers.mats,
        &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let samples = (|| -> Result<_> {
        view.inner.set_materials(&mut gpu, &registry)?;
        view.set_effects(&mut gpu, Default::default())?;
        view.set_crowd(&mut gpu, &models, 4)?;
        let mut setup = FrameSetup {
            camera: Camera {
                pos: DVec3::new(5., 2.9375, 8.),
                yaw: 0.,
                pitch: 0.,
                fov_y: 55f32.to_radians(),
            },
            lod_bias: 1.,
            debug: 0.,
            beam: false,
            checkerboard: true,
            quarter: true,
            eighth: false,
            sixteenth: false,
            temporal_start: true,
            eye_submerged: false,
            clearance_vox: 0.,
            time_s: 0.,
        };
        let mut actors = Frame::default();
        let mut reference = Frame::default();
        // Same figure, camera and target. Deliberately collect the reference
        // for a viewport one pixel shorter. This forces the general vertex
        // shader when the renderer sees the larger target. Both projections
        // select full geometry, well inside the mesh band.
        let instance = Instance {
                at: DVec3::new(11.75, 2., 8.),
                facing: Vec2::new(-1., 1.).normalize(),
                phase: 0.,
                uniform: [0; 2],
                selected: false,
        };
        actors.begin(&models, setup.camera, [W,H])?.push(0,instance);
        reference.begin(&models, setup.camera, [W-2,H-1])?.push(0,instance);
        assert_eq!(actors.counts(),reference.counts());
        assert_eq!(actors.counts().geometry,1);
        let mut means = vec![];
        let mut prior = Vec::<u8>::new();
        let mut largest = 0;
        for i in 0..70 {
            if i == 0 || i == 30 {
                let z = if i == 0 { 0.0005 } else { -0.0005 };
                view.inner.set_environment(Environment {
                    sun_dir: Vec3::new(-1., 1., z).normalize(),
                    sun_radius: 0.0047,
                    ..Environment::default()
                });
            }
            setup.time_s = f64::from(i) / 120.;
            view.set_crowd_frame(if i%2==0 {&actors} else {&reference})?;
            view.render(&gpu, &setup)?;
            if i >= 26 {
                let px = view.read_pixels(&gpu)?;
                // Compare pixels inside the actor, clear of the world and
                // its temporal reconstruction. Cover both stable states.
                let mut patch = Vec::new();
                for y in H/2-18..H/2+18 {
                    let at = ((y*W+W/2-4)*4) as usize;
                    patch.extend_from_slice(&px[at..at+8*4]);
                }
                if (27..30).contains(&i) || i>=64 {
                    for (a,b) in patch.iter().zip(&prior) {
                        largest = largest.max(a.abs_diff(*b));
                    }
                }
                prior = patch;
                // Well inside the silhouette, on both frame slots.
                let mut sum = 0;
                for y in H / 2 - 6..H / 2 + 6 {
                    for x in W / 2 - 2..W / 2 + 2 {
                        sum += u32::from(px[4 * (y * W + x) as usize + 1]);
                    }
                }
                means.push(sum as f32 / 48.);
            }
        }
        // The frame builder uses the apparent size at collection.
        // Walk both bands by changing that size but leave the rendered
        // view fixed, under unobstructed sky. A hole reveals sky. A
        // mismatched sample count brightens an otherwise uniform face.
        setup.camera.pos.z = 13.;
        let box_at = Instance {
            at: DVec3::new(11.75, 2., 13.),
            facing: -Vec2::X,
            ..instance
        };
        let mut levels = Vec::new();
        let mut pairs = [0; 2];
        for height in (53..=362u32).rev().step_by(3) {
            setup.time_s += 1./120.;
            actors.begin(&models, setup.camera, [height*2,height])?.push(0, box_at);
            let count = actors.counts();
            pairs[0]+=usize::from(actors.geometry_triangles(&models)>models[0].base_triangles());
            pairs[1]+=usize::from(count.geometry==1 && count.distant==1);
            view.set_crowd_frame(&actors)?;
            view.render(&gpu,&setup)?;
            let px = view.read_pixels(&gpu)?;
            let mut sum = 0;
            for y in H/2-5..H/2+5 {
                for x in W/2-4..W/2+4 {
                    sum += u32::from(px[4*(y*W+x) as usize+1]);
                }
            }
            levels.push(sum as f32 / 80.);
        }
        // Watch the same square of a rotating surface across the edge of
        // the awning. Force the ordinary mesh on both frames. Collection
        // at half height assigns the actor to the cheap lighting range.
        // The actual viewport is larger, so the renderer must issue its
        // direct vertex rays instead. At full height the same rays can
        // be shared across seams, including in the lattice transition.
        let mut peak = 0;
        let mut dark = u8::MAX;
        let mut bright = 0;
        setup.camera.pos.z = 8.;
        for i in 0..24 {
            let pixels = [426.,442.,456.,550.,650.,712.][i%6];
            setup.camera.fov_y = 2.*(0.9375*H as f32/(6.75*pixels)).atan();
            let angle = 0.19*i as f32;
            let unit = Instance {
                at: DVec3::new(11.75,2.,7.65 + i as f64*0.03),
                facing: Vec2::new(-angle.cos(),angle.sin()),
                ..instance
            };
            setup.camera.pos.z = unit.at.z;
            let mut prior = Vec::new();
            // Three passes also exercise both frame slots for a
            // transition with each of the two sunlight evaluation paths.
            for (pass, divisor) in [1,2,1].into_iter().enumerate() {
                use voxel_engine::crowd::{Blend, Transition};
                setup.time_s += 1./120.;
                let mut screen=actors.begin(&models,setup.camera,[W/divisor,H/divisor])?;
                if pass == 0 {
                    screen.push_blended_visible(0,unit,Vec2::ZERO,0,1.,Blend::single(i as f32+0.5),false);
                } else {
                    screen.push_transition(0,unit,Vec2::ZERO,0,1.,Blend::single(47.),
                        Some(Transition { to: Blend::single(55.), fraction: 0.25 }),false);
                }
                assert_eq!(actors.geometry_triangles(&models),models[0].base_triangles());
                view.set_crowd_frame(&actors)?;
                view.render(&gpu,&setup)?;
                let px = view.read_pixels(&gpu)?;
                let mut patch = Vec::new();
                for y in H/2-42..H/2+42 {
                    for x in W/2-40..W/2+40 {
                        let channel=px[4*(y*W+x) as usize+1];
                        dark=dark.min(channel);
                        bright=bright.max(channel);
                        patch.push(channel);
                    }
                }
                if pass!=0 {
                    for (a,b) in prior.iter().zip(&patch) {
                        peak = peak.max(u8::abs_diff(*a,*b));
                    }
                }
                prior=patch;
            }
        }
        assert!(bright-dark>20,"shadow edge not exercised");
        assert!(peak<=1,"shared sunlight differed by {peak} levels");
        {
        // The rod is outside of the body's silhouette. Check both
        // sides so an extra copy in a stale image is also detected.
        setup.camera.pos.z = 13.;
        setup.camera.fov_y = 55f32.to_radians();
        let mut peak = 0;
        // Let the sky history settle, then compare the silhouette
        // against the empty sky as well as the lit colours.
        actors.begin(&models,setup.camera,[W,H])?;
        view.set_crowd_frame(&actors)?;
        for _ in 0..24 {
            setup.time_s += 1./120.;
            view.render(&gpu, &setup)?;
        }
        let strip = |px: &[u8]| {
            let mut strip = Vec::new();
            for y in H/2-33..H/2+28 {
                for x in W/2-46..W/2+46 {
                    if x.abs_diff(W/2) >= 13 {
                        strip.push(px[4*(y*W+x) as usize+1]);
                    }
                }
            }
            strip
        };
        let background = strip(&view.read_pixels(&gpu)?);
        let mut mismatch = 0;
        let mut motion = 0;
        let mut last: Vec<u8> = Vec::new();
        let mut pairs = 0;
        for i in 0..17 {
            use voxel_engine::crowd::{Blend, Transition};
            let yaw = i as f32 * 0.027 - 0.2;
            let unit = Instance { facing: Vec2::new(yaw.cos(), yaw.sin()), ..box_at };
            let mut exact = Vec::new();
            for h in [220, 123, 108, 100, 60] {
                setup.time_s += 1./120.;
                actors.begin(&models,setup.camera,[h*2,h])?.push_transition(
                    1,unit,Vec2::ZERO,0,1.,Blend::single(i as f32 + 1.25),
                    Some(Transition { to: Blend::single(30.), fraction: 0.15 }),false,
                );
                let count = actors.counts();
                if h==220 {assert_eq!(count.distant,0);}
                if h==60 {assert_eq!(count.geometry,0);}
                if count.distant>0 && count.geometry>0 { pairs+=1; }
                view.set_crowd_frame(&actors)?;
                view.render(&gpu,&setup)?;
                let strip=strip(&view.read_pixels(&gpu)?);
                if h == 220 {
                    motion+=last.iter().zip(&strip).filter(|(a,b)| a.abs_diff(**b)>20).count();
                    last.clone_from(&strip);
                    exact=strip;
                } else {
                    for (k,(&a,&b)) in exact.iter().zip(&strip).enumerate() {
                        mismatch+=usize::from((a.abs_diff(background[k])>8)!=(b.abs_diff(background[k])>8));
                        peak=peak.max(a.abs_diff(b));
                    }
                }
            }
        }
        eprintln!("attachment {pairs} blends, {motion} changes, peak change {peak}");
        assert_eq!(mismatch,0,"rod silhouette changed between tiers");
        assert!(motion>400 && pairs>10 && peak<=2);
        }
        // Same occluded geometry twice. The larger reservation enables
        // the visibility pass on compatible devices. Exercise two frame
        // slots, some complete occlusions and subpixel slivers at edges.
        setup.camera.fov_y = 31f32.to_radians();
        setup.camera.pos.z = 13.;
        // The sky behind the formation is temporally reconstructed.
        for _ in 0..80 {
            view.render(&gpu, &setup)?;
        }
        let mut full = Vec::new();
        for capacity in [64,4096] {
            view.set_crowd(&mut gpu, &models, capacity)?;
            // Include the complementary coverage of both transitions, plus
            // actors partially covering a third-person camera's sight line.
            for i in 0..48u32 {
                let height=if i<16 {H*5}else{54+(i-16)*11};
                let mut screen = actors.begin(&models, setup.camera, [height*2,height])?;
                if capacity>64 {screen.cull_components(view.inner.environment().sun_dir);}
                if i%3==2 {screen.keep_in_view(DVec3::new(14.,2.,13.),0.92,0.78);}
                for j in 0..24 {
                    let angle = 0.21*j as f32 + 0.073*i as f32;
                    screen.push(0,Instance {
                        at: DVec3::new(9.0 + (j/6) as f64 * 1.31, 1.91 + (j%3) as f64 * 0.18,
                            11.65 + (j%6) as f64 * 0.54),
                        facing: Vec2::new(-angle.cos(), angle.sin()),
                        ..instance
                    });
                }
                assert!(actors.counts().submitted()>=24);
                setup.time_s = 5.0 + f64::from(i)/60.;
                view.set_crowd_frame(&actors)?;
                view.render(&gpu,&setup)?;
                let px = view.read_pixels(&gpu)?;
                let mut image = Vec::new();
                for y in 0..H {
                    let start = ((y*W + W/6)*4) as usize;
                    image.extend_from_slice(&px[start..start+(W as usize*2/3)*4]);
                }
                if capacity==64 {
                    full.push(image);
                } else {
                    let delta = image.iter().zip(&full[i as usize]).map(|(a,b)| a.abs_diff(*b)).max();
                    assert_eq!(delta,Some(0),"occlusion changed frame {i}");
                }
            }
        }
        // The neighbours are beside, never in front of, the receiving
        // patch. A light behind the box removes direct illumination from
        // its near face. Only diffuse interreflection can change here.
        view.inner.set_environment(Environment {
            sun_dir: Vec3::new(1., 1., 0.).normalize(),
            ..Environment::default()
        });
        let mut luminance = vec![];
        for filled in [false, false, true, true, true, false, false] {
            let mut screen = actors.begin(&models, setup.camera, [W,H])?;
            screen.push(0, box_at);
            if filled {
                for x in [10., 10.7, 11.4] {
                    for z in [-0.66, 0.66] {
                        screen.push(0, Instance {
                            at: DVec3::new(x, 2., box_at.at.z+z), ..box_at
                        });
                    }
                }
            }
            setup.time_s += 1./60.;
            view.set_crowd_frame(&actors)?;
            view.render(&gpu, &setup)?;
            let px = view.read_pixels(&gpu)?;
            let mut sum = 0u32;
            for y in H/2-6..H/2+6 {
                for x in W/2-4..W/2+4 {
                    let p = (4*(y*W+x)) as usize;
                    sum += px[p..p+3].iter().copied().map(u32::from).sum::<u32>();
                }
            }
            luminance.push(sum as f32/(3.*8.*12.));
        }
        eprintln!("fill and clear {luminance:.2?}");
        assert!(luminance[1]-luminance[2]>0.4, "no occlusion from neighbours");
        for (i, reference) in [(3,2), (4,2), (5,1), (6,1)] {
            assert!((luminance[i]-luminance[reference]).abs()<0.1,
                "stale lighting at frame {i}");
        }
        Ok((means,largest,levels,pairs))
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let (means, largest, levels, pairs) = samples?;
    eprintln!("tier blends {pairs:?}");
    assert!(pairs.into_iter().all(|n| n>=5));
    let first=levels[0];
    let last=levels[levels.len()-1];
    for &level in &levels {
        assert!(level >= first.min(last)-3. && level <= first.max(last)+3.,
            "light pulse during transition, {levels:.1?}");
    }
    eprintln!("peak window vs general channel difference {largest}");
    assert!(largest <= 1, "lighting changed across pipelines by {largest} levels");
    let change = means[means.len() - 1] - means[0];
    assert!(
        change.abs() > 15.,
        "expected a moving shadow, got {means:?}"
    );
    for p in means.windows(2) {
        let delta = (p[1] - p[0]) * change.signum();
        assert!((-1. ..=10.).contains(&delta), "flashing shadow {means:?}");
    }
    assert!(
        means[32..].iter().all(|v| (v - means[32]).abs() < 0.1),
        "unstable light {means:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a Vulkan device"]
fn partial_cover_hides_the_sky_behind_the_actor() -> Result<()> {
    // Look along the awning, one vertical edge crosses a black figure.
    // The sky is visible beside the figure and through neither surface.
    let mut registry = MaterialRegistry::new();
    registry.set(1, "cover", Material::hard([0.001; 3], 0., 0.));
    let world = build_world(
        &Awning,
        &BuildParams {
            depth: 4,
            anchor_vox: [84., 84., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let models = [pole()?];
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    const W: u32 = 320;
    const H: u32 = 180;
    let mut view = HeadlessRenderer::new(&mut gpu, W, H)?;
    view.inner.bind_world(&gpu, &buffers.nodes, &buffers.mats, &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let samples = (|| -> Result<_> {
        view.inner.set_materials(&mut gpu, &registry)?;
        view.set_effects(&mut gpu, Default::default())?;
        view.set_crowd(&mut gpu, &models, 4)?;
        let mut setup = FrameSetup {
            camera: Camera {
                pos: DVec3::new(5., 5.5, 8.),
                yaw: 0.,
                pitch: 0.15,
                fov_y: 55f32.to_radians(),
            },
            lod_bias: 1.,
            debug: 0.,
            beam: false,
            checkerboard: true,
            quarter: true,
            eighth: false,
            sixteenth: false,
            temporal_start: true,
            eye_submerged: false,
            clearance_vox: 0.,
            time_s: 0.,
        };
        let mut actors = Frame::default();
        let mut peaks = Vec::new();
        for offset in 0..8 {
            setup.camera.yaw = (offset as f32 + 0.5) / (8.*173.);
            actors.begin(&models, setup.camera, [W,H])?.push(0,Instance {
                at: DVec3::new(8.,4.85,8.),
                facing: Vec2::new(-1.,0.),
                phase: 0.,uniform:[0;2],selected:false,
            });
            for frame in 0..68 {
                view.set_crowd_frame(&actors)?;
                setup.time_s += 1./120.;
                view.render(&gpu,&setup)?;
                if frame < 64 { continue; }
                let px = view.read_pixels(&gpu)?;
                let luma = |x:u32,y:u32| {
                    let i = ((x + W*y)*4) as usize;
                    px[i..i+3].iter().copied().max().unwrap()
                };
                let mut peak=0;
                for y in H/2-11..H/2+12 {
                    for x in W/2-7..W/2+8 {
                        peak = peak.max(luma(x,y));
                    }
                }
                assert!(luma(W/2+35,H/2) > 95, "missing sky beside cover");
                peaks.push(peak);
            }
        }
        let mut max_motion=0;
        let mut edge_flash=0;
        let mut count=0;
        for i in 0..160 {
            let offset=(i as f32*0.075).sin()*3.5;
            setup.camera.yaw=offset/173.;
            setup.time_s+=1./120.;
            actors.begin(&models,setup.camera,[W,H])?.push(0,Instance {
                at: DVec3::new(8.,4.85,8.),
                facing: Vec2::new(-1.,0.),
                phase: 0.,uniform:[0;2],selected:false,
            });
            view.set_crowd_frame(&actors)?;
            view.render(&gpu,&setup)?;
            let px=view.read_pixels(&gpu)?;
            for y in H/2-11..H/2+12 {
                for x in W/2-7..W/2+8 {
                    let k=((y*W+x)*4)as usize;
                    let p=*px[k..k+3].iter().max().unwrap();
                    max_motion=max_motion.max(p);
                    if p>25 {edge_flash+=1;}
                    count+=1;
                }
            }
        }
        eprintln!("moving peak {max_motion}, {edge_flash}/{count} bright");
        Ok((peaks, max_motion, edge_flash, count))
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let (peaks, max_motion, edge_flash, count) = samples?;
    eprintln!("occlusion edges {peaks:?}");
    assert!(peaks.iter().all(|&p| p < 12));
    assert!(max_motion < 55 && edge_flash * 100 < count);
    Ok(())
}


#[test]
#[ignore = "requires a Vulkan device"]
fn a_prop_crossing_the_lens_keeps_the_far_surface_visible() -> Result<()> {
    use voxel_engine::crowd::Part;
    // A black panel against sky, centred well above the awning.
    // Approach the lens, then move away in one frame.
    let mut registry=MaterialRegistry::new();
    registry.set(1,"cover",Material::hard([0.001;3],0.,0.));
    let world = build_world(
        &Awning,
        &BuildParams { depth: 4, anchor_vox: [84.,84.,128.], gen_angle:0., prefabs:None },
        &registry,
    );
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    const W: u32 = 320;
    const H: u32 = 180;
    let mut view = HeadlessRenderer::new(&mut gpu, W, H)?;
    view.inner.bind_world(&gpu, &buffers.nodes, &buffers.mats, &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let result=(|| -> Result<_>{
        let mut m=Model::bake_parts(&[Part {
            dims:[1,16,16],cells:&[1;256],voxel_size_m:0.0625,
        }], &[Pose { translation:Vec3::new(0.,-0.5,-0.5),rotation:Quat::IDENTITY };SAMPLES])?;
        m.set_paint(1, Paint { albedo:Vec3::splat(0.001),roughness:1.,f0:0.,wrap:0. })?;
        m.fade_at_eye(2.)?;
        let models=[m];
        view.inner.set_materials(&mut gpu,&registry)?;
        view.set_effects(&mut gpu,Default::default())?;
        view.set_crowd(&mut gpu,&models, 4096)?;
        let mut setup=FrameSetup {
            camera:Camera {pos:DVec3::new(5.,10.,10.),yaw:0.,pitch:0.,fov_y:55f32.to_radians()},
            lod_bias:1., debug:0.,beam:false,checkerboard:false,quarter:false,eighth:false,sixteenth:false,
            temporal_start:true,eye_submerged:false,clearance_vox:0.,time_s:0.,
        };
        let mut actors=Frame::default();
        let distances=[2.5,1.66,1.4,1.15,0.58,2.5];
        let mut values=vec![];
        for x in distances {
            actors.begin(&models,setup.camera,[W,H])?.push(0, Instance{
                at:setup.camera.pos+DVec3::X*x,
                facing:Vec2::X,phase:0.,uniform:[0;2],selected:false,
            });
            for _ in 0..4{
                view.set_crowd_frame(&actors)?;
                setup.time_s+=1./120.;
                view.render(&gpu,&setup)?;
            }
            let px=view.read_pixels(&gpu)?;
            let mut total=0.;
            for y in H/2-10..H/2+10 {
                for x in W/2-10..W/2+10 {
                    total+=f32::from(px[((x+y*W)*4+2)as usize]);
                }
            }
            values.push(total/400.);
        }
        Ok(values)
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let values=result?;
    eprintln!("foreground transmission {values:?}");
    assert!(values[0]+50.<values[4]);
    assert!((values[0]-values[5]).abs()<2.);
    assert!(values[..5].windows(2).all(|p|p[0]+2.<p[1]));
    Ok(())
}
