//! Exercise the same event clock on voxel and skinned actors.
use anyhow::Result;
use std::{path::Path, time::Duration};
use voxel_scene::{
    animation::{ActorKind, Animations, Event, Events, Playback},
    game::{GameLoop, TimePolicy},
    Layer, Overrides, Registry, Scene, Stack,
};

#[path = "common/walker.rs"]
mod walker;
const WALKER: &str = include_str!("../../../assets/scenes/walker/walker.scene.ron");
const COURIER: &str = include_str!("../../../assets/scenes/courier/courier.scene.ron");

fn scene(name: &str, text: &str) -> Result<Scene> {
    let registry = Registry::core();
    let over = Overrides::default();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
    let layer = Layer::parse(&path, text)?;
    Scene::of(
        Stack::open_layer(layer, &registry, &over)?,
        &registry,
        &over,
    )
}

fn with_markers(markers: &str) -> Result<Animations> {
    let source = walker::with_rig();
    let (prefix, tail) = source.split_once("markers: [").unwrap();
    let (_, rest) = tail.split_once("], tracks:").unwrap();
    let text = format!("{prefix}markers: [{markers}], tracks:{rest}");
    scene("walker", &text)?.animations()
}

fn names(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.name.as_ref()).collect()
}

#[test]
fn both_actor_types_follow_fixed_ticks_at_different_render_rates() -> Result<()> {
    let mut walker = scene("walker", WALKER)?;
    let courier = scene("courier", COURIER)?;
    let a = walker.animations()?;
    let m = courier.meshes()?;
    let mut events = Events::new(32);
    let all = events.between(0., 4., Some(&a), Some(&m))?.to_owned();
    assert_eq!(all.len(), 15);
    assert!(all.windows(2).all(|w| w[0].at_s < w[1].at_s));
    assert_eq!(all[0].kind, ActorKind::Voxel);
    assert_eq!(all[0].actor, walker.id("worker").unwrap());
    assert_eq!(all[1].kind, ActorKind::Mesh);
    assert_eq!(all[1].actor, courier.id("courier").unwrap());
    assert_eq!(all.last().unwrap().cycle, 3);
    for (millis, scale) in [(1, 1.), (8, 0.25), (10, 4.), (20, 2.)] {
        let mut game = GameLoop::<()>::start(&mut walker, TimePolicy::default())?;
        game.set_time_scale(scale)?;
        let mut emitted = Vec::new();
        game.set_paused(true)?;
        let frame = game.advance(Duration::from_secs(10), |_, _, _| panic!("paused clock"))?;
        assert_eq!(frame.steps, 0);
        game.set_paused(false)?;
        for _ in 0..((4000. / scale) as u64 / millis) {
            let frame = game.advance(Duration::from_millis(millis), |_, tick, _| {
                emitted.extend_from_slice(events.for_tick(tick, Some(&a), Some(&m))?);
                Ok(())
            })?;
            assert_eq!(frame.discarded, 0);
        }
        game.stop()?;
        assert_eq!(emitted, all);
    }
    Ok(())
}

#[test]
fn endpoints_are_unique_and_equal_time_markers_keep_authored_order() -> Result<()> {
    let mut a = with_markers(
        r#"
        (t:0.,name:"start"), (t:0.5,name:"A"), (t:0.5,name:"B"), (t:2.,name:"end")
    "#,
    )?;
    let mut e = Events::new(24);
    assert_eq!(names(e.between(0., 0.5, Some(&a), None)?), ["A", "B"]);
    assert_eq!(names(e.between(0.5, 2., Some(&a), None)?), ["end", "start"]);
    assert!(e.between(2., 2., Some(&a), None)?.is_empty());
    let reverse = e.between(2., -0.1, Some(&a), None)?;
    assert_eq!(names(reverse), ["A", "B", "start", "end"]);
    assert_eq!(reverse.last().unwrap().cycle, -1);
    assert!(reverse.iter().all(|x| x.reverse));
    a.actors[0].speed = -2.;
    a.actors[0].phase_s = 2.;
    let back = e.between(0., 1., Some(&a), None)?;
    assert_eq!(names(back), ["A", "B", "start", "end"]);
    assert_eq!(back[0].at_s, 0.75);
    assert!(back.iter().all(|x| x.reverse));
    let forward = e.between(1., 0., Some(&a), None)?;
    assert_eq!(names(forward), ["A", "B", "end", "start"]);
    assert!(forward.iter().all(|x| !x.reverse));
    a.actors[0].looping = Some(false);
    assert_eq!(
        names(e.between(-1., 1e6, Some(&a), None)?),
        ["end", "A", "B", "start"]
    );
    assert!(e.between(1e6, 1e9, Some(&a), None)?.is_empty());
    Ok(())
}

