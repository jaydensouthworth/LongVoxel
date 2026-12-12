use anyhow::Result;
use glam::DVec3;
use std::{collections::BTreeMap, path::Path};
use voxel_engine::types::Camera;
use voxel_scene::{
    effects::Light,
    kinds::Transform,
    spatial::{BoxHit, Selection::*, SelectionFrustum, SpatialIndex},
    Bounds, Change, Id, IdText, Overrides, Registry, ReparentMode, Scene, Target,
};

fn point(at: DVec3) -> Bounds {
    Bounds {
        lo: at.into(),
        hi: at.into(),
    }
}

fn camera(pos: DVec3) -> Camera {
    Camera {
        pos,
        yaw: 0.,
        pitch: 0.,
        fov_y: 90f32.to_radians(),
    }
}

#[test]
fn input_validation_inclusive_boundaries_and_stable_ties() -> Result<()> {
    let one = Bounds::about([0.; 3], 1., 1., 1.);
    let bad = Bounds {
        lo: [2.; 3],
        hi: [-1.; 3],
    };
    let nan = point(DVec3::NAN);
    assert!(SpatialIndex::build(vec![(Id(1), one), (Id(1), one)]).is_err());
    assert!(SpatialIndex::build(vec![(Id(2), bad)]).is_err());
    let mut tree = SpatialIndex::build(vec![
        (Id(5), one),
        (Id(4), point(DVec3::X)),
        (Id(3), one),
        (Id(2), point(-DVec3::X)),
    ])?;
    assert!(tree.set(Id(3), bad).is_err());
    assert!(tree.set(Id(9), nan).is_err());
    assert_eq!(tree.len(), 4);
    assert_eq!(tree.bounds(Id(3)), Some(one));
    let mut ids = vec![Id(77)];
    tree.in_box(one, Contained, &mut ids)?;
    assert_eq!(ids, [Id(2), Id(3), Id(4), Id(5)]);
    tree.in_box(point(DVec3::X), Intersects, &mut ids)?;
    assert_eq!(ids, [Id(3), Id(4), Id(5)]);
    tree.in_sphere(DVec3::ZERO, 1., Contained, &mut ids)?;
    assert_eq!(ids, [Id(2), Id(4)]);
    tree.in_sphere(DVec3::X * 2., 1., Intersects, &mut ids)?;
    assert_eq!(ids, [Id(3), Id(4), Id(5)]);
    assert!(tree
        .in_sphere(DVec3::ZERO, -1., Contained, &mut ids)
        .is_err());
    assert!(tree.in_box(nan, Contained, &mut ids).is_err());
    assert_eq!(
        tree.nearest(DVec3::ZERO, 0.)?,
        Some(BoxHit {
            id: Id(3),
            distance_m: 0.
        })
    );
    assert_eq!(tree.nearest(DVec3::splat(2.), 1.)?, None);
    assert!(tree.nearest(DVec3::NAN, 2.).is_err());
    let mut hits = Vec::new();
    tree.ray(DVec3::ZERO, DVec3::X * 200., 1., &mut hits)?;
    assert_eq!(
        hits,
        [
            BoxHit {
                id: Id(3),
                distance_m: 0.
            },
            BoxHit {
                id: Id(5),
                distance_m: 0.
            },
            BoxHit {
                id: Id(4),
                distance_m: 1.
            }
        ]
    );
    tree.ray(DVec3::new(3., 1., 0.), DVec3::NEG_X, 2., &mut hits)?;
    assert_eq!(
        hits,
        [
            BoxHit {
                id: Id(3),
                distance_m: 2.
            },
            BoxHit {
                id: Id(5),
                distance_m: 2.
            }
        ]
    );
    tree.ray(DVec3::new(3., 1.01, 0.), DVec3::NEG_X, 2., &mut hits)?;
    assert!(hits.is_empty());
    assert!(tree.ray(DVec3::ZERO, DVec3::ZERO, 2., &mut hits).is_err());
    assert!(tree
        .ray(DVec3::ZERO, DVec3::X, f64::INFINITY, &mut hits)
        .is_err());
    assert_eq!(tree.remove(Id(4)), Some(point(DVec3::X)));
    assert_eq!(tree.remove(Id(4)), None);
    for id in [3, 2, 5] {
        tree.remove(Id(id));
    }
    assert_eq!(tree.nearest(DVec3::ZERO, 0.)?, None);
    tree.in_box(one, Contained, &mut ids)?;
    assert!(ids.is_empty());
    Ok(())
}

