use anyhow::Result;
use glam::{DVec3, Quat};
use std::{path::Path, sync::Arc};
use voxel_audio::{Cue, Listener, Mixer, OneShot};
use voxel_scene::{
    animation::Events, audio::MarkerSounds, Layer, Overrides, Project, Registry, Scene, Stack,
};

fn open() -> Result<Scene> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    Scene::read(
        &project.scene("footsteps"),
        &Registry::core(),
        &Overrides::default(),
    )
}

#[test]
fn contacts_follow_runtime_roots_and_duplicated_entities() -> Result<()> {
    let mut scene = open()?;
    let id = scene.id("courier").unwrap();
    let mut actors = scene.meshes()?;
    let mut cues = MarkerSounds::new(48);
    cues.sync(scene.audio());
    assert!(!cues.is_empty());
    let shots = cues.between(0., 1., None, Some(&actors))?;
    assert_eq!(shots.len(), 2);
    for (i, (name, delay)) in [("boot.left", 14400), ("boot.right", 43200)]
        .iter()
        .enumerate()
    {
        assert_eq!(shots[i].id, scene.id(name).unwrap().0);
        assert_eq!(shots[i].delay_frames, *delay);
    }
    let mut tick = Events::new(8);
    let events = tick.between(0., 1., None, Some(&actors))?;
    assert_eq!(
        events
            .iter()
            .flat_map(|event| cues.shots(event))
            .map(|shot| shot.id)
            .collect::<Vec<_>>(),
        [
            scene.id("boot.left").unwrap().0,
            scene.id("boot.right").unwrap().0
        ]
    );
    let actor = actors.actors_mut().next().unwrap();
    actor.root.at = [2_000_000., 1.25, -2_000_000.];
    actor.root.rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    actor.root.scale = 2.;
    let origin = DVec3::from(actor.root.at);
    let moved = cues.between(0., 1., None, Some(&actors))?;
    assert!((moved[0].at.unwrap() - origin - DVec3::new(-0.24, 0.06, -0.20)).length() < 1e-6);
    assert!((moved[1].at.unwrap() - origin - DVec3::new(0.24, 0.06, -0.20)).length() < 1e-6);

    let (duplicate, copy) = scene.duplicate_branch(id)?;
    let undo = scene.apply(duplicate)?;
    assert!(actors.try_sync_instances(&scene)?);
    cues.sync(scene.audio());
    assert_eq!(scene.audio().len(), 4);
    assert_eq!(
        scene
            .audio()
            .iter()
            .filter(|s| matches!(&s.cue,Some(Cue::Named{owner,..}) if *owner==copy.0))
            .count(),
        2
    );
    let shots = cues.between(0., 1., None, Some(&actors))?;
    assert_eq!(shots.len(), 4);
    assert_ne!(shots[0].id, shots[1].id);
    scene.apply(undo)?;
    cues.sync(scene.audio());
    assert!(actors.try_sync_instances(&scene)?);
    assert_eq!(cues.between(0., 1., None, Some(&actors))?.len(), 2);
    Ok(())
}

#[test]
fn different_output_blocks_produce_identical_footsteps() -> Result<()> {
    let scene = open()?;
    let actors = scene.meshes()?;
    let mut cues = MarkerSounds::new(16);
    cues.sync(scene.audio());
    let listener = Listener {
        at: DVec3::new(32.1, 8.03, 32.),
        right: DVec3::Z,
    };
    let mut render = |n| -> Result<Vec<[f32; 2]>> {
        let mut mixer = Mixer::default();
        mixer.sync(scene.audio())?;
        assert!(!mixer.playing());
        let mut out = vec![[0.; 2]; 96_000];
        for (i, block) in out.chunks_mut(n).enumerate() {
            let start = i * n;
            let seconds = |s| s as f64 / 48000.;
            for &shot in cues.between(
                seconds(start),
                seconds(start + block.len()),
                None,
                Some(&actors),
            )? {
                assert!(mixer.play_one_shot(shot));
            }
            mixer.render(listener, block);
        }
        Ok(out)
    };
    let expected = render(96_000)?;
    for n in [137, 480, 1024, 14400] {
        assert_eq!(render(n)?, expected);
    }
    let silent = |a, b| expected[a..b].iter().all(|v| *v == [0., 0.]);
    assert!(silent(0, 14400) && silent(24000, 43200) && silent(52800, 72000));
    let audible = |start: usize, side: usize| {
        expected[start..start + 9600]
            .iter()
            .map(|p| p[side].abs())
            .sum::<f32>()
    };
    assert!(audible(14400, 0) > 50. && audible(14400, 1) < 0.1);
    assert!(audible(43200, 1) > 50. && audible(43200, 0) < 0.1);
    Ok(())
}

fn layer(variant: &str) -> Result<Scene> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let reg = Registry::core();
    let over = Overrides::default();
    let text = format!(
        r#"(
        format:1,name:"sound",role:Scene,
        layers:[File("../walker/walker.scene.ron")],
        defs:{{"sound":{{"note":(file:"left.wav")}}}},
        entities:[(id:"test",parent:Some("{variant}"),parts:{{
            "AudioEmitter":(sound:"note",playback:OnMarker("foot.left")),
        }})],
    )"#
    );
    let l = Layer::parse(&project.scene("footsteps"), &text)?;
    Scene::of(Stack::open_layer(l, &reg, &over)?, &reg, &over)
}

#[test]
fn voxel_marker_resolves_parent_and_unrelated_emitters_are_silent() -> Result<()> {
    let scene = layer("worker")?;
    let a = scene.animations()?;
    let mut c = MarkerSounds::new(8);
    c.sync(scene.audio());
    let shots = c.between(0., 2., Some(&a), None)?;
    let id = scene.id("test").unwrap().0;
    assert_eq!(shots.iter().map(|s| s.id).collect::<Vec<_>>(), [id, id]);
    assert_eq!(shots[0].delay_frames, 12000);
    assert_eq!(shots[1].delay_frames, 60000);
    let mut manual = scene.audio()[0].clone();
    manual.cue = Some(Cue::Manual);
    let sources: Arc<[_]> = vec![manual].into();
    c.sync(&sources);
    assert!(c.is_empty());
    assert!(c.between(0., 2., Some(&a), None)?.is_empty());
    let mut mixer = Mixer::default();
    mixer.sync(&sources)?;
    assert!(!mixer.playing());
    assert!(mixer.play_one_shot(OneShot::new(id)));
    assert!(mixer.playing());
    let err = layer("view")
        .err()
        .expect("an unrelated parent cannot own a marker");
    assert!(format!("{err:#}").contains("OnMarker"), "{err:#}");
    Ok(())
}