#[test]
fn entering_a_fade_never_reissues_the_outgoing_contacts() -> Result<()> {
    let mut a = scene("walker", WALKER)?.animations()?;
    let mut m = scene("courier", COURIER)?.meshes()?;
    let mut e = Events::new(8);
    let id = m.actors()[0].id;
    m.crossfade(id, Playback::new("look"), 0.2, 1.)?;
    assert!(e.between(0.2, 0.5, None, Some(&m))?.is_empty());
    m.crossfade(id, Playback::new("stride"), 0.5, 1.)?;
    let current = e.between(-1e7, 1., None, Some(&m))?;
    assert_eq!(names(current), ["foot.left"]);
    assert_eq!(current[0].at_s, 0.8);
    m.crossfade(id, Playback::new(""), 1., 0.)?;
    assert!(e.between(1., 10., None, Some(&m))?.is_empty());
    let id = a.actors[0].id;
    a.crossfade(
        id,
        Playback {
            speed: -1.,
            phase_s: 1.5,
            ..Playback::new("march")
        },
        10.,
        2.,
    )?;
    let hit = e.between(9., 10.5, Some(&a), None)?;
    assert_eq!(names(hit), ["foot.left"]);
    assert_eq!(hit[0].at_s, 10.25);
    assert!(hit[0].reverse);
    a.actors[0].speed = 0.;
    assert!(e.between(10., 1e6, Some(&a), None)?.is_empty());
    a.actors[0].speed = 1.;
    a.actors[0].enabled = false;
    assert!(e.between(10., 1e6, Some(&a), None)?.is_empty());
    Ok(())
}

#[test]
fn malformed_tracks_and_excessive_seeks_do_not_leak_partial_events() -> Result<()> {
    for bad in [
        r#"(t:0.,name:" ")"#,
        r#"(t:-0.1,name:"bad")"#,
        r#"(t:2.01,name:"bad")"#,
        r#"(t:1.,name:"a"),(t:0.9,name:"b")"#,
    ] {
        assert!(with_markers(bad).is_err(), "{bad}");
    }
    for bad in [
        COURIER.replace(r#""stride":"#, r#""missing":"#),
        COURIER.replace("t: 0.90", "t: 8.0"),
    ] {
        assert!(scene("courier", &bad).and_then(|s| s.meshes()).is_err());
    }
    let mut a = scene("walker", WALKER)?.animations()?;
    let mut e = Events::new(1);
    assert!(e.between(0., 1., Some(&a), None).is_err());
    assert!(e.between(0., 1e9, Some(&a), None).is_err());
    assert!(e.between(0., f64::INFINITY, Some(&a), None).is_err());
    a.actors[0].speed = f64::MAX;
    assert!(e.between(0., 1., Some(&a), None).is_err());
    a.actors[0].speed = 1.;
    assert_eq!(names(e.between(0., 0.25, Some(&a), None)?), ["foot.left"]);
    let mut e = Events::new(usize::MAX);
    assert_eq!(names(e.between(0., 0.25, Some(&a), None)?), ["foot.left"]);
    Ok(())
}

#[test]
fn fractional_periods_and_camera_scrubbing_are_partition_independent() -> Result<()> {
    let mut a = with_markers(r#"(t:0.,name:"first"),(t:0.75,name:"middle"),(t:2.,name:"last")"#)?;
    let mut m = scene("courier", COURIER)?.meshes()?;
    let mut e = Events::new(4096);
    let mut cuts: Vec<_> = (-420..=630).map(|t| t as f64 / 60.).collect();
    for speed in [-3.5, -1., 0.1, 1., 7.7] {
        a.actors[0].speed = speed;
        a.actors[0].phase_s = 0.25;
        let courier = m.actors_mut().next().unwrap();
        courier.speed = -speed;
        courier.phase_s = 1.2;
        for _ in 0..2 {
            let all = e
                .between(cuts[0], *cuts.last().unwrap(), Some(&a), Some(&m))?
                .to_vec();
            let mut partitioned = Vec::new();
            for pair in cuts.windows(2) {
                partitioned.extend_from_slice(e.between(pair[0], pair[1], Some(&a), Some(&m))?);
            }
            assert_eq!(all, partitioned);
            cuts.reverse();
        }
    }
    Ok(())
}

#[test]
fn ordering_at_a_shared_instant_is_independent_of_spawn_order() -> Result<()> {
    let mut walker = scene("walker", WALKER)?;
    let first = walker.id("worker").unwrap();
    let (duplicate, copy) = walker.duplicate_branch(first)?;
    walker.apply(duplicate)?;
    let mut a = walker.animations()?;
    let mut events = Events::new(2);
    let before = events.between(0., 0.25, Some(&a), None)?.to_vec();
    assert_eq!(before[0].actor, first.min(copy));
    assert_eq!(before[1].actor, first.max(copy));
    a.actors.reverse();
    assert_eq!(events.between(0., 0.25, Some(&a), None)?, before);
    Ok(())
}

#[test]
#[ignore = "CPU timing, use release mode"]
fn measure_crowd_contacts() -> Result<()> {
    let mut courier = scene("courier", COURIER)?;
    let id = courier.id("courier").unwrap();
    for _ in 1..1024 {
        let (change, _) = courier.duplicate_branch(id)?;
        courier.apply(change)?;
    }
    let mut m = courier.meshes()?;
    let mut events = Events::new(2048);
    for sync in [false, true] {
        for (idx, actor) in m.actors_mut().enumerate() {
            actor.phase_s = if sync { 0. } else { idx as f64 * 1.2 / 1024. };
        }
        let mut times = Vec::with_capacity(3000);
        let mut total = 0usize;
        for n in 1..=3300 {
            let start = std::time::Instant::now();
            total += std::hint::black_box(events.for_tick(
                voxel_scene::game::FixedTick {
                    number: n,
                    dt: 1. / 60.,
                },
                None,
                Some(&m),
            )?)
            .len();
            if n > 300 {
                times.push(start.elapsed().as_nanos());
            }
        }
        times.sort_unstable();
        eprintln!("1024 skinned actors synchronized={sync} contacts={total} median {} ns p99 {} ns max {} ns",times[1500],times[2970],times[2999]);
        assert!(total > 92_000 && total < 96_000);
    }
    Ok(())
}