#[test]
fn drag_rectangle_matches_click_ray_at_two_thousand_kilometres() -> Result<()> {
    let eye = DVec3::new(-2_000_000., 3., 2_000_000.);
    let cam = camera(eye);
    let view = [1280, 720];
    let center = [640., 360.];
    let ray = cam.viewport_ray(view, center).unwrap();
    assert_eq!(ray, DVec3::X);
    assert!(cam.viewport_ray(view, [1280.1, 5.]).is_none());
    assert!(cam.viewport_ray([1, 0], center).is_none());
    let top_right = cam.viewport_ray(view, [960., 180.]).unwrap();
    assert!(top_right.y > 0. && top_right.z > 0.);
    let points = SpatialIndex::build(vec![
        (Id(1), point(eye + ray * 4.)),
        (Id(2), point(eye + ray * 4. + 0.01 * DVec3::Y)),
        (Id(3), point(eye + top_right * 7.)),
        (Id(4), point(eye - ray)),
        (Id(5), point(eye + ray * 10.)),
    ])?;
    let rect = SelectionFrustum::new(&cam, view, [640.5, 360.5], [639.5, 359.5], 4., 9.)?;
    let mut out = Vec::new();
    points.in_frustum(&rect, Contained, &mut out);
    assert_eq!(out, [Id(1)]);
    let right = SelectionFrustum::new(&cam, view, [959., 181.], [2000., -200.], 0., 7.)?;
    points.in_frustum(&right, Intersects, &mut out);
    assert_eq!(out, [Id(3)]);
    let cross = Bounds::about((eye + 4. * ray).into(), 1., 1., 1.);
    assert!(rect.matches(cross, Intersects));
    assert!(!rect.matches(cross, Contained));
    assert!(!rect.matches(point(DVec3::NAN), Contained));
    for (a, b, near, far) in [
        (center, center, 0., 8.),
        ([0., 0.], center, 2., 2.),
        ([0., 0.], center, -1., 10.),
        ([1280., 0.], [1290., 10.], 1., 10.),
        ([0., 0.], [f64::NAN, 0.], 1., 10.),
    ] {
        assert!(SelectionFrustum::new(&cam, view, a, b, near, far).is_err());
    }
    assert!(
        SelectionFrustum::new(&Camera { fov_y: 0., ..cam }, view, [0.; 2], center, 1., 9.).is_err()
    );
    Ok(())
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 32
    }
    fn offset(&mut self, range: f64) -> DVec3 {
        DVec3::from_array(std::array::from_fn(|_| {
            (self.next() as f64 / 2147483648. - 1.) * range
        }))
    }
    fn bounds(&mut self, eye: DVec3) -> Bounds {
        let p = eye + self.offset(20.);
        let half = self.offset(4.).abs();
        Bounds {
            lo: (p - half).into(),
            hi: (p + half).into(),
        }
    }
}

#[test]
fn moves_and_deletes_match_an_exhaustive_scan() -> Result<()> {
    let mut rng = Random(7329);
    let eye = DVec3::new(410_035., 0., -2_000_000.);
    let mut source: BTreeMap<_, _> = (0..1024).map(|id| (Id(id), rng.bounds(eye))).collect();
    let mut tree = SpatialIndex::build(source.iter().map(|(&id, &b)| (id, b)).collect())?;
    let mut found = Vec::new();
    for frame in 0..128 {
        for _ in 0..64 {
            let id = Id(rng.next() % 1536);
            if rng.next() % 3 == 0 {
                assert_eq!(tree.remove(id), source.remove(&id));
            } else {
                let bounds = rng.bounds(eye);
                assert_eq!(tree.set(id, bounds)?, source.insert(id, bounds));
            }
        }
        let focus = eye + rng.offset(20.);
        let r = 2. + (frame % 11) as f64;
        let distance = |b: Bounds| {
            let mut total = 0.;
            for i in 0..3 {
                let d = (b.lo[i] - focus[i]).max(focus[i] - b.hi[i]).max(0.);
                total += d * d;
            }
            total.sqrt()
        };
        let nearest = source
            .iter()
            .map(|(&id, &b)| BoxHit {
                id,
                distance_m: distance(b),
            })
            .filter(|h| h.distance_m <= r)
            .min_by(|a, b| {
                a.distance_m
                    .total_cmp(&b.distance_m)
                    .then_with(|| a.id.cmp(&b.id))
            });
        assert_eq!(tree.nearest(focus, r)?, nearest);
        for mode in [Intersects, Contained] {
            tree.in_sphere(focus, r, mode, &mut found)?;
            let expect: Vec<_> = source
                .iter()
                .filter_map(|(&id, &b)| match mode {
                    Intersects => (distance(b) <= r).then_some(id),
                    Contained => corners(b)
                        .iter()
                        .all(|p| p.distance(focus) <= r)
                        .then_some(id),
                })
                .collect();
            assert_eq!(found, expect);
            tree.in_box(Bounds::about(focus.into(), r, r, r), mode, &mut found)?;
            let expect: Vec<_> = source
                .iter()
                .filter_map(|(&id, b)| {
                    (0..3)
                        .all(|i| match mode {
                            Intersects => b.hi[i] >= focus[i] - r && b.lo[i] <= focus[i] + r,
                            Contained => b.lo[i] >= focus[i] - r && b.hi[i] <= focus[i] + r,
                        })
                        .then_some(id)
                })
                .collect();
            assert_eq!(found, expect);
        }
    }
    Ok(())
}

