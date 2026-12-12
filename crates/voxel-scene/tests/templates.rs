//! Linked templates exercise the same scene, ECS and picking APIs as authored rows.
use anyhow::Result;
use std::{fs, path::PathBuf};
use voxel_scene::{
    effects::Light,
    file::raw,
    kinds::{Placed, Transform},
    mirror::Joint,
    Change, IdText, Overrides, Record, Registry, ReparentMode, Scene, Target,
};

const SCENE: &str = include_str!("../../../assets/scenes/waystation/waystation.scene.ron");
const LAMP: &str = include_str!("../../../assets/scenes/waystation/lantern.layer.ron");
const GATE: &str = include_str!("../../../assets/scenes/waystation/arch.layer.ron");
const BLUE: &str = include_str!("../../../assets/scenes/waystation/blue.layer.ron");
struct Fixture(PathBuf);
impl Fixture {
    fn new(test: &str) -> Result<Self> {
        let dir =
            std::env::temp_dir().join(format!("longvoxel-template-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        for (file, text) in [
            ("scene.ron", SCENE),
            ("arch.layer.ron", GATE),
            ("lantern.layer.ron", LAMP),
            ("blue.layer.ron", BLUE),
        ] {
            fs::write(dir.join(file), text)?;
        }
        Ok(Self(dir))
    }
    fn open(&self) -> Result<Scene> {
        Scene::read(
            &self.0.join("scene.ron"),
            &Registry::core(),
            &Overrides::default(),
        )
    }
    fn text(&self) -> Result<String> {
        Ok(fs::read_to_string(self.0.join("scene.ron"))?)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn set(name: &str, kind: &str, field: &str, value: &str) -> Change {
    Change::Set {
        target: Target::Entity(IdText(name.to_owned())),
        kind: kind.into(),
        field: field.into(),
        value: Some(raw(value).unwrap()),
    }
}
fn at(s: &Scene, name: &str) -> [f64; 3] {
    s.stage().placed(s.stage().row(name).unwrap()).at
}
fn lamp(s: &Scene, name: &str) -> Light {
    s.typed::<Light>(s.id(name).unwrap()).unwrap().clone()
}

#[test]
fn variants_nested_instances_picking_sparse_edit_undo_and_reopen() -> Result<()> {
    let f = Fixture::new("lanterns")?;
    let mut s = f.open()?;
    assert!(s.notes().is_empty(), "{:?}", s.notes());
    assert_eq!(s.template_entities("gate")?.len(), 13);
    assert_eq!(s.stage().entities().len(), 5 + 3 * 13);
    assert_eq!(s.local_lights().1.len(), 3);
    let member = "first/lamp/light";
    let id = s.id(member).unwrap();
    let row = s.stage().row(member).unwrap();
    let origin = s.stage().template_member(row).unwrap();
    assert_eq!(origin.instance.0, "first");
    assert_eq!(origin.local.0, "lamp/light");
    assert_eq!(s.stage().defined_in(row).0, f.0.join("lantern.layer.ron"));
    assert_eq!(lamp(&s, member).intensity, 17.);
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 13.);
    assert_eq!(lamp(&s, "second/lamp/light").color, [0.15, 0.55, 1.0]);
    assert_eq!(
        s.typed::<Placed>(s.id("second/lamp/glass").unwrap())
            .unwrap()
            .model,
        "azure"
    );
    let before = at(&s, member);
    assert!((before[0] - 25.2).abs() < 1e-8 && (before[1] - 11.245).abs() < 1e-8);
    let hit = |s: &Scene| {
        s.pick_world([23., 9.5, 30.], [1., 0., 0.], 4.)
            .map(|h| h.and_then(|(_, p)| p).map(|p| p.id))
    };
    assert_eq!(hit(&s)?, s.id("first/west"));
    let back = s.apply(set("first", "Transform", "at", "(26.,8.,33.)"))?;
    assert_eq!(at(&s, member)[2], before[2] + 1.);
    assert_eq!(hit(&s)?, None);
    s.apply(back)?;
    assert_eq!(hit(&s)?, s.id("first/west"));
    let undo = s.apply(set(member, "Light", "radius_m", "7.0"))?;
    assert_eq!(lamp(&s, member).radius_m, 7.);
    let redo = s.apply(undo)?;
    assert_eq!(lamp(&s, member).radius_m, 5.);
    s.apply(redo)?;
    let undo = s.apply(set(
        "first/lamp/glass",
        "Transform",
        "at",
        "(-0.125,-0.81,0)",
    ))?;
    assert_eq!(at(&s, member)[0], before[0] - 0.125);
    s.apply(undo)?;
    s.save()?;
    let text = f.text()?;
    assert!(text.contains(r#"from: "gate""#));
    assert!(text.contains(r#""first/lamp/light":"#));
    assert!(!text.contains(r#"id: "first/lamp/light""#));
    assert!(!text.contains("first/lamp/glass"));
    assert_eq!(fs::read_to_string(f.0.join("lantern.layer.ron"))?, LAMP);
    let reopened = f.open()?;
    assert_eq!(reopened.id(member), Some(id));
    assert_eq!(lamp(&reopened, member).radius_m, 7.);
    assert_eq!(at(&reopened, member), before);
    assert_eq!(hit(&reopened)?, reopened.id("first/west"));
    Ok(())
}

#[test]
fn duplicate_keeps_links_reloads_atomically_and_releases_derived_rows() -> Result<()> {
    let f = Fixture::new("copy")?;
    let mut s = f.open()?;
    let original = s.id("first").unwrap();
    let n = s.stage().entities().len();
    // An explicitly authored value remains an override after a future source edit.
    s.apply(set("first/lamp/light", "Light", "radius_m", "5.0"))?;
    let (change, copy) = s.duplicate_branch(original)?;
    let undo = s.apply(change)?;
    let label = s.id_text(copy).unwrap().0.clone();
    let child = format!("{label}/lamp/light");
    let id = s.id(&child).unwrap();
    assert!(!id.session());
    assert_eq!(s.stage().entities().len(), n + 14);
    assert_eq!(lamp(&s, &child).intensity, 17.);
    assert_eq!(s.stage().entity(&child).unwrap().name, "Entrance");
    let redo = s.apply(undo)?;
    assert_eq!(s.stage().entities().len(), n);
    assert_eq!(s.id(&child), None);
    s.apply(redo)?;
    assert_eq!(s.id(&child), Some(id));
    s.save()?;
    let mut s = f.open()?;
    assert_eq!(s.id(&child), Some(id));
    assert_eq!(s.local_lights().1.len(), 4);
    let file = f.0.join("lantern.layer.ron");
    fs::write(
        &file,
        LAMP.replace("radius_m: 5.0", "radius_m: 9.0")
            .replace("1.0, 0.48", "0.7, 0.48"),
    )?;
    s.reload_templates()?;
    assert_eq!(lamp(&s, "second/lamp/light").radius_m, 9.);
    assert_eq!(lamp(&s, &child).radius_m, 5.);
    assert_eq!(lamp(&s, &child).color[0], 0.7);
    assert_eq!(s.id(&child), Some(id));
    let before = s.stage().clone();
    fs::write(&file, "invalid")?;
    assert!(s.reload_templates().is_err());
    assert_eq!(s.stage(), &before);
    let remove = s.delete_branch(copy)?;
    let undo = s.apply(remove)?;
    assert!(s.id(&child).is_none());
    assert_eq!(s.stage().entities().len(), n);
    assert!(s.notes().is_empty(), "{:?}", s.notes());
    s.apply(undo)?;
    assert_eq!(s.id(&child), Some(id));
    let undo = s.apply(s.delete_branch(id)?)?;
    assert_eq!(s.local_lights().1.len(), 3);
    s.apply(undo)?;
    assert_eq!(s.local_lights().1.len(), 4);
    Ok(())
}

#[test]
fn local_references_and_external_parentage_survive_a_nested_copy() -> Result<()> {
    let f = Fixture::new("links")?;
    let with_joint=LAMP.replace("entities: [",r#"entities: [
        (id:"joint",off:true,parts:{"Joint":(a:"cap",b:Some("glass"),kind:Spring(length:1., stiffness:1., damping:2.))}),"#);
    fs::write(f.0.join("lantern.layer.ron"), with_joint)?;
    let mut s = f.open()?;
    let joint = |s: &Scene, root: &str| -> Result<Joint> {
        Ok(s.stage()
            .part::<Joint>(s.stage().entity(&format!("{root}/joint")).unwrap())?
            .unwrap())
    };
    for root in ["first/lamp", "second/lamp", "third/lamp"] {
        let j = joint(&s, root)?;
        assert_eq!(j.a.0, format!("{root}/cap"));
        assert_eq!(j.b.unwrap().0, format!("{root}/glass"));
    }
    let instance = s.id("second/lamp").unwrap();
    let (change, copy) = s.duplicate_branch(instance)?;
    let undo = s.apply(change)?;
    let root = s.id_text(copy).unwrap().0.clone();
    assert_eq!(joint(&s, &root)?.a.0, format!("{root}/cap"));
    assert_eq!(
        s.stage().entity(&root).unwrap().parent.as_ref().unwrap().0,
        "second/beam"
    );
    assert_eq!(
        s.stage().entity(&root).unwrap().from.as_deref(),
        Some("lantern")
    );
    assert_eq!(lamp(&s, &format!("{root}/light")).color, [0.15, 0.55, 1.0]);
    s.apply(undo)?;
    let a = s.id("first/lamp/light").unwrap();
    let b = s.id("first/west").unwrap();
    let prev = at(&s, "first/lamp/light");
    let change = s.reparent_branch(a, Some(b), ReparentMode::KeepWorld)?;
    let undo = s.apply(change)?;
    assert_eq!(at(&s, "first/lamp/light"), prev);
    let (dup, copy) = s.duplicate_branch(s.id("first").unwrap())?;
    let remove = s.apply(dup)?;
    let parent = s.id_text(copy).unwrap().0.clone();
    assert_eq!(
        s.stage()
            .entity(&format!("{parent}/lamp/light"))
            .unwrap()
            .parent
            .as_ref()
            .unwrap()
            .0,
        format!("{parent}/west")
    );
    s.apply(remove)?;
    s.apply(undo)?;
    assert_eq!(at(&s, "first/lamp/light"), prev);
    Ok(())
}

#[test]
fn instance_creation_mixing_authored_siblings_and_play_stop() -> Result<()> {
    let f = Fixture::new("play")?;
    let mut s = f.open()?;
    let before = s.stage().clone();
    let (add, id) = s.instantiate(
        "gate",
        s.id("second"),
        Transform {
            at: [-2_000_000.125, 0., 2_000_000.125],
            ..Default::default()
        },
    )?;
    let undo = s.apply(add)?;
    let instance = s.id_text(id).unwrap().0.clone();
    let member = format!("{instance}/lamp/light");
    let pos = at(&s, &member);
    assert!((pos[0] - (-2_000_000.125 + 32. - 0.8)).abs() < 1e-8);
    assert_eq!(pos[2], 2_000_000.125 + 32.);
    let extra = s.apply(Change::Add(
        Record::new("other", "Other").with(&Transform::default())?,
    ))?;
    let restore = s.apply(set(&member, "Light", "intensity", "12.0"))?;
    assert_eq!(lamp(&s, &member).intensity, 12.);
    s.apply(restore)?;
    s.apply(extra)?;
    s.apply(undo)?;
    assert_eq!(s.stage(), &before);
    s.play()?;
    let entity = s.spawn(Record::new("placeholder", "gate").instance_of("gate"))?;
    let path = format!("{}/lamp/glass", s.id_text(entity).unwrap());
    assert!(s.id(&path).unwrap().session());
    s.despawn(entity)?;
    assert_eq!(s.id(&path), None);
    let _ = s.spawn(Record::new("placeholder", "gate").instance_of("gate"))?;
    s.stop()?;
    assert_eq!(s.stage(), &before);
    Ok(())
}

#[test]
fn cycles_duplicate_ids_invalid_links_and_failed_overrides_are_atomic() -> Result<()> {
    let f = Fixture::new("failures")?;
    let mut s = f.open()?;
    let before = s.stage().clone();
    assert!(s
        .apply(Change::Add(Record::new("first/beam", "Clash")))
        .is_err());
    assert!(s
        .apply(Change::Add(
            Record::new("bad", "Bad").instance_of("missing")
        ))
        .is_err());
    let mut over = voxel_scene::Table::<voxel_scene::OverRec>::default();
    over.entry("missing").off = Some(true);
    assert!(s
        .apply(Change::AddInstance {
            record: Record::new("test", "Bad").instance_of("gate"),
            over
        })
        .is_err());
    // A shared string prefix does not let one instance override another.
    let mut over = voxel_scene::Table::<voxel_scene::OverRec>::default();
    over.entry("extra/glass").off = Some(true);
    assert!(s
        .apply(Change::Group(vec![
            Change::AddInstance {
                record: Record::new("test", "Bad").instance_of("gate"),
                over,
            },
            Change::Add(Record::new("test/extra", "Extra").instance_of("lantern")),
        ]))
        .is_err());
    assert_eq!(s.stage(), &before);
    assert!(s.save()?.is_empty());
    fs::write(
        f.0.join("lantern.layer.ron"),
        LAMP.replace("entities: [", r#"entities:[(id:"y",from:"gate"),"#),
    )?;
    let e = format!("{:#}", s.reload_templates().unwrap_err());
    assert!(e.contains("template cycle"), "{e}");
    fs::write(
        f.0.join("lantern.layer.ron"),
        LAMP.replace(
            "entities: [",
            r#"layers:[File("lantern.layer.ron")],entities:["#,
        ),
    )?;
    let e = format!("{:#}", s.reload_templates().unwrap_err());
    assert!(e.contains("layer cycle"), "{e}");
    fs::write(f.0.join("lantern.layer.ron"), LAMP.replace("glass", "gone"))?;
    let e = format!("{:#}", s.reload_templates().unwrap_err());
    assert!(e.contains("lamp/glass"), "{e}");
    assert_eq!(s.stage(), &before);
    Ok(())
}

#[test]
fn a_distant_place_defers_member_overrides_without_reading_the_template() -> Result<()> {
    let f = Fixture::new("places")?;
    let scene = SCENE
        .replace(
            "role: Scene,",
            r#"role: Scene, layers:[File("station.layer.ron")],"#,
        )
        .replace(
            r#""lantern": (file:"#,
            r#""station": (file:"remote.layer.ron"), "lantern": (file:"#,
        )
        .replace(
            "over: (entities: {",
            r#"over: (entities: {
            "remote/lamp/light": (parts:{"Light":(intensity:27.0)}),"#,
        );
    fs::write(f.0.join("scene.ron"), scene)?;
    fs::write(
        f.0.join("station.layer.ron"),
        r#"(
        format:1, name:"station",role:Layer,
        region:Some(((-2000010.,0.,1999990.),(-1999990.,32.,2000010.))),
        entities:[(id:"remote",from:"station",parts:{"Transform":(at:(-2000000.,8.,2000000.))})],
    )"#,
    )?;
    // No template file yet. The place index must be sufficient to
    // distinguish a deferred member override from a dangling ID.
    for _ in 0..2 {
        let mut s = f.open()?;
        assert_eq!(s.stage().waiting.len(), 1);
        assert!(s.notes().iter().all(|n| !n.0.contains("dropped")));
        assert!(s.set_resident("station", true).is_err());
        assert!(s.id("remote").is_none());
        assert!(!s.places()[0].resident);
    }
    fs::write(f.0.join("remote.layer.ron"), GATE)?;
    let mut s = f.open()?;
    let name = "remote/lamp/light";
    let current = s.asset_index()?;
    assert_eq!(current.deferred_places.len(), 1);
    assert!(!current
        .affected_by("template", "station")
        .entities
        .contains(&IdText("remote".into())));
    let all = voxel_scene::assets::AssetIndex::read(&f.0.join("scene.ron"), &Registry::core())?;
    assert!(all.deferred_places.is_empty());
    assert!(all
        .affected_by_file(&f.0.join("remote.layer.ron"))
        .entities
        .contains(&IdText("remote".into())));
    assert!(s.id(name).is_none());
    s.set_resident("station", true)?;
    assert!(s.stage().waiting.is_empty());
    let id = s.id(name).unwrap();
    assert_eq!(lamp(&s, name).intensity, 27.);
    let pos = at(&s, name);
    assert!((pos[0] + 2000000.8).abs() < 1e-8 && pos[2] == 2_000_000.);
    s.apply(set(name, "Light", "intensity", "31.0"))?;
    s.save()?;
    s.set_resident("station", false)?;
    assert_eq!(s.stage().waiting.len(), 1);
    assert!(s.id(name).is_none());
    let mut s = f.open()?;
    s.set_resident("station", true)?;
    assert_eq!(s.id(name), Some(id));
    assert_eq!(lamp(&s, name).intensity, 31.);
    assert_eq!(at(&s, name), pos);
    Ok(())
}

#[test]
#[ignore = "CPU timing, 100,000 authored roots"]
fn time_instance_history_in_a_large_scene() -> Result<()> {
    use std::fmt::Write;
    use std::time::Instant;
    let f = Fixture::new("timing")?;
    let n = std::env::var("LV_TEMPLATE_ROOTS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(100_000usize);
    let rounds = std::env::var("LV_TEMPLATE_ROUNDS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(120)
        .max(1);
    let mut rows = String::new();
    let mut over = String::new();
    let linked = std::env::var_os("LV_TEMPLATE_LINKED").is_some();
    for i in 0..n {
        if linked {
            writeln!(
                rows,
                r#"(id:"p{i}", from:"gate", parts:{{"Transform":(at:({}.,8.,31.))}}),"#,
                i * 8 + 80
            )?;
            writeln!(over, r#""p{i}/lamp/light": (name: Some("L{i}")),"#)?;
            continue;
        }
        writeln!(
            rows,
            r#"(id:"p{i}", parts:{{"Transform":(at:({i}., 8., 31.))}}),"#
        )?;
    }
    let scene = SCENE
        .replacen("entities: [", &format!("entities: [{rows}"), 1)
        .replacen(
            "over: (entities: {",
            &format!("over: (entities: {{{over}"),
            1,
        );
    fs::write(f.0.join("scene.ron"), scene)?;
    let mut s = f.open()?;
    s.voxels()?;
    let first = s.id("first").unwrap();
    let baseline = s.stage().entities().len();
    eprintln!(
        "Scene has {baseline} entities, {} lights",
        s.local_lights().1.len()
    );
    let middle = if linked {
        Some(s.id(&format!("p{}", n / 2)).unwrap())
    } else {
        None
    };
    let mut samples: [Vec<f64>; 6] = Default::default();
    for i in 0..rounds + 2 {
        let t = Instant::now();
        let (change, id) = s.duplicate_branch(first)?;
        let copy = t.elapsed();
        let t = Instant::now();
        let undo = s.apply(change)?;
        let add = t.elapsed();
        let name = s.id_text(id).unwrap().0.clone();
        let movement = set(&name, "Transform", "at", "(29.25,8.,32.)");
        let t = Instant::now();
        let back = s.apply(movement)?;
        s.apply(back)?;
        let motion = t.elapsed();
        let t = Instant::now();
        s.apply(undo)?;
        let remove = t.elapsed();
        assert!(s.id(&name).is_none());
        assert_eq!(s.stage().entities().len(), baseline);
        assert_eq!(s.local_lights().1.len(), if linked { n + 3 } else { 3 });
        let (delete, restore) = if let Some(root) = middle {
            let t = Instant::now();
            let undo = s.apply(s.delete_branch(root)?)?;
            let delete = t.elapsed();
            let t = Instant::now();
            s.apply(undo)?;
            (delete, t.elapsed())
        } else {
            Default::default()
        };
        if i >= 2 {
            for (times, value) in samples
                .iter_mut()
                .zip([copy, add, motion, remove, delete, restore])
            {
                times.push(value.as_secs_f64() * 1000.);
            }
        }
    }
    for (times, name) in samples
        .iter_mut()
        .zip([
            "plan",
            "copy",
            "move pair",
            "undo copy",
            "middle delete",
            "middle restore",
        ])
        .take(if linked { 6 } else { 4 })
    {
        times.sort_by(f64::total_cmp);
        eprintln!(
            "{n} other roots, {rounds} samples, {name} median/p99 {:.4}/{:.4} ms",
            times[rounds / 2],
            times[99 * rounds / 100]
        );
    }
    Ok(())
}

fn check_composition(s: &Scene) -> Result<()> {
    let expected = s.stack().compose(s.registry())?;
    assert_eq!(s.stage(), &expected);
    let mut lights = Vec::new();
    for (row, r) in expected.entities().iter().enumerate() {
        let id = r.id.id()?;
        let e = s.world().by_id(id).unwrap();
        assert_eq!(
            *s.world().get::<voxel_scene::WorldTransform>(e).unwrap(),
            expected.placed(row)
        );
        assert_eq!(
            s.world().get::<voxel_scene::Off>(e).is_none(),
            expected.in_use(row)
        );
        let parent = s
            .world()
            .get::<voxel_scene::Parent>(e)
            .map(|p| *s.world().get::<voxel_scene::Id>(p.0).unwrap());
        assert_eq!(parent, r.parent.as_ref().map(|p| p.id().unwrap()));
        if let Some(lamp) = expected.part::<Light>(r)? {
            assert_eq!(s.typed::<Light>(id).unwrap().intensity, lamp.intensity);
            if expected.in_use(row) {
                lights.push((expected.placed(row).at, lamp.intensity));
            }
        }
    }
    assert_eq!(s.local_lights().1.len(), lights.len());
    for (lamp, (pos, _)) in s.local_lights().1.iter().zip(lights) {
        assert_eq!(lamp.position, pos);
    }
    Ok(())
}

#[test]
fn scattered_instances_and_overrides_restore_in_order_and_keep_unrelated_handles() -> Result<()> {
    let f = Fixture::new("scattered")?;
    let mut s = f.open()?;
    s.voxels()?;
    let untouched = s.id("second/lamp/light").unwrap();
    let handle = s.world().by_id(untouched).unwrap();
    // Three owners have member overrides interleaved in the target file.
    s.apply(set("third/lamp/light", "Light", "intensity", "19.0"))?;
    s.apply(set("second/lamp/light", "Light", "intensity", "18.0"))?;
    s.apply(set(
        "first/lamp/glass",
        "Transform",
        "at",
        "(-0.125,-0.81,0)",
    ))?;
    s.apply(s.reparent_branch(
        s.id("third/lamp/light").unwrap(),
        s.id("second/beam"),
        ReparentMode::KeepWorld,
    )?)?;
    check_composition(&s)?;
    let initial = s.stack().layers().to_vec();
    let stage = s.stage().clone();
    let remove = Change::Group(
        ["third", "first"]
            .map(|r| Change::Remove(IdText(r.into())))
            .to_vec(),
    );
    let back = s.apply(remove)?;
    check_composition(&s)?;
    assert!(s.id("third/lamp/light").is_none());
    assert_eq!(s.local_lights().1.len(), 1);
    assert_eq!(s.world().by_id(untouched), Some(handle));
    let redo = s.apply(back)?;
    check_composition(&s)?;
    assert_eq!(s.stack().layers(), initial);
    assert_eq!(s.stage(), &stage);
    let undo = s.apply(redo)?;
    check_composition(&s)?;
    s.apply(undo)?;
    assert_eq!(s.world().by_id(untouched), Some(handle));
    assert_eq!(s.stack().layers(), initial);
    let off = s.apply(s.delete_branch(s.id("first/lamp").unwrap())?)?;
    check_composition(&s)?;
    assert_eq!(s.local_lights().1.len(), 2);
    s.apply(off)?;
    assert_eq!(s.stage(), &stage);
    let (change, id) = s.duplicate_branch(s.id("third/lamp").unwrap())?;
    let undo = s.apply(change)?;
    let path = format!("{}/light", s.id_text(id).unwrap());
    assert_eq!(
        s.stage().entity(&path).unwrap().parent,
        Some(IdText("second/beam".into()))
    );
    assert_eq!(lamp(&s, &path).intensity, 19.);
    check_composition(&s)?;
    s.apply(undo)?;
    assert_eq!(s.stage(), &stage);
    Ok(())
}

#[test]
fn insertion_before_a_later_layer_and_mixed_history_match_fresh_composition() -> Result<()> {
    let f = Fixture::new("multi")?;
    fs::write(
        f.0.join("under.ron"),
        r#"(format:1,name:"under",role:Layer,
        entities:[(id:"local",from:"gate"),(id:"sibling")])"#,
    )?;
    fs::write(
        f.0.join("scene.ron"),
        SCENE.replace("role: Scene,", "role: Scene, layers:[File(\"under.ron\")],"),
    )?;
    let mut s = f.open()?;
    s.set_target(
        s.stack()
            .layers()
            .iter()
            .position(|l| l.name == "under")
            .unwrap(),
    )?;
    let mut child = Record::new("late", "late");
    child.parent = Some(IdText("new/lamp/glass".into()));
    let mut over = voxel_scene::Table::<voxel_scene::OverRec>::default();
    over.entry("lamp/light").name = Some("hello".into());
    let before = s.stage().clone();
    let undo = s.apply(Change::Group(vec![
        Change::Add(child),
        Change::AddInstance {
            record: Record::new("new", "New").instance_of("blue-gate"),
            over,
        },
        Change::Add(Record::new("extra", "extra").instance_of("lantern")),
    ]))?;
    check_composition(&s)?;
    assert_eq!(s.stage().entity("new/lamp/light").unwrap().name, "hello");
    let added = s.stage().clone();
    let redo = s.apply(undo)?;
    assert_eq!(s.stage(), &before);
    s.apply(redo)?;
    assert_eq!(s.stage(), &added);
    let back = s.apply(s.delete_branch(s.id("new").unwrap())?)?;
    assert!(s.id("late").is_none());
    check_composition(&s)?;
    s.apply(back)?;
    assert_eq!(s.stage(), &added);
    check_composition(&s)?;
    s.save()?;
    let reopened = f.open()?;
    assert_eq!(reopened.id("late"), s.id("late"));
    assert_eq!(at(&reopened, "late"), at(&s, "late"));
    Ok(())
}

#[test]
fn asset_queries_follow_nested_sources_variants_and_live_changes() -> Result<()> {
    use voxel_scene::assets::{Asset, FileRole};
    let f = Fixture::new("sources")?;
    let mut s = f.open()?;
    let index = s.asset_index()?;
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    assert!(index.missing().next().is_none());
    let variants = index.affected_by_file(&f.0.join("blue.layer.ron"));
    assert_eq!(
        variants.definitions,
        [Asset::new("template", "blue-gate")].into()
    );
    assert_eq!(variants.entities, [IdText("second".into())].into());
    let gates = index.affected_by_file(&f.0.join("arch.layer.ron"));
    assert_eq!(
        gates.entities,
        ["first", "second", "third"]
            .map(|s| IdText(s.into()))
            .into()
    );
    let lamp = index.affected_by_file(&f.0.join("lantern.layer.ron"));
    assert_eq!(lamp.definitions.len(), 3);
    for name in ["first", "second", "third"] {
        assert!(lamp.entities.contains(&IdText(name.into())));
        assert!(lamp.entities.contains(&IdText(format!("{name}/lamp"))));
    }
    let used = index.affected_by("model", "azure");
    assert!(used.entities.contains(&IdText("second/lamp/glass".into())));
    assert!(!used.entities.contains(&IdText("third/lamp/glass".into())));
    s.apply(set("third/lamp/glass", "Placed", "model", "\"azure\""))?;
    let new = s.asset_index()?;
    assert!(new
        .affected_by("model", "azure")
        .entities
        .contains(&IdText("third/lamp/glass".into())));
    fs::rename(f.0.join("blue.layer.ron"), f.0.join("renamed.ron"))?;
    let missing: Vec<_> = new.missing().collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].1.role, FileRole::Template);
    Ok(())
}

#[test]
fn reset_one_member_then_the_instance_restores_source_and_full_undo() -> Result<()> {
    let f = Fixture::new("reset")?;
    let mut s = f.open()?;
    let first = s.id("first").unwrap();
    let member = "first/lamp/light";
    let light = s.id(member).unwrap();
    let glass = "first/lamp/glass";
    let west = s.id("first/west");
    let start = at(&s, member);
    s.apply(s.reparent_branch(light, west, ReparentMode::KeepLocal)?)?;
    s.apply(set(glass, "Placed", "model", r#""azure""#))?;
    s.apply(Change::SetOff {
        target: Target::Entity(IdText("first/lamp/cap".into())),
        off: true,
    })?;
    s.apply(Change::SetPart {
        target: Target::Entity(IdText("first/lamp/hook".into())),
        kind: "Placed".into(),
        fields: None,
    })?;
    s.apply(set("first", "Transform", "at", "(27,8,32)"))?;
    let before = s.stage().clone();
    let layered = s.stack().layers().to_vec();
    let undo_one = s.apply(s.reset_template_overrides(light)?)?;
    assert_eq!(lamp(&s, member).intensity, 13.);
    assert_eq!(at(&s, member)[0], start[0] + 1.);
    assert_eq!(s.stage().entity(member).unwrap().name, "");
    assert!(s.reset_template_overrides(light).is_err());
    assert_eq!(
        s.typed::<Placed>(s.id(glass).unwrap()).unwrap().model,
        "azure"
    );
    let undo = s.apply(s.reset_template_overrides(first)?)?;
    assert!(s.reset_template_overrides(first).is_err());
    assert!(s.reset_template_overrides(s.id("sun").unwrap()).is_err());
    assert_eq!(
        s.typed::<Placed>(s.id(glass).unwrap()).unwrap().model,
        "amber"
    );
    assert!(s
        .stage()
        .entity("first/lamp/hook")
        .unwrap()
        .parts
        .get("Placed")
        .is_some());
    assert!(!s.stage().entity("first/lamp/cap").unwrap().off);
    check_composition(&s)?;
    let redo = s.apply(undo)?;
    let redo_one = s.apply(undo_one)?;
    assert_eq!(s.stage(), &before);
    assert_eq!(s.stack().layers(), layered);
    s.apply(redo_one)?;
    s.apply(redo)?;
    s.save()?;
    assert_eq!(lamp(&f.open()?, member).intensity, 13.);
    assert!(!f.text()?.contains("first/lamp/"));
    Ok(())
}

#[test]
fn unpack_keeps_ids_external_parents_and_selection_through_save_and_history() -> Result<()> {
    let f = Fixture::new("unpack")?;
    let mut s = f.open()?;
    let first = s.id("first").unwrap();
    let member = "first/lamp/light";
    let light = s.id(member).unwrap();
    let parent = s.id("second/west");
    s.apply(s.reparent_branch(light, parent, ReparentMode::KeepWorld)?)?;
    let mut attached = Record::new("attachment", "Unrelated");
    attached.parent = Some(IdText(member.into()));
    s.apply(Change::Add(attached))?;
    let prior = s.stage().clone();
    let layers = s.stack().layers().to_vec();
    let pos = at(&s, member);
    assert!(s.unpack_instance(s.id("first/lamp").unwrap()).is_err());
    let undo = s.apply(s.unpack_instance(first)?)?;
    assert_eq!(s.id(member), Some(light));
    assert_eq!(s.id("first"), Some(first));
    assert_eq!(at(&s, "attachment"), pos);
    assert_eq!(
        s.stage().entity(member).unwrap().parent.as_ref().unwrap().0,
        "second/west"
    );
    for id in ["first", "first/lamp", "first/lamp/glass", member] {
        assert!(s
            .stage()
            .template_member(s.stage().row(id).unwrap())
            .is_none());
        assert!(s.stage().entity(id).unwrap().from.is_none());
    }
    assert!(s.unpack_instance(first).is_err());
    check_composition(&s)?;
    let after = s.stage().clone();
    let redo = s.apply(undo)?;
    assert_eq!(s.stage(), &prior);
    assert_eq!(s.stack().layers(), layers);
    s.apply(redo)?;
    assert_eq!(s.stage(), &after);
    s.apply(set(member, "Light", "radius_m", "9.0"))?;
    s.save()?;
    assert!(f.text()?.contains(r#"id: "first/lamp/light""#));
    fs::write(
        f.0.join("lantern.layer.ron"),
        LAMP.replace("intensity: 13.0", "intensity: 18.0"),
    )?;
    let reopened = f.open()?;
    assert_eq!(reopened.id(member), Some(light));
    assert_eq!(lamp(&reopened, member).intensity, 17.);
    assert_eq!(lamp(&reopened, member).radius_m, 9.);
    assert_eq!(lamp(&reopened, "third/lamp/light").intensity, 18.);
    assert_eq!(at(&reopened, "attachment"), pos);
    check_composition(&reopened)
}

#[test]
fn unpack_does_not_copy_stronger_layer_or_live_pose_into_the_source() -> Result<()> {
    let f = Fixture::new("unpack-layer")?;
    fs::write(
        f.0.join("under.ron"),
        r#"(format:1,name:"under",role:Layer,
        entities:[(id:"local",from:"blue-gate"),(id:"sibling")],
        over:(entities:{"local/lamp/light":(parts:{"Light":(intensity:21.)})}))"#,
    )?;
    fs::write(
        f.0.join("scene.ron"),
        SCENE.replace("role: Scene,", "role: Scene, layers:[File(\"under.ron\")],"),
    )?;
    let mut s = f.open()?;
    let local = s.id("local").unwrap();
    let member = "local/lamp/light";
    let id = s.id(member).unwrap();
    s.apply(set(member, "Light", "intensity", "34.0"))?;
    let strong = s.stack().target();
    assert!(s.unpack_instance(local).is_err());
    s.set(
        id,
        &Transform {
            at: [0.25, 1., -2.],
            ..Default::default()
        },
    )?;
    let live = at(&s, member);
    let base = s
        .stack()
        .layers()
        .iter()
        .position(|l| l.name == "under")
        .unwrap();
    s.set_target(base)?;
    s.apply(s.unpack_instance(local)?)?;
    assert_eq!(lamp(&s, member).intensity, 34.);
    assert_eq!(at(&s, member), live);
    s.save()?;
    let under = fs::read_to_string(f.0.join("under.ron"))?;
    assert!(under.contains("intensity: 21."));
    assert!(!under.contains("intensity: 34."));
    let mut reopened = f.open()?;
    assert_ne!(at(&reopened, member), live);
    assert_eq!(lamp(&reopened, member).color, [0.15, 0.55, 1.]);
    assert_eq!(lamp(&reopened, member).intensity, 34.);
    reopened.set_target(strong)?;
    reopened.apply(Change::Set {
        target: Target::Entity(IdText(member.into())),
        kind: "Light".into(),
        field: "intensity".into(),
        value: None,
    })?;
    assert_eq!(lamp(&reopened, member).intensity, 21.);
    check_composition(&reopened)
}

#[test]
fn snapshot_export_is_portable_flattened_and_remaps_only_internal_references() -> Result<()> {
    let f = Fixture::new("export")?;
    let with_joint=LAMP.replace("entities: [",r#"entities: [
        (id:"joint",off:true,parts:{"Joint":(a:"cap",b:Some("view"),kind:Spring(length:1., stiffness:1., damping:2.))}),"#);
    fs::write(f.0.join("lantern.layer.ron"), with_joint)?;
    let mut s = f.open()?;
    let second = s.id("second").unwrap();
    let before = s.stage().clone();
    let name = "blue entrance";
    for invalid in ["", "gate", "..", "../save", "nested/f", r#"C:\newfile"#] {
        assert!(s.export_template(second, invalid).is_err());
    }
    let (file, register) = s.export_template(second, name)?;
    assert_eq!(s.stage(), &before);
    let text = fs::read_to_string(&file)?;
    assert!(!text.contains("from:"));
    assert!(!text.contains("blue-gate"));
    assert!(s.export_template(s.id("first").unwrap(), name).is_err());
    assert_eq!(fs::read_to_string(&file)?, text);
    let undo = s.apply(register)?;
    let redo = s.apply(undo)?;
    assert!(s.template_entities(name).is_err());
    assert!(file.is_file());
    s.apply(redo)?;
    let (add, root) = s.instantiate(
        name,
        None,
        Transform {
            at: [1000.25, 10., 32.],
            ..Default::default()
        },
    )?;
    s.apply(add)?;
    let label = s.id_text(root).unwrap().0.clone();
    assert_eq!(at(&s, &format!("{label}/second")), [1000.25, 10., 32.]);
    let lamp_root = format!("{label}/second/lamp");
    let joint = s
        .stage()
        .part::<Joint>(s.stage().entity(&format!("{lamp_root}/joint")).unwrap())?
        .unwrap();
    assert_eq!(joint.a.0, format!("{lamp_root}/cap"));
    assert_eq!(joint.b.unwrap().0, "view");
    let id = format!("{lamp_root}/light");
    assert_eq!(lamp(&s, &id).color, [0.15, 0.55, 1.]);
    check_composition(&s)?;
    s.save()?;
    assert!(f.text()?.contains("templates/blue entrance.layer.ron"));
    assert!(!f.text()?.contains(&f.0.display().to_string()));
    let mut restored = f.open()?;
    assert_eq!(restored.id(&id), s.id(&id));
    assert_eq!(lamp(&restored, &id).color, [0.15, 0.55, 1.]);
    restored.play()?;
    assert!(restored.export_template(second, "playing").is_err());
    restored.stop()?;
    assert!(!f.0.join("templates/playing.layer.ron").exists());
    Ok(())
}

#[test]
fn capture_and_unpack_preserve_new_game_component_versions() -> Result<()> {
    use serde::{Deserialize, Serialize};
    use voxel_scene::Part;
    #[derive(Clone, Debug, Deserialize, Serialize)]
    struct Door {
        key: String,
    }
    impl Part for Door {
        const NAME: &'static str = "game:door";
        const VERSION: u32 = 3;
    }
    // Loading a new row as version one would fail. There is intentionally
    // no legacy migration hook.
    let f = Fixture::new("versioned")?;
    let mut reg = Registry::core();
    reg.part::<Door>();
    let open = || Scene::read(&f.0.join("scene.ron"), &reg, &Overrides::default());
    let mut s = open()?;
    let remove = s.apply(Change::Add(Record::new("lock", "Lock").with(&Door {
        key: "crypt".into(),
    })?))?;
    let (path, register) = s.export_template(s.id("lock").unwrap(), "door")?;
    assert!(fs::read_to_string(&path)?.contains(r#""game:door": 3"#));
    s.apply(remove)?;
    s.apply(register)?;
    let (add, id) = s.instantiate("door", None, Transform::default())?;
    s.apply(add)?;
    let lock = s.id(&format!("{}/lock", s.id_text(id).unwrap())).unwrap();
    s.apply(s.unpack_instance(id)?)?;
    s.save()?;
    assert!(f.text()?.contains(r#""game:door": 3"#));
    assert_eq!(open()?.typed::<Door>(lock).unwrap().key, "crypt");
    Ok(())
}

#[test]
fn a_group_copy_remaps_cross_instance_references_and_survives_reopening() -> Result<()> {
    use voxel_scene::SelectionTransform;
    let f = Fixture::new("copy-group")?;
    let text = SCENE.replace(
        "entities: [",
        r#"entities: [
        (id:"link", off:true, parts:{"Joint":(a:"first/lamp/glass", b:Some("second/west"),
            kind:Spring(length:1., stiffness:1., damping:2.))}),"#,
    );
    fs::write(f.0.join("scene.ron"), text)?;
    let mut s = f.open()?;
    let ids = ["link", "second", "first", "first/lamp/base"].map(|n| s.id(n).unwrap());
    let (copy, roots) = s.duplicate_selection(&ids)?;
    assert_eq!(roots.len(), 3);
    s.apply(copy)?;
    let link = s.id_text(roots[0]).unwrap().0.clone();
    let west = format!("{}/west", s.id_text(roots[1]).unwrap());
    let glass = format!("{}/lamp/glass", s.id_text(roots[2]).unwrap());
    let check = |s: &Scene| -> Result<()> {
        let joint = s.stage().part::<Joint>(s.stage().entity(&link).unwrap())?.unwrap();
        assert_eq!(joint.a.0, glass);
        assert_eq!(joint.b.unwrap().0, west);
        assert!(s.id(&glass).is_some() && s.id(&west).is_some());
        Ok(())
    };
    check(&s)?;
    let before = s.placed_bounds(s.id(&glass).unwrap())?;
    let move_copies = s.transform_selection(&roots[1..], SelectionTransform {
        translation: glam::DVec3::new(1.75, 0., -12.25),
        ..Default::default()
    })?;
    let undo = s.apply(move_copies)?;
    let after = s.placed_bounds(s.id(&glass).unwrap())?;
    assert_ne!(before, after);
    s.save()?;
    let loaded = f.open()?;
    check(&loaded)?;
    assert_eq!(loaded.placed_bounds(loaded.id(&glass).unwrap())?, after);
    s.apply(undo)?;
    s.save()?;
    let loaded = f.open()?;
    check(&loaded)?;
    assert_eq!(loaded.placed_bounds(loaded.id(&glass).unwrap())?, before);
    Ok(())
}

#[test]
fn named_variant_keeps_nested_edits_sparse_and_one_undo_restores_the_original_link() -> Result<()> {
    let f = Fixture::new("named-variant")?;
    let mut s = f.open()?;
    let id = s.id("first/lamp/light").unwrap();
    let root = s.id("first").unwrap();
    let before = s.stack().layers().to_vec();
    let diff = s.template_diff(id)?;
    assert_eq!(diff.root, root);
    assert_eq!(diff.template, "gate");
    assert_eq!(diff.members, 13);
    assert_eq!(diff.changes.len(), 2);
    let intensity = diff.changes.iter().find(|c| matches!(&c.key,
        voxel_scene::OverrideKey::Field(kind, field) if kind == "Light" && field == "intensity"
    )).unwrap();
    assert_eq!(intensity.member, "lamp/light");
    assert_eq!(intensity.id, id);
    assert_eq!(intensity.value.parse::<f64>()?, 17.0);
    let undo = s.apply(s.revert_template_change(intensity.id, &intensity.key)?)?;
    assert_eq!(lamp(&s, "first/lamp/light").intensity, 13.);
    assert_eq!(s.template_diff(root)?.changes.len(), 1);
    s.apply(undo)?;
    assert_eq!(s.stack().layers(), before);
    assert!(s.template_variant(root, "..").is_err());
    assert!(s.template_variant(root, "gate").is_err());
    let (file, edit) = s.template_variant(id, "welcome")?;
    let layer = fs::read_to_string(&file)?;
    assert!(layer.contains("Template(\"gate\")") && layer.contains("\"lamp/light\""));
    assert!(!layer.contains("first/") && !layer.contains("\"color\""));
    assert!(s.template_variant(root, "welcome").is_err());
    let undo = s.apply(edit)?;
    let diff = s.template_diff(root)?;
    assert_eq!(diff.template, "welcome");
    assert!(diff.changes.is_empty());
    assert_eq!(s.id("first/lamp/light"), Some(id));
    let redo = s.apply(undo)?;
    assert_eq!(s.stack().layers(), before);
    assert!(s.stack().dirty().is_empty());
    s.apply(redo)?;
    let (add, copy) = s.instantiate("welcome", None, Transform::default())?;
    s.apply(add)?;
    let other = format!("{}/lamp/light", s.id_text(copy).unwrap());
    assert_eq!(lamp(&s, &other).intensity, 17.);
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 13.);
    s.save()?;
    let mut s = f.open()?;
    assert_eq!(s.id("first/lamp/light"), Some(id));
    assert_eq!(s.template_diff(root)?.template, "welcome");
    assert_eq!(lamp(&s, &other).intensity, 17.);
    assert!(!f.text()?.contains("first/lamp/light"));
    assert!(s.asset_index()?.missing().next().is_none());
    // A variant follows the named definition, including a file rebind.
    s.apply(Change::Set {
        target: Target::Def("template".into(), "gate".into()),
        kind: "template".into(),
        field: "file".into(),
        value: Some(raw("\"blue.layer.ron\"")?),
    })?;
    assert_eq!(lamp(&s, &other).color, [0.15, 0.55, 1.0]);
    assert_eq!(lamp(&s, &other).intensity, 17.);
    let before = s.stage().entities().to_vec();
    assert!(s
        .apply(Change::Set {
            target: Target::Def("template".into(), "gate".into()),
            kind: "template".into(),
            field: "file".into(),
            value: Some(raw("\"templates/welcome.layer.ron\"")?),
        })
        .is_err());
    assert_eq!(s.stage().entities(), before);
    Ok(())
}

#[test]
fn variant_localizes_parents_and_rejects_links_to_a_different_instance() -> Result<()> {
    let f = Fixture::new("variant-parent")?;
    let mut s = f.open()?;
    let id = s.id("first/lamp/light").unwrap();
    let parent = |p: &str| Change::Reparent {
        id: IdText("first/lamp/light".into()),
        parent: Some(IdText(p.into())),
    };
    s.apply(parent("third/lamp"))?;
    assert!(s.template_variant(id, "keystone").is_err());
    assert!(!f.0.join("templates/keystone.layer.ron").exists());
    s.apply(parent("first/lamp/glass"))?;
    let (file, change) = s.template_variant(id, "keystone")?;
    assert!(!fs::read_to_string(&file)?.contains("first/"));
    s.apply(change)?;
    let (add, copy) = s.instantiate("keystone", None, Transform::default())?;
    s.apply(add)?;
    let other = s.id_text(copy).unwrap().to_string();
    let child = s.stage().entity(&format!("{other}/lamp/light")).unwrap();
    assert_eq!(child.parent, Some(IdText(format!("{other}/lamp/glass"))));
    s.apply(parent("first"))?;
    let (_, change) = s.template_variant(id, "porch")?;
    s.apply(change)?;
    s.save()?;
    let s = f.open()?;
    assert_eq!(
        s.stage().entity("first/lamp/light").unwrap().parent,
        Some(IdText("first".into()))
    );
    Ok(())
}

#[test]
fn scene_file_cannot_use_a_template_as_a_layer() -> Result<()> {
    let f = Fixture::new("wrong-layer")?;
    fs::write(
        f.0.join("scene.ron"),
        "(format: 1, name: \"bad\", role: Scene, layers: [Template(\"gate\")])",
    )?;
    let err = f.open().err().expect("wrong layer kind");
    assert!(format!("{err:#}").contains("only valid inside"), "{err:#}");
    Ok(())
}

#[test]
fn share_keeps_other_instances_overrides_follows_named_variants_and_reopens() -> Result<()> {
    let f = Fixture::new("share-patch")?;
    let mut s = f.open()?;
    let first = s.id("first").unwrap();
    let third = s.id("third").unwrap();
    // Keep an independent instance and a variant with a local range.
    let (add, extra) = s.instantiate("gate", None, Transform::default())?;
    s.apply(add)?;
    s.apply(set("third/lamp/light", "Light", "radius_m", "11.0"))?;
    let (_, variant) = s.template_variant(third, "farther")?;
    s.apply(variant)?;
    let extra_member = format!("{}/lamp/light", s.id_text(extra).unwrap());
    s.apply(set(&extra_member, "Light", "intensity", "43.0"))?;
    let before = s.stack().layers().to_vec();
    let before_entities = s.stage().entities().to_vec();
    let (file, edit) = s.share_template_changes(first)?;
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 13.);
    let undo = s.apply(edit)?;
    assert!(s.template_diff(first)?.changes.is_empty());
    assert_eq!(s.template_diff(first)?.patches, [file.clone()]);
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 17.);
    assert_eq!(lamp(&s, "third/lamp/light").radius_m, 11.);
    assert_eq!(lamp(&s, "second/lamp/light").intensity, 13.);
    assert_eq!(lamp(&s, &extra_member).intensity, 43.);
    assert_eq!(fs::read_to_string(f.0.join("arch.layer.ron"))?, GATE);
    assert!(!s.asset_index()?.uses_file(&file).is_empty());
    let redo = s.apply(undo)?;
    assert_eq!(s.stack().layers(), before);
    assert_eq!(s.stage().entities(), before_entities);
    assert!(file.exists());
    s.apply(redo)?;
    assert!(s.share_template_changes(first).is_err());
    s.apply(set("first/lamp/light", "Light", "intensity", "31.0"))?;
    let (_, patch2) = s.share_template_changes(first)?;
    let undo = s.apply(patch2)?;
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 31.);
    s.save()?;
    let copy = f.open()?;
    assert_eq!(copy.stage().entities(), s.stage().entities());
    assert_eq!(copy.template_diff(first)?.patches.len(), 2);
    s.apply(undo)?;
    s.save()?;
    let copy = f.open()?;
    assert_eq!(copy.stage().entities(), s.stage().entities());
    assert_eq!(lamp(&copy, "first/lamp/light").intensity, 31.);
    assert_eq!(lamp(&copy, "third/lamp/light").intensity, 17.);
    Ok(())
}

#[test]
fn sharing_in_a_scene_variant_protects_weaker_instance_fields_and_the_base() -> Result<()> {
    let f = Fixture::new("share-stack")?;
    let mut base = f.open()?;
    base.apply(set("third/lamp/light", "Light", "radius_m", "14.0"))?;
    let (_, change) = base.share_template_changes(base.id("third").unwrap())?;
    base.apply(change)?;
    base.save()?;
    fs::create_dir_all(f.0.join("other"))?;
    let path = f.0.join("other/custom.scene.ron");
    fs::write(
        &path,
        r#"(format: 1, name: "variant", role: Scene, layers: [File("../scene.ron")])"#,
    )?;
    let open = || Scene::read(&path, &Registry::core(), &Overrides::default());
    let mut s = open()?;
    let first = s.id("first").unwrap();
    s.apply(set("first/lamp/light", "Light", "intensity", "29.0"))?;
    s.apply(set("first/lamp/light", "Light", "radius_m", "4.0"))?;
    let (_, change) = s.share_template_changes(first)?;
    let undo = s.apply(change)?;
    assert_eq!(lamp(&s, "first/lamp/light").intensity, 29.);
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 29.);
    assert_eq!(s.template_diff(first)?.changes.len(), 1);
    assert_eq!(lamp(&s, "third/lamp/light").radius_m, 4.);
    s.save()?;
    assert_eq!(open()?.stage().entities(), s.stage().entities());
    assert_eq!(lamp(&f.open()?, "first/lamp/light").intensity, 17.);
    assert_eq!(lamp(&f.open()?, "third/lamp/light").radius_m, 14.);
    s.apply(undo)?;
    assert_eq!(lamp(&s, "third/lamp/light").radius_m, 14.);
    assert_eq!(lamp(&s, "third/lamp/light").intensity, 13.);
    Ok(())
}

#[test]
fn sparse_reference_promotion_decodes_the_component_but_only_writes_the_changed_field() -> Result<()>
{
    let f = Fixture::new("share-reference")?;
    let with_joint=LAMP.replace("entities: [",r#"entities: [
        (id:"joint",off:true,parts:{"Joint":(a:"cap",b:Some("view"),kind:Spring(length:1., stiffness:1., damping:2.))}),"#);
    fs::write(f.0.join("lantern.layer.ron"), with_joint)?;
    let mut s = f.open()?;
    s.apply(set(
        "first/lamp/joint",
        "Joint",
        "a",
        "\"first/lamp/glass\"",
    ))?;
    let (file, change) = s.share_template_changes(s.id("first").unwrap())?;
    s.apply(change)?;
    let text = fs::read_to_string(file)?;
    assert!(text.contains("\"lamp/glass\"") && !text.contains("Spring"));
    let joint = s
        .stage()
        .part::<Joint>(s.stage().entity("third/lamp/joint").unwrap())?
        .unwrap();
    assert_eq!(joint.a.0, "third/lamp/glass");
    assert_eq!(joint.b.unwrap().0, "view");
    Ok(())
}