fn corners(b: Bounds) -> [DVec3; 8] {
    std::array::from_fn(|i| {
        DVec3::from_array(std::array::from_fn(|axis| {
            if i & (1 << axis) == 0 {
                b.lo[axis]
            } else {
                b.hi[axis]
            }
        }))
    })
}

// An independent reference clips the 12 edges of each polyhedron by the
// other's half-spaces. The production test uses separating axes instead.
fn clips(a: [f64; 6], b: [f64; 6]) -> bool {
    let (mut lo, mut hi) = (0f64, 1f64);
    for (x, y) in a.into_iter().zip(b) {
        if x < 0. && y < 0. {
            return false;
        }
        if x < 0. {
            lo = lo.max(x / (x - y));
        }
        if y < 0. {
            hi = hi.min(x / (x - y));
        }
    }
    lo <= hi
}

fn edge_inside(points: [DVec3; 8], planes: impl Fn(DVec3) -> [f64; 6]) -> bool {
    let sides = points.map(planes);
    (0..8).any(|i| {
        [1, 2, 4]
            .into_iter()
            .any(|step| i & step == 0 && clips(sides[i], sides[i + step]))
    })
}

#[test]
fn rotated_marquee_agrees_with_edge_clipping() -> Result<()> {
    let eye = DVec3::new(2_000_000., -50., -2_000_000.);
    let mut rng = Random(637492);
    let objects: Vec<_> = (0..1400).map(|i| (Id(i), rng.bounds(eye))).collect();
    let tree = SpatialIndex::build(objects.clone())?;
    let mut out = vec![];
    let view = [1600, 900];
    let (z0, z1) = (1.7, 21.);
    for step in 0..23 {
        let cam = Camera {
            yaw: step as f32 * 0.35,
            pitch: -1.4 + step as f32 * 0.13,
            ..camera(eye)
        };
        let a = [100. + step as f64 * 36., 174.];
        let b = [1094., 788.];
        let volume = SelectionFrustum::new(&cam, view, a, b, z0, z1)?;
        let from_world = cam.basis().as_dmat3().inverse();
        let tan = (cam.fov_y as f64 * 0.5).tan();
        let x = |p: f64| (p - 800.) * tan / 450.;
        let y = |p: f64| (450. - p) * tan / 450.;
        let frustum_planes = |p: DVec3| {
            let q = from_world * (p - eye);
            [
                q.z - z0,
                z1 - q.z,
                q.x - x(a[0]) * q.z,
                x(b[0]) * q.z - q.x,
                q.y - y(b[1]) * q.z,
                y(a[1]) * q.z - q.y,
            ]
        };
        let frustum_points = std::array::from_fn(|i| {
            let p = [
                if i & 1 == 0 { a[0] } else { b[0] },
                if i & 2 == 0 { a[1] } else { b[1] },
            ];
            eye + cam.viewport_direction(view, p).unwrap() * if i & 4 == 0 { z0 } else { z1 }
        });
        for mode in [Intersects, Contained] {
            tree.in_frustum(&volume, mode, &mut out);
            let expect: Vec<_> = objects
                .iter()
                .filter_map(|&(id, b)| {
                    let pts = corners(b);
                    let hit = match mode {
                        Contained => pts
                            .iter()
                            .all(|&p| frustum_planes(p).iter().all(|&s| s >= 0.)),
                        Intersects => {
                            edge_inside(pts, frustum_planes)
                                || edge_inside(frustum_points, |p| {
                                    let lo = p - DVec3::from(b.lo);
                                    let hi = DVec3::from(b.hi) - p;
                                    [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
                                })
                        }
                    };
                    hit.then_some(id)
                })
                .collect();
            assert_eq!(out, expect, "step {step} {mode:?}");
        }
    }
    Ok(())
}

fn open(name: &str) -> Result<Scene> {
    Scene::read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../assets/scenes/{name}/{name}.scene.ron")),
        &Registry::core(),
        &Overrides::default(),
    )
}

fn check_gate(s: &Scene) -> Result<()> {
    let idx = s.spatial()?;
    let mut n = 0;
    for (row, record) in s.stage().entities().iter().enumerate() {
        let id = s.stage().id(row);
        let name = record.id.0.as_str();
        let expected = if !s.stage().in_use(row) || name == "sun" {
            None
        } else {
            n += 1;
            Some(
                s.placed_bounds(id)?
                    .or_else(|| s.bounds(name))
                    .unwrap_or_else(|| point(s.stage().placed(row).at.into())),
            )
        };
        assert_eq!(idx.bounds(id), expected, "{name}");
    }
    assert_eq!(idx.len(), n);
    Ok(())
}

#[test]
fn linked_models_light_edits_and_structural_history_update_live_bounds() -> Result<()> {
    let mut s = open("waystation")?;
    check_gate(&s)?;
    let a = s.id("first").unwrap();
    let b = s.id("second").unwrap();
    let bulb = s.id("first/lamp/light").unwrap();
    let glass = s.id("first/lamp/glass").unwrap();
    let before = s.spatial()?.bounds(glass).unwrap();
    let mut t = s.typed::<Transform>(a).unwrap().clone();
    t.at = [-2_000_000.125, 28., 2_000_000.25];
    t.rot = voxel_scene::kinds::Rot::Yaw(35.);
    s.set(a, &t)?;
    assert_ne!(s.spatial()?.bounds(glass), Some(before));
    check_gate(&s)?;
    let old = s.spatial()?.bounds(bulb);
    let mut lamp = s.typed::<Light>(bulb).unwrap().clone();
    lamp.radius_m = 20.;
    s.set(bulb, &lamp)?;
    assert_ne!(s.spatial()?.bounds(bulb), old);
    check_gate(&s)?;
    let previous = s.spatial()?.bounds(bulb);
    lamp.radius_m = f32::NAN;
    assert!(s.set(bulb, &lamp).is_err());
    assert_eq!(s.spatial()?.bounds(bulb), previous);
    check_gate(&s)?;

    let mut s = open("waystation")?;
    check_gate(&s)?;
    let (dup, copy) = s.duplicate_branch(a)?;
    let undo = s.apply(dup)?;
    check_gate(&s)?;
    let redo = s.apply(undo)?;
    assert!(s.spatial()?.bounds(copy).is_none());
    check_gate(&s)?;
    s.apply(redo)?;
    check_gate(&s)?;
    let reparent = s.reparent_branch(a, Some(b), ReparentMode::KeepLocal)?;
    let undo_parent = s.apply(reparent)?;
    assert_ne!(s.spatial()?.bounds(glass), Some(before));
    check_gate(&s)?;
    let off = s.apply(Change::SetOff {
        target: Target::Entity(IdText("second".into())),
        off: true,
    })?;
    assert_eq!(s.spatial()?.bounds(glass), None);
    check_gate(&s)?;
    s.apply(off)?;
    s.apply(undo_parent)?;
    assert_eq!(s.spatial()?.bounds(glass), Some(before));
    check_gate(&s)?;
    let back = s.apply(s.delete_branch(b)?)?;
    check_gate(&s)?;
    s.apply(back)?;
    check_gate(&s)?;
    Ok(())
}

#[test]
fn animated_origins_are_selectable_and_environment_is_excluded() -> Result<()> {
    let s = open("courier")?;
    let idx = s.spatial()?;
    assert_eq!(idx.len(), 2);
    assert_eq!(
        idx.bounds(s.id("courier").unwrap()),
        Some(point(DVec3::new(32., 8., 32.)))
    );
    assert!(idx.bounds(s.id("sun").unwrap()).is_none());
    Ok(())
}

#[test]
#[ignore = "release timing for many objects"]
fn measure_sector_queries() -> Result<()> {
    use std::{hint::black_box, time::Instant};
    let focus = DVec3::new(-2_000_000., 0., 2_000_000.);
    let mut rng = Random(17);
    let count = 100_000;
    let objects: Vec<_> = (0..count)
        .map(|i| {
            let p = focus + rng.offset(256.);
            (Id(i), Bounds::about(p.into(), 0.5, 0.5, 0.5))
        })
        .collect();
    let start = Instant::now();
    let mut index = SpatialIndex::build(objects.clone())?;
    println!(
        "bulk {count} {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.
    );
    let mut selected = Vec::new();
    let mut hits = Vec::new();
    let mut times: [Vec<u64>; 6] = std::array::from_fn(|_| Vec::with_capacity(2000));
    let mut ret = [0; 6];
    let mut last;
    for i in 0..2100 {
        let p = focus + rng.offset(35.);
        let cam = Camera {
            yaw: i as f32 * 0.03,
            pitch: 0.3,
            ..camera(p)
        };
        let dir = cam.viewport_ray([2560, 1440], [1280., 720.]).unwrap();
        let mut sample = |k: usize, n: usize, t: Instant| {
            let ns = t.elapsed().as_nanos() as u64;
            if i >= 100 {
                times[k].push(ns);
                ret[k] += n;
            }
        };
        last = Instant::now();
        index.in_sphere(p, 15., Intersects, &mut selected)?;
        sample(0, black_box(selected.len()), last);
        last = Instant::now();
        let nearest = black_box(index.nearest(p, 100.)?);
        sample(1, usize::from(nearest.is_some()), last);
        last = Instant::now();
        index.ray(p, dir, 1000., &mut hits)?;
        sample(2, black_box(hits.len()), last);
        last = Instant::now();
        let volume =
            SelectionFrustum::new(&cam, [2560, 1440], [1120., 600.], [1440., 840.], 0.2, 250.)?;
        index.in_frustum(&volume, Intersects, &mut selected);
        sample(3, black_box(selected.len()), last);
        let mut picked = |n: usize, k: usize| -> Result<()> {
            let start = Instant::now();
            for _ in 0..n {
                let (id, mut bounds) = objects[(rng.next() % count) as usize];
                let delta = 0.15 * dir.x;
                bounds.lo[0] += delta;
                bounds.hi[0] += delta;
                black_box(index.set(id, bounds)?);
            }
            sample(k, n, start);
            Ok(())
        };
        picked(1, 4)?;
        picked(256, 5)?;
    }
    for (k, label) in ["sphere", "nearest", "ray", "marquee", "move", "move256"]
        .iter()
        .enumerate()
    {
        let v = &mut times[k];
        v.sort_unstable();
        println!(
            "{label} mean hits {:.2} median {:.3} us p99 {:.3} us",
            ret[k] as f64 / 2000.,
            v[v.len() / 2] as f64 / 1000.,
            v[v.len() * 99 / 100] as f64 / 1000.
        );
    }
    Ok(())
}

#[test]
fn moving_population_tracks_both_skins_and_voxel_parts_without_stale_boxes() -> Result<()> {
    use voxel_scene::{animation::Animations, mesh::Poses, spatial::MovingIndex};
    let mut walkers = open("walker")?.animations()?;
    let mut foxes = open("courier")?.meshes()?;
    let fox = foxes.actors()[0].id;
    let walker = walkers.actors[0].id;
    assert_ne!(fox, walker);
    let mut index = MovingIndex::default();
    let mut pieces = vec![];
    let mut poses = Poses::default();
    for frame in 0..12 {
        let at = DVec3::new(2_000_000., 0., -2_000_000. + frame as f64 * 0.06);
        let t = frame as f64 / 20.;
        walkers.actors[0].root.at = at.into();
        foxes.actors_mut().next().unwrap().root.at = (at + DVec3::Z * 3.).into();
        walkers.pose(t, &mut pieces)?;
        foxes.pose(t, at, &mut poses)?;
        let idx = index.update_actors(&pieces, &poses)?;
        assert_eq!(idx.bounds(walker), Animations::bounds(&pieces, walker));
        assert_eq!(idx.bounds(fox), poses.bounds(fox));
        assert_ne!(idx.bounds(fox), None);
        let snapshot = idx.bounds(fox);
        assert!(index
            .update([(fox, point(at)), (walker, point(DVec3::NAN))])
            .is_err());
        assert_eq!(index.spatial().bounds(fox), snapshot);
    }
    poses.clear();
    let idx = index.update_actors(&pieces, &poses)?;
    assert_eq!(idx.bounds(fox), None);
    assert!(idx.bounds(walker).is_some());
    assert!(index.update_actors(&[], &poses)?.is_empty());
    let lone = index.update([(fox, point(DVec3::ZERO)), (fox, point(DVec3::X))])?;
    assert_eq!(lone.len(), 1);
    assert_eq!(
        lone.bounds(fox),
        Some(Bounds {
            lo: [0.; 3],
            hi: [1., 0., 0.]
        })
    );
    Ok(())
}
