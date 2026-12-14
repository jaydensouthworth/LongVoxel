//! What a scene is once it can be listed, changed, undone and written
//! back: the checks of the step that made it so
//! (docs/design/scene-and-entities.md, step 6). All on the CPU.
//!
//! A test that writes a scene's files writes them in a folder of its own
//! under the system's temporary one, and takes the folder away after.

use crate::change::{Change, Target};
use crate::effects::{emitters_moved, EffectDef, Emitter, Light};
use crate::file::{raw, Fields, IdText, Layer, Record, Role};
use crate::kinds::{Sun, Transform, View};
use crate::place::INDEX_FILE;
use crate::registry::{Class, Cost, Registry};
use crate::stack::{Overrides, Stack};
use crate::world::{Bounds, Off, WorldTransform};
use crate::{Part, Project, Scene, Start};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use voxel_ecs::id::{Id, Name, Parent};
use voxel_engine::effects as engine;

mod placements;
mod reimport;
mod media;
mod assets;
mod batch;
mod package;

/// A folder of a test's own, gone when the test is done.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("voxel-scene-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    /// A file of it, written; its path.
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn authored_view_fields_and_undo_match_a_full_recomposition() -> Result<()> {
    let dir = Scratch::new("view-edits");
    dir.file("studio.layer.ron", r#"(format:1,name:"studio",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock")))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),
            (id:"shot",parts:{"View":(fov_deg:55.,exposure:0.75)})])"#);
    let upper = dir.file("camera.scene.ron", r#"(format:1,name:"camera",role:Scene,layers:[File("studio.layer.ron")],
        entities:[(id:"off-camera",off:true,parts:{"Spawn":(),"View":()})])"#);
    let reg = Registry::core();
    let reference = |s: &mut Scene, edit: Change| s.apply(Change::Group(vec![edit]));
    let check = |a: &Scene, b: &Scene| {
        assert_eq!(a.stack().layers(), b.stack().layers());
        assert_eq!(a.stack().live, b.stack().live);
        assert_eq!(a.stack().dirty(), b.stack().dirty());
        assert_eq!(a.start(), b.start());
        assert_eq!(a.env().exposure, b.env().exposure);
        assert_eq!(a.env_version(), b.env_version());
        for text in ["start", "shot", "off-camera"] {
            let id = a.id(text).unwrap();
            assert_eq!(a.stage().entity(text), b.stage().entity(text));
            assert_eq!(a.typed::<View>(id).as_deref(), b.typed::<View>(id).as_deref());
        }
    };
    for over in [Overrides::default(), Overrides {
        set: vec![("?Spawn".into(), "View".into(), "fov_deg".into(), "37.0".into())], ..Default::default()
    }] {
        // The CLI selector is resolved during full composition and remains stronger than authored edits.
        let open = || Scene::read(&upper, &reg, &over);
        let (mut indexed, mut full) = (open()?, open()?);
        for text in ["start", "shot", "off-camera"] {
            let entity = Target::Entity(IdText(text.into()));
            let id = indexed.id(text).unwrap();
            for scene in [&mut indexed, &mut full] { scene.set(id, &View { fov_deg: 51., exposure: 0.6 })?; }
            check(&indexed, &full);
            for edit in [
                Change::Set { target: entity.clone(), kind: "View".into(), field: "exposure".into(), value: Some(raw("1.75")?) },
                Change::SetPart { target: entity.clone(), kind: "View".into(), fields: Some(ron::from_str("(fov_deg:26.5)")?) },
                Change::Set { target: entity.clone(), kind: "View".into(), field: "fov_deg".into(), value: None },
            ] {
                let undo = indexed.apply(edit.clone())?;
                let revert = reference(&mut full, edit)?;
                check(&indexed, &full);
                let redo = indexed.apply(undo)?;
                let forward = full.apply(revert)?;
                check(&indexed, &full);
                indexed.apply(redo)?;
                full.apply(forward)?;
                check(&indexed, &full);
            }
            let bad = Change::Set { target: entity, kind: "View".into(), field: "exposure".into(), value: Some(raw(r#""bright""#)?) };
            assert!(indexed.apply(bad.clone()).is_err());
            assert!(reference(&mut full, bad).is_err());
            check(&indexed, &full);
        }
    }
    Ok(())
}

fn yard_text() -> String {
    let file = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap().scene("yard");
    std::fs::read_to_string(file).unwrap()
}

/// The yard, a copy of it in a folder of the test's own.
fn yard_in(scratch: &Scratch) -> Scene {
    let pond = include_str!("../../../assets/scenes/yard/built.edits/shapes.ron");
    scratch.file("built.edits/shapes.ron", pond);
    let file = scratch.file("yard.scene.ron", &yard_text());
    Scene::read(&file, &Registry::core(), &Overrides::default()).unwrap()
}

fn said<T>(result: Result<T>) -> String {
    format!("{:#}", result.err().expect("an error"))
}

fn fields(text: &str) -> Fields {
    ron::from_str(text).unwrap()
}

fn entity(id: &str) -> Target {
    Target::Entity(IdText(id.into()))
}

/// Which line of `text` has `what` on it first, counted from one.
fn line_with(text: &str, what: &str) -> usize {
    1 + text.lines().position(|line| line.contains(what)).unwrap_or_else(|| panic!("no line has {what}"))
}

// ---------------------------------------------------------------- the writer

/// Open, then save with nothing changed: the yard's file is the bytes it
/// was - written or not. (So its file is in the writer's own spelling,
/// and stays so.) Its part of a kind no build reads is in it as it was.
#[test]
fn the_yard_opened_and_written_is_the_file_it_was() {
    let scratch = Scratch::new("written");
    let mut scene = yard_in(&scratch);
    let was = yard_text();
    // nothing changed: nothing is written at all
    assert_eq!(scene.save().unwrap(), Vec::<PathBuf>::new());
    assert_eq!(scratch.read("yard.scene.ron"), was);
    // written all the same: the same bytes
    std::fs::write(scratch.0.join("yard.scene.ron"), "not the yard").unwrap();
    scene.write(scene.stack().target()).unwrap();
    assert_eq!(scratch.read("yard.scene.ron"), was);
    assert!(was.contains("            \"Light\": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 12.0),\n"));
    // (and nothing is left beside it)
    let mut left: Vec<String> = std::fs::read_dir(&scratch.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["built.edits", "yard.scene.ron"]);
    // what was written reads as the layer that was written
    let again = Layer::parse(&scratch.0.join("yard.scene.ron"), &was).unwrap();
    assert_eq!(&again, scene.stack().layers().last().unwrap());
}

/// The one spelling, of every section a layer has: however the file was
/// written, this is how it is written back.
#[test]
fn a_layer_is_written_in_one_spelling() {
    let hand = r#"// A layer for the writer's test.
//   (its heading is kept)

( format:1, name:"all of it",   role: Layer, needs: ["harrow" , "core"],
  kinds: { "Tour": 2 },
  region: Some(((0.0,0.0,0.0),(64.0, 32.0,64.0))), reach: Some(250.0),
  // (a comment inside is not)
  layers: [ File("lib/base.defs.ron"), Made(by: "harrow:moor", with: ( seed : 7 )), Places("areas") ],
  defs: { "thing": { "b": (), "a": ( n : 1, at: ( 1.0,2.0 , 3.0, ), ) }, "empty": { } },
  entities: [
     (id: "bare", parts: {}),
     ( id: "one" , name: "one \"part\"", parts: { "Sun": ( azimuth_deg: 10.00 ) } ),
     (id: "two", name: "two", parent: Some("one"), tags: ["lit", "tall"], off: true,
       parts: { "Transform": (at: (1.0, 2.0, 3.0)), "Odd": /* kept */ (x: [1,2,],) }),
  ],
  over: (
     defs: { "world": { "main": (depth: 8) } },
     entities: { "post": (name: Some("a post"), parent: Some(None), off: Some(true), parts: { "Transform": (scale: 2.0) }, without: ["Light"]),
                 "lamp": (parent: Some(Some("post")), parts: { "A": (), "B": (k: 1) }) },
     hide: { "layer": ["forest", "boulders"], "none": [] },
  ),
  extra: { "viewer": ( build : "rock" ), "another": 3 },
)
"#;
    let layer = Layer::parse(Path::new("all.layer.ron"), hand).unwrap();
    let written = layer.text(None);
    let want = r#"// A layer for the writer's test.
//   (its heading is kept)
(
    format: 1,
    name: "all of it",
    role: Layer,
    needs: ["harrow", "core"],
    kinds: {"Tour": 2},
    region: Some(((0.0, 0.0, 0.0), (64.0, 32.0, 64.0))),
    reach: Some(250.0),
    layers: [
        File("lib/base.defs.ron"),
        Made(by: "harrow:moor", with: (seed: 7)),
        Places("areas"),
    ],
    defs: {
        "thing": {
            "b": (),
            "a": (n: 1, at: (1.0, 2.0, 3.0)),
        },
    },
    entities: [
        (id: "bare", parts: {}),
        (id: "one", name: "one \"part\"", parts: { "Sun": (azimuth_deg: 10.00) }),
        (id: "two", name: "two", parent: Some("one"), tags: ["lit", "tall"], off: true, parts: {
            "Transform": (at: (1.0, 2.0, 3.0)),
            "Odd": (x: [1, 2]),
        }),
    ],
    over: (
        defs: {
            "world": {
                "main": (depth: 8),
            },
        },
        entities: {
            "post": (name: Some("a post"), parent: Some(None), off: Some(true), parts: { "Transform": (scale: 2.0) }, without: ["Light"]),
            "lamp": (parent: Some(Some("post")), parts: {
                "A": (),
                "B": (k: 1),
            }),
        },
        hide: {
            "layer": ["forest", "boulders"],
        },
    ),
    extra: {
        "another": 3,
        "viewer": (build: "rock"),
    },
)
"#;
    assert_eq!(written, want);
    // written so, it is written so again; and it says what the hand-written one said
    let again = Layer::parse(Path::new("all.layer.ron"), &written).unwrap();
    assert_eq!(again.text(None), want);
    assert_eq!(again.entities[2].parts.get("Odd").unwrap().to::<(Vec<u8>,)>().ok(), layer.entities[2].parts.get("Odd").unwrap().to::<(Vec<u8>,)>().ok());
    assert_eq!((again.kinds.get("Tour"), again.region, again.reach), (Some(&2), Some(([0.0; 3], [64.0, 32.0, 64.0])), Some(250.0)));
    assert_eq!(again.over.entities.get("post"), layer.over.entities.get("post"));
    assert_eq!(again.over.entities.get("lamp").unwrap().parent, Some(Some(IdText("post".into()))));

    // A part of a kind that is worked out as a scene runs is no file's.
    #[derive(Serialize, Deserialize, Clone, Default)]
    struct Speed {
        m_s: f32,
    }
    impl Part for Speed {
        const NAME: &'static str = "test:speed";
    }
    let mut reg = Registry::core();
    reg.part::<Speed>().class = Class::Never;
    let layer = Layer::parse(Path::new("x.layer.ron"), r#"(format: 1, name: "x", role: Layer, entities: [(id: "a", parts: { "test:speed": (m_s: 3.0), "Sun": () })])"#).unwrap();
    assert!(layer.text(None).contains("test:speed"));
    assert!(layer.text(Some(&reg)).contains("(id: \"a\", parts: { \"Sun\": () }),"), "{}", layer.text(Some(&reg)));

    // A layer kept by hand, and one that code makes, are not written.
    let scratch = Scratch::new("kept");
    scratch.file("lib/base.defs.ron", r#"(format: 1, name: "base", role: Defs, defs: { "world": { "main": (depth: 6) } })"#);
    let root = scratch.file("s.scene.ron", r#"(format: 1, name: "s", role: Scene, layers: [File("lib/base.defs.ron")])"#);
    let mut stack = Stack::open(&root, &reg, &Overrides::default()).unwrap();
    assert!(said(stack.write(0, &reg)).contains("kept by hand"));
    assert!(said(stack.set_target(0)).contains("kept by hand"));
    stack.write(1, &reg).unwrap();
    assert_eq!(scratch.read("s.scene.ron"), "(\n    format: 1,\n    name: \"s\",\n    role: Scene,\n    layers: [\n        File(\"lib/base.defs.ron\"),\n    ],\n)\n");
}

// ---------------------------------------------------------------- kinds

/// Every kind the engine registers: its default written out reads as
/// itself, a row that says nothing reads as its default, and what a
/// default says over a default is nothing. Kinds requiring an explicit
/// source, shape or name are listed separately.
#[test]
fn every_registered_kinds_default_goes_round() {
    let reg = Registry::core();
    let mut none = Vec::new();
    let mut seen = 0;
    for kind in reg.parts.values().chain(reg.defs.values()) {
        let Some(blank) = kind.blank() else {
            none.push(kind.name);
            continue;
        };
        seen += 1;
        (kind.check)(&blank).unwrap_or_else(|e| panic!("{}: {e}", kind.name));
        // every field it declares is in it, in the order it declares them
        let names: Vec<&str> = blank.0.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, kind.fields(), "{}", kind.name);
        // written out and read back, and read from nothing: the same row
        assert_eq!((kind.full)(&blank).unwrap(), blank, "{}", kind.name);
        assert_eq!((kind.full)(&Fields::default()).unwrap(), blank, "{}", kind.name);
        assert_eq!(blank.without(&blank), Fields::default(), "{}", kind.name);
        // and as a file's text, in the writer's spelling
        let text = blank.text();
        assert_eq!(crate::text::canon(&text), text, "{}", kind.name);
        assert_eq!((kind.full)(&fields(&text)).unwrap(), blank, "{}", kind.name);
    }
    assert_eq!(none, ["Animated", "Body", "Formation", "GasSource", "Joint", "MeshActor", "Placed", "RootMotion", "Soft", "Spring", "body", "layer", "material", "mesh", "model", "rig", "role", "sound", "template"]);
    assert_eq!(seen, 19, "a kind was registered: is it one of these?");
    let parts: Vec<&str> = reg.part_order.clone();
    assert_eq!(parts, [
        "Transform", "Sun", "Air", "View", "Spawn", "Placed", "Tour", "Wind", "WindZone", "Cloud", "ParticleZone", "Light", "Emitter", "AudioEmitter",
        "Animated", "RootMotion", "Formation", "MeshActor", "Body", "Motion", "Soft", "Joint", "Spring", "GasSource",
    ]);
    let defs: Vec<&str> = reg.defs.keys().copied().collect();
    assert_eq!(defs, ["body", "effect", "gas", "layer", "material", "mesh", "model", "particle", "rig", "role", "soft", "sound", "template", "world"]);
    let actor = reg.part_kind("MeshActor").unwrap();
    let row = (actor.full)(&fields(r#"(mesh: "fox")"#)).unwrap();
    assert_eq!((actor.full)(&fields(&row.text())).unwrap(), row);
    assert_eq!((actor.cost, reg.def_kind("mesh").unwrap().cost), (Cost::Reupload, Cost::Mesh));

    // What a kind's row is as a file writes it: its fields less the
    // ones that are the default's.
    let sun = Fields::of(&Sun { azimuth_deg: 220.0, elevation_deg: 28.0, ..Sun::default() }).unwrap();
    assert_eq!(sun.without(&reg.part_kind("Sun").unwrap().blank().unwrap()).text(), "(azimuth_deg: 220.0, elevation_deg: 28.0)");
    // (the type's own name beside the name it is registered under: what
    // the store of entities says an entity is made of, as files say it)
    assert_eq!(reg.part_of_type(std::any::type_name::<Emitter>()), Some("Emitter"));
    assert_eq!(reg.part_of_type("voxel_ecs::id::Name"), None);
    // what a change costs, by the kind and by the field
    assert_eq!((reg.part_kind("Emitter").unwrap().cost, reg.part_kind("Sun").unwrap().cost, reg.part_kind("View").unwrap().cost), (Cost::Effects, Cost::CloudBake, Cost::Nothing));
    let material = reg.def_kind("material").unwrap();
    assert_eq!((material.cost_of("look"), material.cost_of("matter")), (Cost::World, Cost::Sim));
    assert_eq!((reg.part_kind("Sun").unwrap().most, reg.part_kind("Cloud").unwrap().most), (Some(1), None));
}

/// The engine's effect, made from its kind: a row that says nothing is
/// the engine's own default, and every field a row says is the field the
/// engine is handed.
#[test]
fn an_effect_row_is_the_engines_effect() {
    let none = |_: &str| None;
    assert_eq!(format!("{:?}", EffectDef::default().effect("plain", &none)), format!("{:?}", engine::ParticleEffect { name: "plain".into(), ..Default::default() }));
    // the yard's embers, against the engine's struct written out by hand
    let row: EffectDef = fields(
        "(shape: Sphere(0.1), rate: 24.0, life_s: (0.8, 1.8), spread: 0.4, speed: (0.3, 1.2), gravity: -0.6, drag: 0.8, wind: 0.5, size_m: (0.03, 0.02), color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.45, 0.1, 1.0), (0.6, 0.1, 0.02, 0.0)), glow: 1.0, lit: 0.0, range_m: 120.0)",
    )
    .to()
    .unwrap();
    let want = engine::ParticleEffect {
        name: "embers".into(),
        shape: engine::EmitShape::Sphere(0.1),
        rate: 24.0,
        life_s: [0.8, 1.8],
        spread: 0.4,
        speed: [0.3, 1.2],
        gravity: -0.6,
        drag: 0.8,
        wind: 0.5,
        size_m: [0.03, 0.02],
        color: [[1.0, 0.8, 0.4, 1.0], [1.0, 0.45, 0.1, 1.0], [0.6, 0.1, 0.02, 0.0]],
        glow: 1.0,
        lit: 0.0,
        range_m: 120.0,
        ..Default::default()
    };
    assert_eq!(format!("{:?}", row.effect("embers", &none)), format!("{want:?}"));
    // every variant a file can say, and what an effect leaves behind by name
    let odd: EffectDef = fields(
        "(shape: Box(30.0, 3.0, 30.0), snap: Shallows(0.6), collide: Bounce(0.5), on_hit: Some((\"ring\", 2)), on_end: Some((\"nothing\", 1)), flat: true, swash: (0.5, 0.28))",
    )
    .to()
    .unwrap();
    let made = odd.effect("foam", &|name| (name == "ring").then_some(4));
    assert_eq!(format!("{:?}", (made.shape, made.snap, made.collide)), "(Box([30.0, 3.0, 30.0]), Shallows(0.6), Bounce(0.5))");
    assert_eq!((made.on_hit, made.on_end, made.flat, made.swash), (Some((4, 2)), None, true, [0.5, 0.28]));
    for (text, shape, snap, collide) in [("(shape: Point, snap: None, collide: None)", "Point", "None", "None"), ("(shape: Disc(5.0), snap: Foliage, collide: Stick)", "Disc(5.0)", "Foliage", "Stick"), ("(snap: Water, collide: Die)", "Point", "Water", "Die"), ("(snap: Any)", "Point", "Any", "None")] {
        let made = fields(text).to::<EffectDef>().unwrap().effect("x", &none);
        assert_eq!((format!("{:?}", made.shape), format!("{:?}", made.snap), format!("{:?}", made.collide)), (shape.to_string(), snap.to_string(), collide.to_string()));
    }
}

/// Ids: the three spellings, the number each is, and what is no id.
#[test]
fn an_id_is_a_number_whichever_way_it_is_spelled() {
    let id = |text: &str| IdText(text.into()).id();
    // a label: a hash of it, never nothing, never a session's
    let (a, b) = (id("storm.cloud").unwrap(), id("storm.rain").unwrap());
    assert!(a != b && a != Id(0) && !a.session() && !b.session());
    assert_eq!(id("storm.cloud").unwrap(), a);
    // minted: its 63 bits, and back
    let minted = id("#7ZK4M9Q2A1B3C").unwrap();
    assert!(!minted.session() && minted.0 >> 60 == 7);
    assert_eq!(IdText::of(minted).0, "#7ZK4M9Q2A1B3C");
    assert_eq!(id("#0000000000001").unwrap(), Id(1));
    // a session's: its count, marked
    assert_eq!(id("~7").unwrap(), Id(Id::SESSION | 7));
    assert_eq!(IdText::of(Id(Id::SESSION | 7)).0, "~7");
    for bad in ["", "#7ZK4M9Q2A1B3", "#7ZK4M9Q2A1B3L", "#8000000000000", "#0000000000000", "~", "~0", "~twelve"] {
        assert!(id(bad).is_err(), "{bad}");
    }
    // what a tool mints is an id, is another every time, and reads back
    let (one, two) = (IdText::mint(), IdText::mint());
    assert!(one != two && one.0.len() == 14 && one.0.starts_with('#'));
    assert_eq!(IdText::of(one.id().unwrap()), one);
    // a file whose id is none is refused where the file can be named
    let e = said(Stack::open_layer(
        Layer::parse(Path::new("bad.scene.ron"), "(format: 1, name: \"bad\", role: Scene, entities: [(id: \"#short\", parts: {})])").unwrap(),
        &Registry::core(),
        &Overrides::default(),
    ));
    assert!(e.contains("bad.scene.ron") && e.contains("thirteen characters"), "{e}");
}

/// A kind renamed, and a kind whose row is written otherwise than it
/// was: a file of before still reads, and is written back as of now.
#[test]
fn an_older_file_reads_through_alias_and_migrate() {
    #[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Beacon {
        reach_m: f32,
        colour: [f32; 3],
    }
    impl Part for Beacon {
        const NAME: &'static str = "test:beacon";
        const VERSION: u32 = 3;
        fn blank() -> Option<Self> {
            Some(Self::default())
        }
    }
    let mut reg = Registry::core();
    // version 1 called its reach `reach`; version 2 its colour `color`
    reg.part::<Beacon>().migrate = Some(|from, row| {
        let (was, is) = match from {
            1 => ("reach", "reach_m"),
            2 => ("color", "colour"),
            other => anyhow::bail!("no version {other}"),
        };
        if let Some(at) = row.0.iter().position(|(name, _)| name == was) {
            row.0[at].0 = is.to_string();
        }
        Ok(())
    });
    reg.alias("test:lamp", "test:beacon");

    let scratch = Scratch::new("migrate");
    let scene = |kinds: &str, lamp: &str, over: &str| {
        format!(
            r#"(format: 1, name: "old", role: Scene, {kinds}
                defs: {{ "world": {{ "main": () }}, "material": {{ "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) }},
                        "layer": {{ "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) }} }},
                entities: [(id: "start", parts: {{ "Spawn": () }}), (id: "lamp", parts: {{ {lamp} }})],
                over: (entities: {{ {over} }}))"#
        )
    };
    // version 1, with no word of versions; under the kind's old name; and
    // laid over, a row that says only one field
    let file = scratch.file("old.scene.ron", &scene("", "\"test:lamp\": (reach: 5.0, color: (1.0, 0.5, 0.0))", "\"lamp\": (parts: { \"test:lamp\": (reach: 7.5) })"));
    let mut opened = Scene::read(&file, &reg, &Overrides::default()).unwrap();
    assert_eq!(*opened.typed::<Beacon>(opened.id("lamp").unwrap()).unwrap(), Beacon { reach_m: 7.5, colour: [1.0, 0.5, 0.0] });
    // written back: the kind's name and its fields as they are now, and the version said
    opened.write(0).unwrap();
    let written = scratch.read("old.scene.ron");
    assert!(written.contains("    kinds: {\"test:beacon\": 3},\n"), "{written}");
    assert!(written.contains("(id: \"lamp\", parts: { \"test:beacon\": (reach_m: 5.0, colour: (1.0, 0.5, 0.0)) }),"), "{written}");
    assert!(written.contains("\"lamp\": (parts: { \"test:beacon\": (reach_m: 7.5) }),"), "{written}");
    assert!(!written.contains("test:lamp"));
    // ... which reads as it was written, with nothing more done to it
    let again = Scene::read(&file, &reg, &Overrides::default()).unwrap();
    assert_eq!(again.stage(), opened.stage());

    // version 2: read through the one step that is left
    let file = scratch.file("two.scene.ron", &scene("kinds: {\"test:beacon\": 2},", "\"test:beacon\": (reach_m: 5.0, color: (0.0, 0.0, 1.0))", ""));
    let opened = Scene::read(&file, &reg, &Overrides::default()).unwrap();
    assert_eq!(opened.typed::<Beacon>(opened.id("lamp").unwrap()).unwrap().colour, [0.0, 0.0, 1.0]);
    // a version this build has not come to; and a field of no version
    let file = scratch.file("four.scene.ron", &scene("kinds: {\"test:beacon\": 4},", "\"test:beacon\": ()", ""));
    assert!(said(Scene::read(&file, &reg, &Overrides::default())).contains("written in version 4; this build reads version 3"));
    let file = scratch.file("odd.scene.ron", &scene("", "\"test:beacon\": (range: 5.0)", ""));
    assert!(said(Scene::read(&file, &reg, &Overrides::default())).contains("has a field \"range\""));
    // a kind that moved on and says no way to read what it was
    reg.part_kind_mut("test:beacon").unwrap().migrate = None;
    let file = scratch.file("old.scene.ron", &scene("", "\"test:beacon\": (reach: 5.0)", ""));
    assert!(said(Scene::read(&file, &reg, &Overrides::default())).contains("written in version 1, and nothing reads that into version 2"));
}

// ---------------------------------------------------------------- what is refused, and what is said

/// A field a kind has not is an error that names the file and the line
/// it is written on: of an entity's part, of a definition, and of what a
/// layer lays over another's.
#[test]
fn a_field_a_kind_has_not_names_the_file_and_the_line() {
    let scratch = Scratch::new("unknown");
    let reg = Registry::core();
    let open = |text: &str| said(Scene::read(&scratch.file("yard.scene.ron", text), &reg, &Overrides::default()));
    let file = scratch.0.join("yard.scene.ron").display().to_string();

    let yard = yard_text();
    let text = yard.replace("elevation_deg: 28.0", "elevation: 28.0");
    let e = open(&text);
    assert!(e.contains(&format!("{file}:{}: the entity \"sun\", its Sun has a field \"elevation\", and a Sun has none of that name", line_with(&text, "elevation: 28.0"))), "{e}");
    assert!(e.contains("(it has: azimuth_deg, elevation_deg, radius, intensity) - did you mean \"elevation_deg\"?"), "{e}");

    // on a later line than its row begins on; and where another row has a field of the same name
    let text = yard.replace("\"View\": (fov_deg: 60.0),\n            \"Spawn\"", "\"View\": (\n                fov_deg: 60.0,\n                // how bright\n                exposure: 1.0, gain: 2.0),\n            \"Spawn\"");
    let e = open(&text);
    assert!(e.contains(&format!("{file}:{}: the entity \"start\", its View has a field \"gain\"", line_with(&text, "gain: 2.0"))), "{e}");

    let text = yard.replace("\"oak\": (id: 3,", "\"oak\": (id: 3, shiny: true,");
    let e = open(&text);
    assert!(e.contains(&format!("{file}:{}: material \"oak\" has a field \"shiny\", and a material has none of that name (it has: id, look, finish, relief, emission, sways, matter)", line_with(&text, "shiny"))), "{e}");

    let text = yard.replace("    entities: [", "    over: (\n        entities: {\n            \"sun\": (parts: { \"Sun\": (radius: 0.02,\n                azimuth: 10.0) }),\n        },\n    ),\n    entities: [");
    let e = open(&text);
    assert!(e.contains(&format!("{file}:{}: what is laid over the entity \"sun\", its Sun has a field \"azimuth\"", line_with(&text, "azimuth: 10.0"))), "{e}");

    // A value that is not the field's is said with the file and the
    // line the row is on.
    let text = yard.replace("azimuth_deg: 220.0", "azimuth_deg: \"south\"");
    let e = open(&text);
    assert!(e.contains(&format!("{file}:{}: the entity \"sun\", its Sun: ", line_with(&text, "\"south\""))), "{e}");
    // An entity given a part twice.
    let text = yard.replace("\"Sun\": (azimuth_deg: 220.0, elevation_deg: 28.0) }", "\"Sun\": (azimuth_deg: 220.0, elevation_deg: 28.0), \"Sun\": () }");
    assert!(open(&text).contains("the entity \"sun\" is given a Sun twice"));
    // (a kind nobody registered has whatever fields it is written with)
    assert!(Scene::read(&scratch.file("yard.scene.ron", &yard.replace("\"Light\":", "\"Extension\":").replace("intensity: 60.0", "anything: [1, 2]")), &reg, &Overrides::default()).is_ok());
}

/// One id defined in two layers is an error that names both files; a
/// change laid over a thing that is not there is said, and makes no
/// thing.
#[test]
fn an_id_is_defined_once_and_a_change_to_nothing_is_nothing() {
    let scratch = Scratch::new("twice");
    let reg = Registry::core();
    scratch.file("under.layer.ron", r#"(format: 1, name: "under", role: Layer, entities: [(id: "lamp", name: "a lamp", parts: {})])"#);
    let root = |entities: &str, over: &str| {
        format!(
            r#"(format: 1, name: "s", role: Scene, layers: [File("under.layer.ron")],
                defs: {{ "world": {{ "main": () }}, "material": {{ "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) }},
                        "layer": {{ "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) }} }},
                entities: [(id: "start", parts: {{ "Spawn": () }}), {entities}], over: (entities: {{ {over} }}))"#
        )
    };
    let twice = said(Scene::read(&scratch.file("s.scene.ron", &root("(id: \"lamp\", parts: {})", "")), &reg, &Overrides::default()));
    assert!(twice.contains("the entity \"lamp\" is defined twice: in"), "{twice}");
    assert!(twice.contains("under.layer.ron and in") && twice.ends_with("s.scene.ron"), "{twice}");

    let scene = Scene::read(&scratch.file("s.scene.ron", &root("", "\"ghost\": (name: Some(\"nobody\"), parts: { \"Sun\": () })")), &reg, &Overrides::default()).unwrap();
    let notes: Vec<&str> = scene.notes().iter().map(|n| n.0.as_str()).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].ends_with("s.scene.ron: changes the entity \"ghost\", which nothing under it defines: dropped"), "{notes:?}");
    // no row, no entity, no sun of its making
    assert!(scene.stage().entity("ghost").is_none() && scene.id("ghost").is_none());
    assert_eq!(scene.world().len(), 2);
    assert_eq!(scene.list().map(|row| row.id.0.as_str()).collect::<Vec<_>>(), ["lamp", "start"]);
    assert_eq!(scene.world().read::<Name>().iter().count(), 2);

    // two labels that come to one number are two things all the same,
    // and are told so (there are none such to hand: the stage is asked
    // with two rows whose ids are made the same number by hand)
    let a = IdText("lamp".into()).id().unwrap();
    assert_eq!(IdText::of(a).id().unwrap(), a);
    let same = said(Scene::read(&scratch.file("s.scene.ron", &root(&format!("(id: \"{}\", parts: {{}})", IdText::of(a)), "")), &reg, &Overrides::default()));
    assert!(same.contains("come to one number") && same.contains("under.layer.ron") && same.contains("s.scene.ron"), "{same}");
}

// ---------------------------------------------------------------- the scene's world

/// The world a stage's rows make: an entity a row, found by its id, with
/// its parts as components; where each is with what it stands on
/// reckoned in; and what cannot be stood on.
#[test]
fn the_scenes_world_is_its_rows() {
    let scratch = Scratch::new("world");
    let scene = yard_in(&scratch);
    let world = scene.world();
    // every row is an entity, found by its id and by no other
    assert_eq!(world.len(), 11);
    for row in scene.list() {
        let e = world.by_id(row.number).unwrap_or_else(|| panic!("{} is no entity", row.id));
        assert_eq!(world.get::<Name>(e).unwrap().0, row.name);
        assert_eq!(*world.get::<Id>(e).unwrap(), row.number);
        assert_eq!(row.number, row.id.id().unwrap());
        assert_eq!(scene.id_text(row.number), Some(row.id));
        assert!(!row.generated && row.in_use && row.layer.ends_with("yard.scene.ron"));
    }
    assert_eq!(scene.id("nobody"), None);
    let rows: Vec<(String, Vec<&str>)> = scene.list().map(|row| (row.id.0.clone(), row.kinds)).collect();
    assert_eq!(rows[3], ("lantern".to_string(), vec!["Transform", "Light", "Emitter"]));
    // its parts of the kinds this build knows are components of their own types ...
    let (post, lantern) = (scene.id("post").unwrap(), scene.id("lantern").unwrap());
    assert_eq!(scene.typed::<Emitter>(lantern).unwrap().effect, "embers");
    assert_eq!(scene.typed::<Transform>(lantern).unwrap().at, [0.0, 3.1, 0.0]);
    assert_eq!(*scene.typed::<Sun>(scene.id("sun").unwrap()).unwrap(), Sun { azimuth_deg: 220.0, elevation_deg: 28.0, ..Sun::default() });
    assert!(scene.typed::<Emitter>(post).is_none());
    // ... and what the store says the lantern is made of, as files name kinds:
    let kinds: Vec<&str> = world.kinds_of(world.by_id(lantern).unwrap()).into_iter().filter_map(|name| scene.registry().part_of_type(name)).collect();
    assert_eq!(kinds, ["Emitter", "Light", "Transform"]);
    assert_eq!(scene.typed::<Light>(lantern).unwrap().radius_m, 12.0);
    assert_eq!(scene.get(&entity("lantern"), "Light").unwrap().text(), "(color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 12.0)");

    // The lantern stands on its post: where it is, is the post's place
    // and its own, added.
    let (e_post, e_lantern) = (world.by_id(post).unwrap(), world.by_id(lantern).unwrap());
    assert_eq!(world.get::<Parent>(e_lantern).unwrap().0, e_post);
    assert!(world.get::<Parent>(e_post).is_none());
    assert_eq!(world.get::<WorldTransform>(e_lantern).unwrap().at.map(f64::to_bits), [515.0 + 0.0, 32.0 + 3.1, 507.0 + 0.0f64].map(f64::to_bits));
    assert_eq!(world.get::<WorldTransform>(e_post).unwrap().at, [515.0, 32.0, 507.0]);
    // every field of a row, the ones it leaves to its kind among them
    assert_eq!(scene.get(&entity("lantern"), "Transform").unwrap().text(), "(at: (0.0, 3.1, 0.0), rot: None, scale: 1.0)");
    assert_eq!(scene.get(&Target::Def("world".into(), "main".into()), "").unwrap().get("far").unwrap().get_ron(), "None");
    assert!(scene.get(&entity("lantern"), "Sun").is_none() && scene.get(&entity("nobody"), "Sun").is_none());
    assert_eq!(scene.defs("effect").map(|(name, _)| name).collect::<Vec<_>>(), ["embers"]);

    // The yard's two views: where a session starts, and the one from the gate.
    assert_eq!(*scene.start(), Start { at: [505.0, 33.7, 503.0], yaw_deg: 30.0, pitch_deg: -4.0, fov_deg: 60.0 });
    assert_eq!(scene.view("gate.view").unwrap(), Some(Start { at: [498.0, 33.7, 512.0], yaw_deg: 0.0, pitch_deg: -4.0, fov_deg: 60.0 }));
    assert_eq!((scene.view("post").unwrap(), scene.view("nobody").unwrap()), (None, None));
    assert!(scene.tour().unwrap().is_empty());
}

/// A thing on a thing that is turned, a thing that is off and what
/// stands on it, a tour - and what a stage refuses: a parent that is not
/// there, and a ring of things each on the next, both rows named.
#[test]
fn what_stands_on_what() {
    let scratch = Scratch::new("stands");
    let reg = Registry::core();
    let open = |entities: &str| {
        let text = format!(
            r#"(format: 1, name: "s", role: Scene,
                defs: {{ "world": {{ "main": () }}, "material": {{ "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) }},
                        "layer": {{ "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) }},
                        "effect": {{ "smoke": () }} }},
                entities: [(id: "start", parts: {{ "Spawn": () }}), {entities}])"#
        );
        Scene::read(&scratch.file("s.scene.ron", &text), &reg, &Overrides::default())
    };
    let scene = open(
        r#"(id: "cart", parts: { "Transform": (at: (100.0, 10.0, 100.0), rot: Yaw(90.0), scale: 2.0) }),
           (id: "seat", parent: Some("cart"), parts: { "Transform": (at: (1.0, 0.5, 0.0)) }),
           (id: "eye", parent: Some("seat"), parts: { "Transform": (at: (0.0, 1.0, 0.0), rot: YawPitch(0.0, -10.0)), "View": (fov_deg: 50.0),
                 "Tour": (order: 2, stay_s: 4.0, caption: "from the seat") }),
           (id: "shed", off: true, parts: { "Transform": (at: (5.0, 0.0, 5.0)) }),
           (id: "stove", parent: Some("shed"), parts: { "Emitter": (effect: "smoke") }),
           (id: "first", parts: { "Transform": (at: (1.0, 2.0, 3.0), rot: YawPitch(45.0, 5.0)), "Tour": (order: 1, on_foot: true, caption: "first") })"#,
    )
    .unwrap();
    let placed = |id: &str| *scene.world().get::<WorldTransform>(scene.world().by_id(scene.id(id).unwrap()).unwrap()).unwrap();
    let close = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-4);
    // the cart is turned a quarter round and twice its size: its seat,
    // a metre ahead of it, is two metres to its +z; the eye on the seat
    // is two metres over that
    assert!(close(placed("seat").at, [100.0, 11.0, 102.0]), "{:?}", placed("seat").at);
    assert!(close(placed("eye").at, [100.0, 13.0, 102.0]), "{:?}", placed("eye").at);
    assert_eq!(placed("eye").scale, 2.0);
    // ... and looks where the cart's turn and its own leave it looking
    let view = scene.view("eye").unwrap().unwrap();
    assert!((view.yaw_deg - 90.0).abs() < 1e-3 && (view.pitch_deg + 10.0).abs() < 1e-3 && view.fov_deg == 50.0, "{view:?}");
    // a view on nothing that is turned looks as it was written, to the bit
    assert_eq!(scene.view("first").unwrap(), None);
    let tour = scene.tour().unwrap();
    assert_eq!(tour.iter().map(|stop| stop.caption.as_str()).collect::<Vec<_>>(), ["first", "from the seat"]);
    assert_eq!((tour[0].pos, tour[0].yaw_deg, tour[0].pitch_deg, tour[0].on_foot), ([1.0, 2.0, 3.0], 45.0, 5.0, true));
    assert!(close(tour[1].pos, [100.0, 13.0, 102.0]) && tour[1].stay_s == 4.0);

    // What is off is out of use, and so is what stands on it: both are
    // entities still, marked, and nothing is made of what they carry.
    let off = |id: &str| scene.world().get::<Off>(scene.world().by_id(scene.id(id).unwrap()).unwrap()).is_some();
    assert_eq!([off("shed"), off("stove"), off("cart"), off("eye")], [true, true, false, false]);
    let rows: Vec<(bool, bool)> = scene.list().filter(|row| ["shed", "stove"].contains(&row.id.0.as_str())).map(|row| (row.off, row.in_use)).collect();
    assert_eq!(rows, [(true, false), (false, false)]);
    assert!(scene.effects().emitters.is_empty() && scene.emitters().is_empty());
    assert_eq!(scene.effects().particle_effects.len(), 1);

    // A parent that is not there.
    let gone = said(open(r#"(id: "lantern", parent: Some("pots"), parts: {}), (id: "post", parts: {})"#));
    assert!(gone.contains("the entity \"lantern\"") && gone.contains("s.scene.ron) stands on \"pots\", and there is no such entity - did you mean \"post\"?"), "{gone}");
    // A ring: of two, of three, and of one.
    let ring = said(open(r#"(id: "a", parent: Some("b"), parts: {}), (id: "b", parent: Some("a"), parts: {})"#));
    assert!(ring.contains("the entities \"a\" (") && ring.contains(") and \"b\" (") && ring.contains("stand on one another in a ring"), "{ring}");
    let ring = said(open(r#"(id: "a", parent: Some("b"), parts: {}), (id: "b", parent: Some("c"), parts: {}), (id: "c", parent: Some("a"), parts: {}), (id: "d", parent: Some("a"), parts: {})"#));
    assert!(ring.contains("\"a\" (") && ring.contains("\"b\" (") && ring.contains("\"c\" (") && !ring.contains("\"d\""), "{ring}");
    assert!(said(open(r#"(id: "a", parent: Some("a"), parts: {})"#)).contains("in a ring: \"a\" on \"a\""));
}

// ---------------------------------------------------------------- changes

/// The layer changes are written to, as its file would be written now.
fn target_text(scene: &Scene) -> String {
    scene.stack().layers()[scene.stack().target()].text(Some(scene.registry()))
}

/// A change, and then what undoes it: the stage and the file's bytes are
/// what they were; and what does it again brings back what it did. The
/// text of the target layer as the change left it is handed back.
fn there_and_back(scene: &mut Scene, file: &Path, change: Change) -> String {
    let (stage, text, bytes) = (scene.stage().clone(), target_text(scene), std::fs::read(file).unwrap());
    let what = format!("{change:?}");
    let undo = scene.apply(change).unwrap_or_else(|e| panic!("{what}: {e:#}"));
    let (changed_stage, changed) = (scene.stage().clone(), target_text(scene));
    assert_ne!(changed, text, "{what}: it changed nothing of the layer");
    scene.save().unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), changed, "{what}");
    // what was written reads back as the stage it was written from
    let read = Scene::read(file, scene.registry(), &Overrides::default()).unwrap_or_else(|e| panic!("{what}: written, it does not read: {e:#}"));
    assert_eq!(read.stage(), &changed_stage, "{what}");

    let redo = scene.apply(undo.clone()).unwrap_or_else(|e| panic!("{what}, undone: {e:#}"));
    assert_eq!(scene.stage(), &stage, "{what}, undone");
    assert_eq!(target_text(scene), text, "{what}, undone");
    scene.save().unwrap();
    assert_eq!(std::fs::read(file).unwrap(), bytes, "{what}, undone");

    let undo_again = scene.apply(redo).unwrap();
    assert_eq!((scene.stage(), target_text(scene)), (&changed_stage, changed.clone()), "{what}, done again");
    assert_eq!(undo_again, undo, "{what}");
    scene.apply(undo_again).unwrap();
    assert_eq!((scene.stage(), target_text(scene)), (&stage, text), "{what}, undone again");
    scene.save().unwrap();
    assert_eq!(std::fs::read(file).unwrap(), bytes, "{what}, undone again");
    changed
}

/// Every kind of change to a thing the layer being written defines: it
/// is written where the thing is, and undone to the byte.
#[test]
fn a_change_and_what_undoes_it_leave_nothing_behind() {
    let scratch = Scratch::new("changes");
    let mut scene = yard_in(&scratch);
    let file = scratch.0.join("yard.scene.ron");
    let s = &mut scene;
    let set = |target: Target, kind: &str, field: &str, value: Option<&str>| Change::Set { target, kind: kind.into(), field: field.into(), value: value.map(|v| raw(v).unwrap()) };

    // Add: the last of the layer's entities.
    let brazier = Record::new("brazier", "a brazier").with(&Transform { at: [500.0, 32.0, 500.0], ..Transform::default() }).unwrap();
    let text = there_and_back(s, &file, Change::Add(brazier.clone()));
    assert!(text.contains("        }),\n        (id: \"brazier\", name: \"a brazier\", parts: { \"Transform\": (at: (500.0, 32.0, 500.0), rot: None, scale: 1.0) }),\n    ],\n"), "{text}");
    // Remove: from the middle, and put back where it stood.
    let text = there_and_back(s, &file, Change::Remove(IdText("gate.view".into())));
    assert!(!text.contains("(id: \"gate.view\""));
    let text = there_and_back(s, &file, Change::Remove(IdText("sun".into())));
    assert!(!text.contains("\"sun\""));
    // Define, into a table there is and into one there is not; Undefine, the only row of a table.
    let text = there_and_back(s, &file, Change::Define { kind: "effect".into(), name: "sparks".into(), fields: fields("(burst: 40, on_hit: Some((\"embers\", 1)))") });
    assert!(text.contains("            \"embers\": (shape: Sphere(0.1)") && text.contains("),\n            \"sparks\": (burst: 40, on_hit: Some((\"embers\", 1))),\n        },"), "{text}");
    let text = there_and_back(s, &file, Change::Define { kind: "gas".into(), name: "steam".into(), fields: fields("(rise: 2.5)") });
    assert!(text.contains("        \"gas\": {\n            \"steam\": (rise: 2.5),\n        },\n    },\n    entities: ["), "{text}");
    let text = there_and_back(s, &file, Change::Undefine { kind: "body".into(), name: "yard:crate".into() });
    assert!(!text.contains("\"body\""));
    // Set: a field that is there, one that is not, one taken away; of a definition; in a part the entity has not.
    let text = there_and_back(s, &file, set(entity("sun"), "Sun", "azimuth_deg", Some("90.0")));
    assert!(text.contains("\"Sun\": (azimuth_deg: 90.0, elevation_deg: 28.0)"));
    let text = there_and_back(s, &file, set(entity("sun"), "Sun", "intensity", Some("  2.5 ")));
    assert!(text.contains("\"Sun\": (azimuth_deg: 220.0, elevation_deg: 28.0, intensity: 2.5)"));
    let text = there_and_back(s, &file, set(entity("sun"), "Sun", "azimuth_deg", None));
    assert!(text.contains("\"Sun\": (elevation_deg: 28.0)"));
    let text = there_and_back(s, &file, set(entity("start"), "Transform", "at", None));
    assert!(text.contains("\"Transform\": (rot: YawPitch(30.0, -4.0)),"));
    let text = there_and_back(s, &file, set(Target::Def("effect".into(), "embers".into()), "", "rate", Some("48.0")));
    assert!(text.contains("\"embers\": (shape: Sphere(0.1), rate: 48.0, life_s"));
    let text = there_and_back(s, &file, set(Target::Def("sim".into(), "rubble".into()), "", "after_s", Some("3.0")));
    assert!(text.contains("\"rubble\": (after_s: 3.0),"));
    let text = there_and_back(s, &file, set(entity("post"), "Emitter", "effect", Some("\"embers\"")));
    assert!(text.contains("(id: \"post\", name: \"lantern post\", parts: {\n            \"Transform\": (at: (515.0, 32.0, 507.0)),\n            \"Placed\": (model: \"yard:post\", layer: \"props\"),\n            \"Emitter\": (effect: \"embers\"),\n        }),"), "{text}");
    // SetPart: a part given, a part given in place of what it was, a part
    // taken away from the middle (and put back there); of a kind no build
    // reads; a definition's row given whole.
    let part = |target: Target, kind: &str, text: Option<&str>| Change::SetPart { target, kind: kind.into(), fields: text.map(fields) };
    let text = there_and_back(s, &file, part(entity("gate.view"), "Tour", Some("(order: 1, caption: \"the gate\")")));
    assert!(text.contains("            \"View\": (fov_deg: 60.0),\n            \"Tour\": (order: 1, caption: \"the gate\"),\n        }),"), "{text}");
    let text = there_and_back(s, &file, part(entity("start"), "Transform", Some("(at: (1.0, 2.0, 3.0))")));
    assert!(text.contains("            \"Transform\": (at: (1.0, 2.0, 3.0)),\n            \"View\": (fov_deg: 60.0),\n            \"Spawn\": (),"), "{text}");
    let text = there_and_back(s, &file, part(entity("lantern"), "Light", None));
    assert!(text.contains("            \"Transform\": (at: (0.0, 3.1, 0.0)),\n            \"Emitter\": (effect: \"embers\"),"), "{text}");
    let text = there_and_back(s, &file, part(entity("lantern"), "Light", Some("(intensity: 800.0)")));
    assert!(text.contains("            \"Light\": (intensity: 800.0),\n            \"Emitter\""), "{text}");
    let text = there_and_back(s, &file, part(Target::Def("material".into(), "water".into()), "", Some("(id: 4, look: Clear(scatter: (0.1, 0.1, 0.1), absorb: (1.0, 1.0, 1.0), f0: 0.04))")));
    assert!(text.contains("\"water\": (id: 4, look: Clear(scatter: (0.1, 0.1, 0.1), absorb: (1.0, 1.0, 1.0), f0: 0.04)),"));
    // Rename, Reparent, SetOff.
    let text = there_and_back(s, &file, Change::Rename { id: IdText("post".into()), name: "the post".into() });
    assert!(text.contains("(id: \"post\", name: \"the post\", parts:"));
    let text = there_and_back(s, &file, Change::Reparent { id: IdText("gate.view".into()), parent: Some(IdText("post".into())) });
    assert!(text.contains("(id: \"gate.view\", name: \"from the gate\", parent: Some(\"post\"), parts: {"));
    let text = there_and_back(s, &file, Change::Reparent { id: IdText("lantern".into()), parent: None });
    assert!(text.contains("(id: \"lantern\", name: \"lantern\", parts: {"));
    let text = there_and_back(s, &file, Change::SetOff { target: entity("post"), off: true });
    assert!(text.contains("(id: \"post\", name: \"lantern post\", off: true, parts:"));
    let text = there_and_back(s, &file, Change::SetOff { target: Target::Def("sim".into(), "liquids".into()), off: true });
    assert!(text.contains("    over: (\n        hide: {\n            \"sim\": [\"liquids\"],\n        },\n    ),\n    extra: {"), "{text}");
    // Group: several as one - a thing added, changed and stood on another, and one that was there taken away.
    let group = Change::Group(vec![
        Change::Add(Record::new("stove", "a stove")),
        set(entity("stove"), "Emitter", "effect", Some("\"embers\"")),
        Change::Reparent { id: IdText("stove".into()), parent: Some(IdText("post".into())) },
        Change::Remove(IdText("gate.view".into())),
        set(entity("sun"), "Sun", "azimuth_deg", Some("10.0")),
        set(entity("sun"), "Sun", "azimuth_deg", Some("20.0")),
    ]);
    let text = there_and_back(s, &file, group);
    assert!(text.contains("(id: \"stove\", name: \"a stove\", parent: Some(\"post\"), parts: { \"Emitter\": (effect: \"embers\") }),\n    ],") && text.contains("azimuth_deg: 20.0") && !text.contains("(id: \"gate.view\""), "{text}");

    // (two taken out of the middle, neither of them the last: each is
    // put back where it stood, which is not where the other left it)
    let text = there_and_back(s, &file, Change::Group(vec![Change::Remove(IdText("sun".into())), Change::Remove(IdText("lantern".into()))]));
    assert!(!text.contains("(id: \"sun\"") && !text.contains("(id: \"lantern\""));

    // What does not hold changes nothing: the stage and the layer are as
    // they were, and so is whether the layer wants writing.
    let (stage, text) = (scene.stage().clone(), target_text(&scene));
    scene.save().unwrap();
    let refused: Vec<(Change, &str)> = vec![
        (Change::Add(Record::new("sun", "another sun")), "there is an entity \"sun\" already"),
        (Change::Add(Record::new("#short", "")), "thirteen characters"),
        (Change::Remove(IdText("nobody".into())), "there is no entity \"nobody\""),
        // (the lantern stands on it)
        (Change::Remove(IdText("post".into())), "stands on \"post\", and there is no such entity"),
        (Change::Reparent { id: IdText("post".into()), parent: Some(IdText("lantern".into())) }, "stand on one another in a ring"),
        (Change::Reparent { id: IdText("post".into()), parent: Some(IdText("nobody".into())) }, "there is no such entity"),
        (set(entity("sun"), "Sun", "azimuth", Some("1.0")), "a Sun has no field \"azimuth\""),
        (set(entity("sun"), "Sun", "azimuth_deg", Some("\"south\"")), "the entity \"sun\", its Sun"),
        (set(entity("lantern"), "Sun", "azimuth_deg", Some("1.0")), "2 entities carry a Sun"),
        (Change::Define { kind: "effect".into(), name: "embers".into(), fields: fields("()") }, "there is a effect \"embers\" already"),
        (Change::Define { kind: "effect".into(), name: "x".into(), fields: fields("(colour: 1)") }, "a effect has no field \"colour\""),
        (Change::Undefine { kind: "effect".into(), name: "sparks".into() }, "there is none"),
        (Change::Undefine { kind: "material".into(), name: "oak".into() }, "body \"yard:crate\" is of the material \"oak\""),
        (Change::SetPart { target: entity("post"), kind: "View".into(), fields: None }, "has no View to take away"),
        (Change::SetOff { target: Target::Def("sim".into(), "gases".into()), off: true }, "no sim \"gases\" in use"),
        (Change::SetOff { target: Target::Def("sim".into(), "rubble".into()), off: false }, "is not put out of use by the layer being written"),
        (Change::Group(vec![Change::Rename { id: IdText("post".into()), name: "renamed".into() }, Change::Remove(IdText("nobody".into()))]), "there is no entity \"nobody\""),
    ];
    for (change, why) in refused {
        let what = format!("{change:?}");
        let e = said(scene.apply(change));
        assert!(e.contains(why), "{what}: {e}");
        assert_eq!((scene.stage(), target_text(&scene)), (&stage, text.clone()), "{what}");
        assert_eq!(scene.save().unwrap(), Vec::<PathBuf>::new(), "{what}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), yard_text());
}

/// A change to a thing a weaker layer defines - one kept by hand - is
/// laid over it from the layer being written: the one field, so that the
/// rest of the row still comes through from where it is defined. Such a
/// thing is put out of use from here, not taken away.
#[test]
fn a_change_to_what_another_layer_defines_is_laid_over_it() {
    let scratch = Scratch::new("over");
    let base = r#"// kept by hand
(format: 1, name: "base", role: Defs,
 defs: { "world": { "main": () }, "material": { "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) },
         "layer": { "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) },
         "effect": { "smoke": (rate: 5.0), "dust": () }, "recipe": { "bread": (flour: 3) } },
 entities: [
    (id: "start", name: "start", parts: { "Spawn": (), "View": () }),
    (id: "sun", name: "sun", parts: { "Sun": (azimuth_deg: 90.0, elevation_deg: 40.0) }),
    (id: "stove", name: "a stove", parts: { "Transform": (at: (1.0, 2.0, 3.0)), "Emitter": (effect: "smoke", scale: 2.0), "Extension": (a: 1, b: 2) }),
 ])"#;
    scratch.file("base.defs.ron", base);
    let file = scratch.file("s.scene.ron", "(\n    format: 1,\n    name: \"s\",\n    role: Scene,\n    layers: [\n        File(\"base.defs.ron\"),\n    ],\n)\n");
    let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default()).unwrap();
    let s = &mut scene;
    let set = |target: Target, kind: &str, field: &str, value: Option<&str>| Change::Set { target, kind: kind.into(), field: field.into(), value: value.map(|v| raw(v).unwrap()) };
    let part = |target: Target, kind: &str, text: Option<&str>| Change::SetPart { target, kind: kind.into(), fields: text.map(fields) };

    let text = there_and_back(s, &file, set(entity("sun"), "Sun", "azimuth_deg", Some("120.0")));
    assert!(text.ends_with("    over: (\n        entities: {\n            \"sun\": (parts: { \"Sun\": (azimuth_deg: 120.0) }),\n        },\n    ),\n)\n"), "{text}");
    let text = there_and_back(s, &file, set(Target::Def("effect".into(), "smoke".into()), "", "burst", Some("12")));
    assert!(text.ends_with("    over: (\n        defs: {\n            \"effect\": {\n                \"smoke\": (burst: 12),\n            },\n        },\n    ),\n)\n"), "{text}");
    // a part given whole from here says every field of its kind: what is
    // under it is covered whatever it says, now or later
    let text = there_and_back(s, &file, part(entity("stove"), "Emitter", Some("(effect: \"dust\")")));
    assert!(text.contains("\"stove\": (parts: { \"Emitter\": (effect: \"dust\", scale: 1.0, follow_m: 0.0, ride_m: 0.0) }),"), "{text}");
    let text = there_and_back(s, &file, part(entity("stove"), "Emitter", None));
    assert!(text.contains("\"stove\": (without: [\"Emitter\"]),"), "{text}");
    let text = there_and_back(s, &file, part(entity("sun"), "Wind", Some("(strength: 2.0)")));
    assert!(text.contains("\"sun\": (parts: { \"Wind\": (direction: (1.0, 0.0), strength: 2.0, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0) }),"), "{text}");
    let text = there_and_back(s, &file, part(Target::Def("effect".into(), "dust".into()), "", Some("(rate: 9.0)")));
    assert!(text.contains("\"dust\": (shape: Point, snap: None, snap_reach_m: 0.0, rate: 9.0, "), "{text}");
    let text = there_and_back(s, &file, Change::Rename { id: IdText("stove".into()), name: "the stove".into() });
    assert!(text.contains("\"stove\": (name: Some(\"the stove\")),"));
    let text = there_and_back(s, &file, Change::Reparent { id: IdText("stove".into()), parent: Some(IdText("sun".into())) });
    assert!(text.contains("\"stove\": (parent: Some(Some(\"sun\"))),"));
    let text = there_and_back(s, &file, Change::SetOff { target: entity("stove"), off: true });
    assert!(text.contains("\"stove\": (off: Some(true)),"));
    let text = there_and_back(s, &file, Change::SetOff { target: Target::Def("effect".into(), "dust".into()), off: true });
    assert!(text.contains("        hide: {\n            \"effect\": [\"dust\"],\n        },"), "{text}");
    // several fields of several things, set and taken back one by one:
    // what is left over a thing is what was not taken back
    let both = Change::Group(vec![set(entity("sun"), "Sun", "azimuth_deg", Some("1.0")), set(entity("sun"), "Sun", "radius", Some("0.02")), set(entity("stove"), "Transform", "scale", Some("2.0"))]);
    let text = there_and_back(s, &file, both.clone());
    assert!(text.contains("\"sun\": (parts: { \"Sun\": (azimuth_deg: 1.0, radius: 0.02) }),\n            \"stove\": (parts: { \"Transform\": (scale: 2.0) }),"), "{text}");
    scene.apply(both).unwrap();
    scene.apply(set(entity("sun"), "Sun", "azimuth_deg", None)).unwrap();
    assert!(target_text(&scene).contains("\"sun\": (parts: { \"Sun\": (radius: 0.02) }),\n            \"stove\""));
    // (the field under it comes through again)
    assert_eq!(scene.typed::<Sun>(scene.id("sun").unwrap()).unwrap().azimuth_deg, 90.0);
    scene.apply(set(entity("sun"), "Sun", "radius", None)).unwrap();
    scene.apply(set(entity("stove"), "Transform", "scale", None)).unwrap();
    assert_eq!(target_text(&scene), std::fs::read_to_string(&file).unwrap());

    // Not from here: a thing of another layer taken away; a part of a
    // kind no build reads given whole, with a field of it left out.
    for (change, why) in [
        (Change::Remove(IdText("stove".into())), "base.defs.ron, which is not the layer being written"),
        (Change::Undefine { kind: "effect".into(), name: "smoke".into() }, "it is defined in"),
        (part(entity("stove"), "Extension", Some("(a: 5)")), "has to say every field it has (it leaves out \"b\")"),
        (part(Target::Def("recipe".into(), "bread".into()), "", Some("(flour: 4)")), "is given whole only in the layer that defines it"),
    ] {
        let e = said(scene.apply(change));
        assert!(e.contains(why), "{e}");
    }
    scene.apply(part(entity("stove"), "Extension", Some("(a: 5, b: 6, c: 7)"))).unwrap();
    assert_eq!(scene.get(&entity("stove"), "Extension").unwrap().text(), "(a: 5, b: 6, c: 7)");
    // the file kept by hand is as it was, whatever was done
    scene.save().unwrap();
    assert_eq!(scratch.read("base.defs.ron"), base);
}

// ---------------------------------------------------------------- effects and environment, by version

/// The yard's effects are its rows: an effect, and the lantern that
/// emits it from where it stands on its post.
#[test]
fn the_yards_effects_are_its_rows() {
    let scratch = Scratch::new("effects");
    let scene = yard_in(&scratch);
    let effects = scene.effects();
    assert_eq!((effects.particle_effects.len(), effects.emitters.len(), effects.particle_kinds.len()), (1, 1, 0));
    assert_eq!(effects.effect_named("embers"), Some(0));
    assert_eq!(format!("{:?}", effects.emitters[0]), format!("{:?}", engine::Emitter::at(0, [515.0, 35.1, 507.0])));
    assert_eq!(scene.emitters(), &[Some(IdText("lantern".into()))]);
    assert_eq!((scene.effects_version(), scene.env_version()), (1, 1));
    let (version, lamps) = scene.local_lights();
    assert_eq!((version, lamps.len()), (1, 1));
    assert_eq!((lamps[0].position, lamps[0].intensity), ([515.0, 35.1, 507.0], 60.0));
    assert_eq!(scene.bounds("lantern"), Some(Bounds { lo: [503., 23.1, 495.], hi: [527., 47.1, 519.] }));
}

#[test]
fn generated_lights_survive_authoring_and_stay_out_of_the_file() -> Result<()> {
    let scratch = Scratch::new("lamp-window");
    let mut scene = yard_in(&scratch);
    let (base, lamps) = scene.local_lights();
    let authored = lamps[0];
    let mut extra = authored;
    extra.position[0] += 100.;
    scene.set_generated_lights(&[extra])?;
    scene.set_generated_lights(&[extra])?;
    assert_eq!(scene.local_lights(), (base + 1, &[authored, extra][..]));
    assert!(scene.save()?.is_empty());

    let mut broken = extra;
    broken.radius_m = f32::NAN;
    assert!(scene.set_generated_lights(&[extra, broken]).is_err());
    assert_eq!(scene.local_lights(), (base + 1, &[authored, extra][..]));
    let toggle = scene.apply(Change::SetOff { target: entity("lantern"), off: true })?;
    assert_eq!(scene.local_lights().1, &[extra]);
    scene.apply(toggle)?;
    assert_eq!(scene.local_lights().1, &[authored, extra]);
    let lamp = scene.id("lantern").unwrap();
    let mut light = scene.typed::<Light>(lamp).unwrap().clone();
    light.intensity = 32.;
    scene.set(lamp, &light)?;
    assert_eq!(scene.local_lights().1[0].intensity, 32.);
    assert_eq!(scene.local_lights().1[1], extra);
    scene.set_generated_lights(&[])?;
    assert_eq!(scene.local_lights().1.len(), 1);
    Ok(())
}

/// Effects and environment are made again when rows they are made of
/// change, and counted when they are; a change to anything else leaves
/// both as they were. What each change costs whoever runs the scene is
/// kept for them.
#[test]
fn effects_and_environment_follow_their_rows() {
    let scratch = Scratch::new("versions");
    let mut scene = yard_in(&scratch);
    let set = |target: Target, kind: &str, field: &str, value: &str| Change::Set { target, kind: kind.into(), field: field.into(), value: Some(raw(value).unwrap()) };
    let versions = |scene: &Scene| (scene.effects_version(), scene.env_version());
    assert!(scene.drain().is_empty());

    // A rename and a second view moving have no lighting cost.
    scene.apply(Change::Rename { id: IdText("lantern".into()), name: "the lantern".into() }).unwrap();
    scene.apply(set(entity("gate.view"), "Transform", "at", "(400.0, 33.7, 512.0)")).unwrap();
    assert_eq!((versions(&scene), scene.drain()), ((1, 1), vec![]));
    scene.apply(set(entity("lantern"), "Light", "intensity", "5.0")).unwrap();
    let (version, lamps) = scene.local_lights();
    assert_eq!((version, lamps[0].intensity), (2, 5.0));
    assert_eq!(scene.drain(), vec![Cost::Effects]);
    // the emitter: the effects
    scene.apply(set(entity("lantern"), "Emitter", "scale", "3.0")).unwrap();
    assert_eq!((versions(&scene), scene.effects().emitters[0].scale, scene.drain()), ((3, 1), 3.0, vec![Cost::Effects]));
    // the effect it emits
    scene.apply(set(Target::Def("effect".into(), "embers".into()), "", "rate", "48.0")).unwrap();
    assert_eq!((versions(&scene), scene.effects().particle_effects[0].rate), ((4, 1), 48.0));
    // what the emitter stands on, moved: the emitter is somewhere else
    scene.apply(set(entity("post"), "Transform", "at", "(520.0, 32.0, 500.0)")).unwrap();
    assert_eq!((versions(&scene), scene.effects().emitters[0].pos), ((5, 1), [520.0, 35.1, 500.0]));
    // ... put out of use: it emits nothing
    let undo = scene.apply(Change::SetOff { target: entity("post"), off: true }).unwrap();
    assert_eq!((versions(&scene), scene.effects().emitters.len(), scene.emitters().len()), ((6, 1), 0, 0));
    scene.apply(undo).unwrap();
    assert_eq!((versions(&scene), scene.effects().emitters.len()), ((7, 1), 1));
    assert_eq!(scene.drain(), vec![Cost::Effects, Cost::Boxes]);
    // the sun: the environment, and the clouds to be worked out again
    scene.apply(set(entity("sun"), "Sun", "azimuth_deg", "100.0")).unwrap();
    let direct = voxel_engine::atmosphere::Environment::with_sun_angles(100.0, 28.0);
    assert_eq!((versions(&scene), scene.env().sun_dir.to_array().map(f32::to_bits)), ((8, 2), direct.sun_dir.to_array().map(f32::to_bits)));
    assert_eq!(scene.drain(), vec![Cost::CloudBake]);
    // the start view's exposure: the environment alone; where it stands: neither
    scene.apply(set(entity("start"), "View", "exposure", "1.5")).unwrap();
    assert_eq!((versions(&scene), scene.env().exposure), ((8, 3), 1.5));
    scene.apply(set(entity("start"), "Transform", "at", "(1.0, 2.0, 3.0)")).unwrap();
    assert_eq!((versions(&scene), scene.start().at), ((8, 3), [1.0, 2.0, 3.0]));
    // air where there was none: the environment
    scene.apply(Change::Add(Record::new("air", "air").with(&crate::kinds::Air { haze: 0.0001, ..Default::default() }).unwrap())).unwrap();
    assert_eq!((versions(&scene), scene.env().haze), ((8, 4), 0.0001));
    // the same value said again is no other environment
    scene.apply(set(entity("air"), "Air", "haze", "0.0001")).unwrap();
    assert_eq!(versions(&scene), (8, 4));
    assert!(scene.drain().is_empty());

    // High ice clouds change lighting without invalidating the volume bake.
    assert_eq!(scene.env().cirrus, 0.);
    scene.apply(set(entity("air"), "Air", "cirrus", "0.5")).unwrap();
    assert_eq!((versions(&scene), scene.env().cirrus), ((8, 5), 0.5));
    scene.apply(set(entity("air"), "Air", "cirrus_offset_m", "(2400.0, -850.0)")).unwrap();
    assert_eq!((versions(&scene), scene.env().cirrus_offset_m), ((8, 6), [2400., -850.]));
    scene.apply(set(entity("air"), "Air", "ground_albedo", "(0.35, 0.3, 0.25)")).unwrap();
    assert_eq!((versions(&scene), scene.env().ground_albedo.to_array()), ((8, 7), [0.35, 0.3, 0.25]));
    assert!(scene.env().mist.is_none());
    let mist = "Some((center_m: (4000000.03125, 4.0, 2.0), radii_m: (18., 6., 20.), extinction: 0.002))";
    scene.apply(set(entity("air"), "Air", "mist", mist)).unwrap();
    let bank = scene.env().mist.unwrap();
    assert_eq!(versions(&scene), (8, 8));
    assert_eq!(bank.center.to_array(), [4_000_000.03125, 4., 2.]);
    assert_eq!((bank.radii.to_array(), bank.extinction), ([18., 6., 20.], 0.002));
    scene.apply(set(entity("air"), "Air", "mist", mist)).unwrap();
    assert_eq!(versions(&scene), (8, 8));
    scene.apply(set(entity("air"), "Air", "mist", "None")).unwrap();
    assert_eq!((versions(&scene), scene.env().mist), ((8, 9), None));
    assert_eq!(scene.env().ambient_gain.to_array(), [1.; 3]);
    scene.apply(set(entity("air"), "Air", "ambient_gain", "(1.1, 1.2, 1.3)")).unwrap();
    assert_eq!((versions(&scene), scene.env().ambient_gain.to_array()), ((8, 10), [1.1, 1.2, 1.3]));
    assert_eq!(scene.env().sky_tint.to_array(), [1.; 3]);
    scene.apply(set(entity("air"), "Air", "sky_tint", "(0.5, 1.0, 1.5)")).unwrap();
    assert_eq!((versions(&scene), scene.env().sky_tint.to_array()), ((8, 11), [0.5, 1., 1.5]));
    assert!(scene.drain().is_empty());

    // What decides voxels, and what the simulation is made of: the scene
    // is as its rows say, and what whoever runs it has to do is said.
    let turf = scene.materials().gpu_bytes().to_vec();
    scene.apply(set(Target::Def("material".into(), "turf".into()), "", "look", "Foliage(albedo: (0.2, 0.3, 0.1))")).unwrap();
    assert!(scene.materials().gpu_bytes() != turf.as_slice());
    assert_eq!(scene.drain(), vec![Cost::World]);
    scene.apply(set(Target::Def("material".into(), "oak".into()), "", "matter", "Solid(density: 900.0)")).unwrap();
    scene.apply(set(Target::Def("sim".into(), "rubble".into()), "", "after_s", "3.0")).unwrap();
    assert_eq!(scene.drain(), vec![Cost::Sim]);
    let sim = scene.simulation().unwrap().sim;
    assert_eq!(sim.world.resource::<voxel_sim::physics::Matters>().0[3].density, 900.0);
    assert_eq!(sim.world.resource::<voxel_sim::rubble::Settling>().after_s, 3.0);
    // (the ground asked for after its row changed is the row's)
    assert_eq!(scene.terrain().unwrap().unwrap().height_m(0.0, 0.0, 1.0), 32.0);
    scene.apply(set(Target::Def("layer".into(), "ground".into()), "", "is", "Generator(kind: \"core:flat\", with: (top_m: 40.0, surface: \"turf\"))")).unwrap();
    assert_eq!((scene.terrain().unwrap().unwrap().height_m(0.0, 0.0, 1.0), scene.drain()), (40.0, vec![Cost::World]));
}

/// A part set as its own type, as a thing dragged or a game sets it: the
/// scene's world, its stage and what is made of them follow, at once and
/// with no file touched; and what is then applied to the same part is
/// what the part is.
#[test]
fn a_part_set_as_its_own_type() {
    let scratch = Scratch::new("typed");
    let mut scene = yard_in(&scratch);
    let (post, lantern, sun) = (scene.id("post").unwrap(), scene.id("lantern").unwrap(), scene.id("sun").unwrap());
    let file_text = target_text(&scene);

    // the post dragged: the lantern on it goes with it, and its embers
    for step in 1..=20 {
        scene.set(post, &Transform { at: [515.0 + step as f64, 32.0, 507.0], ..Transform::default() }).unwrap();
    }
    assert_eq!(scene.typed::<Transform>(post).unwrap().at, [535.0, 32.0, 507.0]);
    let e = scene.world().by_id(lantern).unwrap();
    assert_eq!(scene.world().get::<WorldTransform>(e).unwrap().at, [535.0, 35.1, 507.0]);
    assert_eq!(scene.effects().emitters[0].pos, [535.0, 35.1, 507.0]);
    assert_eq!((scene.effects_version(), scene.env_version()), (21, 1));
    assert_eq!(scene.get(&entity("post"), "Transform").unwrap().get("at").unwrap().get_ron(), "(535.0, 32.0, 507.0)");
    // nothing is written, and nothing wants writing
    assert_eq!(target_text(&scene), file_text);
    assert_eq!(scene.save().unwrap(), Vec::<PathBuf>::new());
    // what was set in place is what composing every layer again comes to
    let (stage, emitter) = (scene.stage().clone(), format!("{:?}", scene.effects().emitters));
    scene.restage().unwrap();
    assert_eq!((scene.stage(), format!("{:?}", scene.effects().emitters)), (&stage, emitter));

    // the sun set: the environment, and the effects to be taken again
    // (their clouds are worked out for where the sun stands); a view
    // set: nothing of either
    scene.set(sun, &Sun { azimuth_deg: 10.0, ..Sun::default() }).unwrap();
    assert_eq!((scene.effects_version(), scene.env_version(), scene.env().sun_intensity), (22, 2, 1.75));
    scene.set(scene.id("gate.view").unwrap(), &View { fov_deg: 40.0, exposure: 2.0 }).unwrap();
    assert_eq!((scene.effects_version(), scene.env_version(), scene.view("gate.view").unwrap().unwrap().fov_deg), (22, 2, 40.0));
    // the start's own view set: its exposure is the environment's
    scene.set(scene.id("start").unwrap(), &View { fov_deg: 70.0, exposure: 2.0 }).unwrap();
    assert_eq!((scene.env_version(), scene.env().exposure, scene.start().fov_deg), (3, 2.0, 70.0));
    scene.set(scene.id("start").unwrap(), &Transform { at: [1.0, 2.0, 3.0], ..Transform::default() }).unwrap();
    assert_eq!(*scene.start(), Start { at: [1.0, 2.0, 3.0], yaw_deg: 0.0, pitch_deg: 0.0, fov_deg: 70.0 });
    // a part the entity had not is a part given: the stage is asked, and may refuse
    scene.set(post, &Emitter { effect: "embers".into(), ..Emitter::default() }).unwrap();
    assert_eq!(scene.emitters(), &[Some(IdText("post".into())), Some(IdText("lantern".into()))]);
    assert!(said(scene.set(post, &Sun::default())).contains("2 entities carry a Sun"));
    assert!(scene.typed::<Sun>(post).is_none());
    assert!(said(scene.set(Id(12345), &Sun::default())).contains("no entity of the number 12345"));

    // The drag let go: one change, written to the file, with the one
    // undoing - back to where the file had the post, not to anywhere it
    // was dragged through.
    let undo = scene.apply(Change::Set { target: entity("post"), kind: "Transform".into(), field: "at".into(), value: Some(raw("(540.0, 32.0, 507.0)").unwrap()) }).unwrap();
    assert_eq!(scene.typed::<Transform>(post).unwrap().at, [540.0, 32.0, 507.0]);
    assert!(target_text(&scene).contains("\"Transform\": (at: (540.0, 32.0, 507.0))"));
    let redo = scene.apply(undo).unwrap();
    assert_eq!(scene.typed::<Transform>(post).unwrap().at, [535.0, 32.0, 507.0], "what the drag left is over the file again");
    assert_eq!(target_text(&scene), file_text);
    scene.apply(redo).unwrap();
    assert_eq!(scene.effects().emitters[1].pos, [540.0, 35.1, 507.0]);
}

#[test]
fn closing_a_pose_preview_preserves_authored_rows_and_existing_live_components() -> Result<()> {
    let scratch = Scratch::new("restore-pose-preview");
    let mut scene = yard_in(&scratch);
    let post = scene.id("post").unwrap();
    let original = scene.typed::<Transform>(post).unwrap().clone();
    let mut live = original.clone();
    live.at[0] -= 4.;
    scene.set(post, &live)?;
    let preview = scene.begin_transform_preview(post)?;
    let baseline = target_text(&scene);
    let mut pose = live.clone();
    pose.at[0] += 2.;
    scene.set(post, &pose)?;
    // Another live component on the same entity survives a cancelled transform.
    let view = View { fov_deg: 43., exposure: 1.3 };
    scene.set(post, &view)?;
    preview.restore(&mut scene)?;
    assert_eq!(*scene.typed::<Transform>(post).unwrap(), live);
    assert_eq!(scene.typed::<View>(post).unwrap().fov_deg, 43.);
    assert_eq!(target_text(&scene), baseline);
    assert!(scene.save()?.is_empty());

    let preview = scene.begin_transform_preview(post)?;
    scene.set(post, &pose)?;
    let effect_revision = scene.effects_version();
    scene.take_placement_boxes();
    assert!(preview.commit_field(&mut scene, "missing").is_err());
    assert_eq!(*scene.typed::<Transform>(post).unwrap(), pose);
    let undo = preview.commit_field(&mut scene, "at")?;
    assert_eq!(scene.effects_version(), effect_revision);
    assert!(scene.take_placement_boxes().is_empty());
    assert_eq!(*scene.typed::<Transform>(post).unwrap(), pose);
    let redo = scene.apply(undo)?;
    assert_eq!(*scene.typed::<Transform>(post).unwrap(), live);
    assert_eq!(scene.typed::<View>(post).unwrap().fov_deg, 43.);
    assert_eq!(target_text(&scene), baseline);
    scene.apply(redo)?;
    assert_eq!(*scene.typed::<Transform>(post).unwrap(), pose);

    let id = IdText("empty-preview-target".into());
    let empty = id.id()?;
    scene.apply(Change::Add(Record::new(&id.0, "Empty")))?;
    assert!(scene.typed::<Transform>(empty).is_none());
    let preview = scene.begin_transform_preview(empty)?;
    scene.set(empty, &pose)?;
    preview.restore(&mut scene)?;
    assert!(scene.typed::<Transform>(empty).is_none());
    let preview = scene.begin_transform_preview(empty)?;
    scene.set(empty, &pose)?;
    let undo = preview.commit_field(&mut scene, "at")?;
    assert_eq!(*scene.typed::<Transform>(empty).unwrap(), pose);
    let redo = scene.apply(undo)?;
    assert!(scene.typed::<Transform>(empty).is_none());
    scene.apply(redo)?;
    assert_eq!(*scene.typed::<Transform>(empty).unwrap(), pose);
    Ok(())
}

/// Where each emitter has gone when the effects are made again: what the
/// engine's particles are told, so that each keeps what it was in the
/// middle of.
#[test]
fn emitters_are_followed_from_one_making_to_the_next() {
    let scratch = Scratch::new("emitters");
    let mut scene = yard_in(&scratch);
    for (id, at) in [("brazier", [500.0, 32.5, 500.0]), ("stove", [501.0, 32.5, 500.0])] {
        let record = Record::new(id, id).with(&Transform { at, ..Transform::default() }).unwrap().with(&Emitter { effect: "embers".into(), ..Emitter::default() }).unwrap();
        scene.apply(Change::Add(record)).unwrap();
    }
    let ids = |names: &[&str]| names.iter().map(|name| Some(IdText(name.to_string()))).collect::<Vec<_>>();
    let before = scene.emitters().to_vec();
    assert_eq!(before, ids(&["lantern", "brazier", "stove"]));
    // the first of three taken away: the other two are one place down
    let undo = scene.apply(Change::Remove(IdText("lantern".into()))).unwrap();
    assert_eq!(scene.emitters(), ids(&["brazier", "stove"]).as_slice());
    assert_eq!(emitters_moved(&before, scene.emitters()), [None, Some(0), Some(1)]);
    assert_eq!(scene.effects().emitters.iter().map(|e| e.pos).collect::<Vec<_>>(), [[500.0, 32.5, 500.0], [501.0, 32.5, 500.0]]);
    // ... and put back: where it was
    let after = scene.emitters().to_vec();
    scene.apply(undo).unwrap();
    assert_eq!(emitters_moved(&after, scene.emitters()), [Some(1), Some(2)]);
    // one put out of use and one added: the list is as the rows are
    scene.apply(Change::SetOff { target: entity("brazier"), off: true }).unwrap();
    assert_eq!(emitters_moved(&before, scene.emitters()), [Some(0), None, Some(1)]);
    // an emitter handed over whole is no entity's, and stays where it stood
    assert_eq!(emitters_moved(&[None, Some(IdText("a".into())), Some(IdText("b".into()))], &[None, Some(IdText("b".into()))]), [Some(0), None, Some(1)]);
}

/// What a scene's maker hands over whole, and rows beside it: the rows
/// come after, and name what was handed over as they name one another.
#[test]
fn rows_beside_what_a_maker_hands_over() {
    use crate::registry::{Build, MadeLayer, Prebuilt};
    fn made(_: &ron::value::RawValue, _: &Build) -> Result<MadeLayer> {
        let mut layer = Layer::new("made", Role::Layer);
        layer.define("world", "main", &crate::kinds::WorldDef::default())?;
        layer.entities = vec![Record::new("start", "start").with(&crate::kinds::Spawn {})?];
        let mut table = voxel_engine::material::MaterialRegistry::new();
        table.set(1, "turf", voxel_engine::material::Material::solid([0.1, 0.2, 0.1], 0.1, 0.1));
        let effects = engine::Effects {
            particle_effects: vec![engine::ParticleEffect { name: "sparks".into(), burst: 40, ..Default::default() }],
            emitters: vec![engine::Emitter::at(0, [1.0, 2.0, 3.0])],
            wind: Some(engine::Wind { direction: [1.0, 0.0], strength: 1.0, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0 }),
            ..Default::default()
        };
        Ok(MadeLayer { layer, built: Prebuilt { materials: Some(table), effects: Some(effects), physics: None, content: Vec::new() } })
    }
    let mut reg = Registry::core();
    reg.maker("test:made", made);
    let scratch = Scratch::new("handed");
    let root = |entities: &str| {
        format!(
            r#"(format: 1, name: "s", role: Scene, layers: [Made(by: "test:made", with: ())],
                defs: {{ "layer": {{ "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) }},
                        "effect": {{ "ash": (on_end: Some(("sparks", 2))) }}, "particle": {{ "rain": (density: 0.5, lands: true) }} }},
                entities: [{entities}])"#
        )
    };
    let file = scratch.file(
        "s.scene.ron",
        &root(
            r#"(id: "fire", parts: { "Transform": (at: (5.0, 6.0, 7.0)), "Emitter": (effect: "sparks", follow_m: 10.0), "ParticleZone": (kind: "rain", radius_m: 20.0, below_m: 3.0, above_m: 40.0),
                     "WindZone": (radius_m: 30.0, extra: 1.5), "Cloud": (radius_m: 60.0, height_m: 20.0, seed: 3) }),
               (id: "pit", parts: { "Emitter": (effect: "ash"), "ParticleZone": (kind: "hail") })"#,
        ),
    );
    let mut scene = Scene::read(&file, &reg, &Overrides::default()).unwrap();
    let effects = scene.effects();
    assert_eq!(effects.particle_effects.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["sparks", "ash"]);
    assert_eq!(effects.particle_effects[1].on_end, Some((0, 2)));
    // the handed-over emitter first, where it was; the rows' after it
    assert_eq!(scene.emitters(), &[None, Some(IdText("fire".into())), Some(IdText("pit".into()))]);
    assert_eq!(format!("{:?}", effects.emitters[1]), format!("{:?}", engine::Emitter { follow_m: 10.0, ..engine::Emitter::at(0, [5.0, 6.0, 7.0]) }));
    assert_eq!(effects.emitters[2].effect, 1);
    assert_eq!(format!("{:?}", effects.particle_zones), format!("{:?}", vec![engine::ParticleZone { kind: 0, center: [5.0, 7.0], radius_m: 20.0, bottom_m: 3.0, top_m: 46.0 }]));
    assert_eq!(format!("{:?}", effects.wind_zones), format!("{:?}", vec![engine::WindZone { center: [5.0, 7.0], radius_m: 30.0, extra: 1.5 }]));
    assert_eq!((effects.clouds.len(), effects.clouds[0].base, effects.clouds[0].seed, effects.particle_kinds[0].lands), (1, [5.0, 6.0, 7.0], 3, true));
    assert!(effects.wind.is_some());
    // a name that names nothing is said, with the nearest there is, and what it would have made is left out
    let notes: Vec<&str> = scene.notes().iter().map(|n| n.0.as_str()).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].ends_with("s.scene.ron: the entity \"pit\", its ParticleZone, names the particle \"hail\", and there is none - did you mean \"rain\"?"), "{notes:?}");
    // the box a thing takes up: every box its parts give it, as one
    assert_eq!(scene.bounds("fire"), Some(Bounds { lo: [-55.0, 3.0, -53.0], hi: [65.0, 46.0, 67.0] }));
    assert_eq!(scene.bounds("pit"), Some(Bounds::about([0.0; 3], 10.0, 0.0, 10.0)));
    // a row of the made layer is changed from the scene's own, and is listed as code's
    let made_row = scene.list().find(|row| row.id.0 == "start").unwrap();
    assert!(made_row.generated && made_row.layer.to_string_lossy().ends_with("made by test:made"));
    scene.apply(Change::Rename { id: IdText("start".into()), name: "where it starts".into() }).unwrap();
    assert!(target_text(&scene).contains("\"start\": (name: Some(\"where it starts\")),"));
    assert!(said(scene.set_target(0)).contains("is made by registered code"));
    // what was handed over and a row of the same name; a second wind
    let clash = |entities: &str, defs: (&str, &str)| said(Scene::read(&scratch.file("c.scene.ron", &root(entities).replace(defs.0, defs.1)), &reg, &Overrides::default()));
    assert!(clash("", ("\"ash\"", "\"sparks\"")).contains("effect \"sparks\" is a row of the scene, and is in what its maker handed over whole as well"));
    assert!(clash("(id: \"gale\", parts: { \"Wind\": () })", ("", "")).contains("carries a Wind, and the scene's maker handed its wind over whole"));
}

// ---------------------------------------------------------------- places

/// A scene with two places. Opened, their headers are known and none of
/// their rows read, by an index that is checked against the files and
/// made again when it is not of them; an id is one thing's across the
/// scene whether its place is here or not; and what is laid over a thing
/// of a place waits for the place.
#[test]
fn places_come_and_go() {
    let scratch = Scratch::new("places");
    let reg = Registry::core();
    let root = scratch.file(
        "moor.scene.ron",
        r#"(format: 1, name: "moor", role: Scene, layers: [Places("areas")],
            defs: { "world": { "main": () }, "material": { "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) },
                    "layer": { "ground": (is: Generator(kind: "core:flat", with: (surface: "turf"))) } },
            entities: [(id: "start", name: "start", parts: { "Spawn": () })],
            over: (entities: { "hamlet.well": (name: Some("the old well"), parts: { "Emitter": (scale: 2.0) }), "nowhere": (off: Some(true)) },
                   defs: { "effect": { "mill:chaff": (rate: 9.0) } }))"#,
    );
    let hamlet = r#"(format: 1, name: "hamlet", role: Layer, region: Some(((1000.0, 0.0, 1000.0), (1200.0, 100.0, 1200.0))),
        defs: { "effect": { "hamlet:smoke": (rate: 3.0) } },
        entities: [
            (id: "hamlet.well", name: "a well", parts: { "Transform": (at: (1100.0, 32.0, 1100.0)), "Emitter": (effect: "hamlet:smoke") }),
            (id: "hamlet.bucket", name: "its bucket", parent: Some("hamlet.well"), parts: { "Transform": (at: (0.0, 1.0, 0.0)) }),
        ])"#;
    let mill = r#"(format: 1, name: "mill", role: Layer, region: Some(((300000.0, 0.0, 0.0), (300100.0, 100.0, 100.0))), reach: Some(50.0),
        defs: { "effect": { "mill:chaff": () } },
        entities: [(id: "mill.wheel", name: "the wheel", parts: { "Transform": (at: (300050.0, 30.0, 50.0)) })])"#;
    scratch.file("areas/hamlet.layer.ron", hamlet);
    scratch.file("areas/mill.layer.ron", mill);
    // (what is in the folder and is no layer is not looked at)
    scratch.file("areas/notes.txt", "not a layer");
    let index = scratch.0.join(INDEX_FILE);
    let open = || Scene::read(&root, &reg, &Overrides::default());
    let notes = |scene: &Scene| scene.notes().iter().map(|n| n.0.clone()).collect::<Vec<_>>();
    let ghost = "moor.scene.ron: changes the entity \"nowhere\", which nothing under it defines: dropped";

    // The first time there is no index: every place is read for its
    // header, the index is made, and that is said.
    assert!(!index.exists());
    let scene = open().unwrap();
    assert_eq!(scene.stack().opened().place_rows, 5);
    let said_of = notes(&scene);
    assert_eq!(said_of.len(), 2, "{said_of:?}");
    assert!(said_of[0].ends_with("places.index.ron was not there: made again (read again from their files: hamlet, mill)"), "{said_of:?}");
    assert!(said_of[1].ends_with(ghost), "{said_of:?}");
    let made = std::fs::read_to_string(&index).unwrap();
    assert!(made.contains("\"areas/hamlet.layer.ron\": (name: \"hamlet\", region: ((1000.0, 0.0, 1000.0), (1200.0, 100.0, 1200.0)), reach: None, hash: \""), "{made}");
    assert!(made.contains("entities: [\"hamlet.well\", \"hamlet.bucket\"], defs: [(\"effect\", \"hamlet:smoke\")]),\n"), "{made}");

    // Opened again: the index is of the files as they are. The headers
    // are known - and no row of a place is read.
    let mut scene = open().unwrap();
    assert_eq!((scene.stack().opened().place_rows, scene.stack().opened().files), (0, 3));
    assert_eq!(notes(&scene).len(), 1, "{:?}", notes(&scene));
    assert_eq!(std::fs::read_to_string(&index).unwrap(), made);
    let places: Vec<(&str, bool, Option<f64>)> = scene.places().iter().map(|p| (p.head.name.as_str(), p.resident, p.head.reach)).collect();
    assert_eq!(places, [("hamlet", false, None), ("mill", false, Some(50.0))]);
    assert_eq!(scene.stack().layers().iter().map(|l| (l.name.as_str(), l.entities.len())).collect::<Vec<_>>(), [("hamlet", 0), ("mill", 0), ("moor", 1)]);
    // none of them is in the scene; what is laid over a thing of one
    // waits for it, and is no change to nothing
    assert_eq!(scene.list().map(|row| row.id.0.as_str()).collect::<Vec<_>>(), ["start"]);
    assert!(scene.id("hamlet.well").is_none() && scene.effects().emitters.is_empty());
    assert_eq!(scene.place_for_entity("hamlet.well").unwrap().head.name, "hamlet");
    assert!(scene.place_for_entity("hamlet.well/other").is_none());
    let waiting: Vec<(&str, bool)> = scene.stage().waiting.iter().map(|w| (w.what.as_str(), w.place.ends_with("hamlet.layer.ron") || w.place.ends_with("mill.layer.ron"))).collect();
    assert_eq!(waiting, [("effect \"mill:chaff\"", true), ("the entity \"hamlet.well\"", true)]);
    // a place that is not here cannot be written to
    assert!(said(scene.set_target(0)).contains("is a place that is not resident"));

    // The hamlet made resident: its rows are the scene's, and what
    // waited for them holds.
    scene.set_resident("hamlet", true).unwrap();
    assert_eq!(scene.list().map(|row| row.id.0.as_str()).collect::<Vec<_>>(), ["hamlet.well", "hamlet.bucket", "start"]);
    let well = scene.list().next().unwrap();
    assert_eq!((well.name, well.layer.ends_with("areas/hamlet.layer.ron")), ("the old well", true));
    assert_eq!(scene.typed::<Emitter>(scene.id("hamlet.well").unwrap()).unwrap().scale, 2.0);
    assert_eq!((scene.effects().emitters.len(), scene.effects().emitters[0].scale, scene.effects_version()), (1, 2.0, 2));
    assert_eq!(scene.world().get::<WorldTransform>(scene.world().by_id(scene.id("hamlet.bucket").unwrap()).unwrap()).unwrap().at, [1100.0, 33.0, 1100.0]);
    assert_eq!(scene.stage().waiting.iter().map(|w| w.what.as_str()).collect::<Vec<_>>(), ["effect \"mill:chaff\""]);
    assert_eq!(scene.places().iter().map(|p| p.resident).collect::<Vec<_>>(), [true, false]);
    // ... changed where it is written, and its header kept as its file now is
    scene.set_target(0).unwrap();
    scene.apply(Change::Add(Record::new("hamlet.trough", "a trough"))).unwrap();
    assert!(said(scene.set_resident("hamlet", false)).contains("has changes that are not written"));
    assert_eq!(scene.save().unwrap().len(), 1);
    assert!(std::fs::read_to_string(&index).unwrap().contains("entities: [\"hamlet.well\", \"hamlet.bucket\", \"hamlet.trough\"]"));
    // ... and let go: none of it is in the scene, and what was laid over it waits again
    scene.set_resident("hamlet", false).unwrap();
    assert_eq!(scene.list().map(|row| row.id.0.as_str()).collect::<Vec<_>>(), ["start"]);
    assert_eq!((scene.effects().emitters.len(), scene.stage().waiting.len(), scene.world().len()), (0, 2, 1));
    assert!(said(scene.set_resident("village", true)).contains("no place \"village\""));

    // By where the scene is looked at from: a place comes within reach
    // of its box, and goes at half as far again.
    let from = |scene: &mut Scene, x: f64| scene.keep_resident_about([x, 50.0, 1100.0], 400.0).unwrap();
    assert_eq!(from(&mut scene, 0.0), []);
    assert_eq!(from(&mut scene, 650.0), [("hamlet".to_string(), true)]);
    assert_eq!(from(&mut scene, 450.0), []);
    assert_eq!(from(&mut scene, 350.0), [("hamlet".to_string(), false)]);
    // (the mill says its own reach: fifty metres)
    assert_eq!(scene.keep_resident_about([299940.0, 50.0, 50.0], 400.0).unwrap(), []);
    assert_eq!(scene.keep_resident_about([299960.0, 50.0, 50.0], 400.0).unwrap(), [("mill".to_string(), true)]);
    assert_eq!(scene.list().map(|row| row.id.0.as_str()).collect::<Vec<_>>(), ["mill.wheel", "start"]);
    assert_eq!(scene.effects().particle_effects[0].rate, 9.0);
    drop(scene);

    // A place's file changed behind the index: the index is not believed.
    // The place is read again, the index made again, and that is said.
    let before = std::fs::read_to_string(&index).unwrap();
    scratch.file("areas/mill.layer.ron", &mill.replace("(id: \"mill.wheel\"", "(id: \"mill.race\", parts: {}), (id: \"mill.wheel\""));
    let scene = open().unwrap();
    assert_eq!(scene.stack().opened().place_rows, 3);
    let said_of = notes(&scene);
    assert!(said_of[0].ends_with("places.index.ron was not of the files as they are: made again (read again from their files: mill)"), "{said_of:?}");
    let after = std::fs::read_to_string(&index).unwrap();
    assert!(after != before && after.contains("entities: [\"mill.race\", \"mill.wheel\"]"), "{after}");
    assert_eq!(open().unwrap().stack().opened().place_rows, 0);
    // An index whose lines are of other files than the ones there are -
    // every hash in it another, and an id gone from one line - is made
    // again from the files: both places are read, and it is as it was.
    std::fs::write(&index, after.replace("\"mill.race\", ", "").replacen("hash: \"", "hash: \"0", 2)).unwrap();
    let scene = open().unwrap();
    assert_eq!(scene.stack().opened().place_rows, 7);
    assert_eq!(std::fs::read_to_string(&index).unwrap(), after);
    // ... and one that does not read at all is one that is not there
    std::fs::write(&index, "not an index").unwrap();
    let scene = open().unwrap();
    assert!(notes(&scene)[0].contains("not read; every place is read for its header"), "{:?}", notes(&scene));
    assert_eq!((scene.stack().opened().place_rows, std::fs::read_to_string(&index).unwrap()), (7, after.clone()));
    drop(scene);
    // A place no longer listed is no longer in the index.
    std::fs::remove_file(scratch.0.join("areas/mill.layer.ron")).unwrap();
    let scene = open().unwrap();
    assert!(notes(&scene)[0].ends_with("made again (no longer listed: areas/mill.layer.ron)"), "{:?}", notes(&scene));
    assert!(!std::fs::read_to_string(&index).unwrap().contains("mill"));
    // (what was laid over a thing of it is now a change to nothing)
    assert!(notes(&scene).iter().any(|n| n.ends_with("changes effect \"mill:chaff\", which nothing under it defines: dropped")));
    drop(scene);

    // The same id in two places is an error that names both files,
    // whether or not either is resident: from the headers alone.
    scratch.file("areas/mill.layer.ron", &mill.replace("mill.wheel", "hamlet.well"));
    let twice = said(open());
    assert!(twice.contains("the entity \"hamlet.well\" is defined twice: in"), "{twice}");
    assert!(twice.contains("areas/hamlet.layer.ron and in") && twice.ends_with("areas/mill.layer.ron"), "{twice}");
    // ... and so is one a place has that a layer which is always there has too
    scratch.file("areas/mill.layer.ron", &mill.replace("mill.wheel", "start"));
    let twice = said(open());
    assert!(twice.contains("the entity \"start\" is defined twice") && twice.contains("areas/mill.layer.ron") && twice.contains("moor.scene.ron"), "{twice}");
    // ... and a definition
    scratch.file("areas/mill.layer.ron", &mill.replace("mill:chaff\": ()", "hamlet:smoke\": ()"));
    assert!(said(open()).contains("effect \"hamlet:smoke\" is defined twice"));
    // A layer in a folder of places that says no region; a place listed as a file.
    scratch.file("areas/mill.layer.ron", &mill.replace("region: Some(((300000.0, 0.0, 0.0), (300100.0, 100.0, 100.0))), ", ""));
    assert!(said(open()).contains("it is in a folder of places, and says no `region`"));
    std::fs::remove_file(scratch.0.join("areas/mill.layer.ron")).unwrap();
    scratch.file("mill.layer.ron", mill);
    let text = std::fs::read_to_string(&root).unwrap().replace("layers: [Places(\"areas\")]", "layers: [Places(\"areas\"), File(\"mill.layer.ron\")]");
    std::fs::write(&root, text).unwrap();
    let scene = open().unwrap();
    assert_eq!(scene.places().iter().map(|p| (p.head.name.as_str(), p.resident)).collect::<Vec<_>>(), [("hamlet", false), ("mill", false)]);
    assert!(std::fs::read_to_string(&index).unwrap().contains("    \"mill.layer.ron\": (name: \"mill\""));
}

/// A note is what it says it is: said, and no error.
#[test]
fn notes_are_said_once() {
    let scratch = Scratch::new("notes");
    let scene = yard_in(&scratch);
    assert!(scene.notes().is_empty(), "{:?}", scene.notes());
    // an emitter that names an effect there is not: said, and left out
    let file = scratch.file("yard.scene.ron", &yard_text().replace("(effect: \"embers\")", "(effect: \"ember\")"));
    let scene = Scene::read(&file, &Registry::core(), &Overrides::default()).unwrap();
    assert_eq!(scene.notes().len(), 1);
    assert!(scene.notes()[0].0.ends_with("the entity \"lantern\", its Emitter, names the effect \"ember\", and there is none - did you mean \"embers\"?"), "{:?}", scene.notes());
    assert!(scene.effects().emitters.is_empty());
}

#[test]
fn stop_restores_authored_layers_live_overrides_and_the_edit_view() {
    let scratch = Scratch::new("play-stop");
    let mut scene = yard_in(&scratch);
    let root = scene.stack().target();
    let rename = |name: &str| Change::Rename { id: IdText("post".into()), name: name.into() };
    let undo_edit = scene.apply(rename("editor post")).unwrap();
    let start = scene.id("start").unwrap();
    let edited = View { fov_deg: 69.0, ..Default::default() };
    scene.set(start, &edited).unwrap();
    let authored = scene.stack().layers()[root].text(Some(scene.registry()));
    let before = *scene.start();
    let point = [8080, 600, 8048];
    scene.voxels().unwrap().edit(|layer| layer.set(point, 3));

    scene.session(crate::SimMode::Paused).unwrap();
    assert_eq!(scene.snapshot().unwrap().step, 0);
    assert!(scene.step_once().is_err());
    scene.session(crate::SimMode::Stepped).unwrap();
    assert!(scene.playing());
    assert_eq!(scene.name(), "yard");
    assert_eq!(*scene.start(), before);
    assert!(scene.apply(undo_edit.clone()).is_err());
    let undo_play = scene.apply(rename("play post")).unwrap();
    assert!(scene.set_target(root).is_err());
    assert!(scene.write(scene.stack().target()).is_err());
    scene.set(start, &View { fov_deg: 40.0, ..edited }).unwrap();
    assert_eq!(scene.start().fov_deg, 40.0);
    let saved = scene.save().unwrap();
    assert_eq!(saved.len(), 3);
    assert!(saved.contains(&scratch.0.join("yard.scene.ron")));
    assert!(saved.contains(&scratch.0.join("built.edits/shapes.ron")));
    assert_eq!(saved.iter().filter(|p| p.extension().is_some_and(|ext| ext == "lvr")).count(), 1);
    assert_eq!(scratch.read("yard.scene.ron"), authored);
    let actor = scene.spawn(Record::new("", "play guest")).unwrap();
    assert!(actor.session() && scene.typed::<Transform>(actor).is_none());
    assert!(scene.world().by_id(actor).is_some());
    scene.despawn(actor).unwrap();
    scene.despawn(scene.id("lantern").unwrap()).unwrap();
    assert!(!scene.list().find(|row| row.id.0 == "lantern").unwrap().in_use);
    let voxels = scene.voxels().unwrap();
    voxels.edit(|layer| layer.set(point, 0));
    assert_eq!(voxels.voxel(point), 0);
    assert_eq!(scene.step_once().unwrap().step, 1);

    let boxes = scene.stop().unwrap();
    assert!(boxes.iter().any(|(lo, hi)| (0..3).all(|i| lo[i] <= point[i] && point[i] <= hi[i])));
    assert_eq!(scene.voxels().unwrap().voxel(point), 3);
    assert_eq!(scene.snapshot().unwrap().step, 0);
    assert_eq!(scene.stack().target(), root);
    assert_eq!(*scene.start(), before);
    assert!(scene.list().find(|row| row.id.0 == "lantern").unwrap().in_use);
    assert_eq!(scene.stack().layers()[root].text(Some(scene.registry())), authored);
    assert_eq!(scratch.read("yard.scene.ron"), authored);
    assert!(scene.world().by_id(actor).is_none());
    assert!(scene.save().unwrap().is_empty());

    scene.session(crate::SimMode::Stepped).unwrap();
    assert!(scene.apply(undo_play).is_err());
    assert_eq!(scene.spawn(Record::new("", "repeatable ID")).unwrap(), actor);
    assert!(scene.stop().unwrap().is_empty());
    scene.apply(undo_edit).unwrap();
    assert_eq!(scene.list().find(|row| row.id.0 == "post").unwrap().name, "lantern post");
}

#[test]
fn play_validates_live_body_edits_and_rejects_them_atomically() {
    let scratch = Scratch::new("live-body-edits");
    let mut scene = yard_in(&scratch);
    scene.session(crate::SimMode::Stepped).unwrap();
    let id = scene.id("crate").unwrap();
    let before = scene.typed::<Transform>(id).unwrap().clone();
    let frame = scene.snapshot().unwrap();
    let pick = scene.pick_body(&frame, [510.0, 34.0, 504.0], [0.0, 0.0, 1.0], 10.0, 1.0).unwrap();
    assert_eq!(pick.scene, Some(id));
    let original = scene.get(&entity("crate"), "Transform").unwrap();
    assert!(scene.set(id, &Transform { scale: 2.0, ..before }).is_err());
    assert_eq!(scene.typed::<Transform>(id).unwrap().scale, before.scale);
    assert_eq!(scene.get(&entity("crate"), "Transform").unwrap(), original);
    assert!(scene.set(id, &crate::mirror::Body { kind: "missing".into() }).is_err());
    scene.despawn(scene.id("crate.spring").unwrap()).unwrap();
    let moved = Transform { at: [513.0, 40.0, 514.0], ..before };
    scene.set(id, &moved).unwrap();
    let next = scene.step_once().unwrap();
    let body = next.bodies.iter().find(|b| b.scene == id.0).unwrap();
    assert_eq!(body.cur.pos.x, moved.at[0]);
    assert_eq!(body.cur.pos.z, moved.at[2]);
    assert!((body.cur.pos.y - moved.at[1]).abs() < 0.05);
    scene.stop().unwrap();
    assert_eq!(scene.get(&entity("crate"), "Transform").unwrap(), original);
}

#[test]
fn changing_physics_settings_rebuilds_the_paused_preview() {
    let scratch = Scratch::new("preview-physics");
    let mut scene = yard_in(&scratch);
    scene.session(crate::SimMode::Paused).unwrap();
    let initial = scene.snapshot().unwrap();
    assert_eq!(initial.stats.bodies, 1);
    let undo = scene.apply(Change::Set {
        target: Target::Def("sim".into(), "physics".into()), kind: String::new(),
        field: "tick_hz".into(), value: Some(raw("120.0").unwrap()),
    }).unwrap();
    let changed = scene.snapshot().unwrap();
    assert_eq!(changed.step, 0);
    assert_eq!(changed.dt, 1.0 / 120.0);
    assert_eq!(changed.bodies.len(), initial.bodies.len());
    scene.apply(undo).unwrap();
    assert_eq!(scene.snapshot().unwrap().dt, initial.dt);
}


#[test]
fn removing_the_yards_support_releases_the_sleeping_crate() {
    let scratch = Scratch::new("sleeping-joint");
    let mut scene = yard_in(&scratch);
    let crate::Simulation { mut sim, mut mirror, .. } = scene.simulation().unwrap();
    let id = scene.id("crate").unwrap();
    let body = sim.world.by_id(id).unwrap();
    for _ in 0..600 { sim.step(); }
    let held = sim.world.get::<voxel_sim::physics::Pose>(body).unwrap().pos.y;
    assert!((33.6..33.7).contains(&held), "crate hanging at {held} m");
    assert!(sim.world.get::<voxel_sim::physics::Sleep>(body).unwrap().asleep);
    scene.apply(Change::SetOff { target: entity("crate.spring"), off: true }).unwrap();
    for command in mirror.sync(&scene).unwrap() { command.apply(&mut sim.world); }
    for _ in 0..180 { sim.step(); }
    let lowered = sim.world.get::<voxel_sim::physics::Pose>(body).unwrap().pos.y;
    assert!((32.3..32.5).contains(&lowered), "crate on the ground at {lowered} m");
}

#[test]
fn overridden_model_and_edit_store_paths_resolve_beside_the_field() {
    use voxel_engine::place::VoxelModel;

    let scratch = Scratch::new("overridden-paths");
    let weak = yard_text().replace("role: Scene", "role: Defs")
        .replace(r#""props": (is: Placed(by: List)),"#,
            r#""props": (is: Placed(by: List)), "sculpt": (is: Edits(store: "ground.edits")),"#);
    let base = scratch.file("terrain/base.defs.ron", &weak);
    let root = scratch.file("room.scene.ron", r#"
        (format: 1, name: "room", role: Scene, layers: [File("terrain/base.defs.ron")],
         over: (defs: {
            "model": {"yard:post": (from: File("post.lvm"))},
            "layer": {"sculpt": (is: Edits(store: "ground.edits"))},
         }))
    "#);
    let reg = Registry::core();
    let yard = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap().scene("yard");
    let palette = Scene::read(&yard, &reg, &Overrides::default()).unwrap();
    let model = VoxelModel::from_voxels([1; 3], 16, vec![palette.materials().id("stone").unwrap()]).unwrap().with_pivot([0.; 3]).unwrap();
    model.write_lvm(palette.materials(), std::fs::File::create(scratch.0.join("post.lvm")).unwrap()).unwrap();
    let mut scene = Scene::read(&root, &reg, &Overrides::default()).unwrap();
    let source = scene.edit_layer("sculpt").unwrap();
    // Unchanged model and ground fields are still written by the weak file.
    assert_eq!(scene.stage().def_field_written_in("layer", "ground", "is"), Some(base.as_path()));
    assert_eq!(scene.stage().def_defined_in("model", "yard:post"), Some(base.as_path()));
    assert_eq!(scene.stage().def_field_written_in("model", "yard:post", "from"), Some(root.as_path()));
    assert_eq!(source.voxel([515*16, 32*16, 507*16]), scene.materials().id("stone").unwrap());
    source.edit(|l| l.set([0, 700, 0], 3));
    scene.save().unwrap();
    assert!(scratch.0.join("ground.edits/shapes.ron").is_file());
    assert!(!scratch.0.join("terrain/ground.edits").exists());
}

#[test]
fn structural_leaf_history_preserves_layer_order_parent_links_and_ecs() -> Result<()> {
    use crate::world::Tags;
    let dir = Scratch::new("structural-leaf");
    let base = r#"(format:1,name:"studio",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock")))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),
          (id:"mount",parts:{"Transform":(at:(2000000.125,4.,-2000000.25),rot:Yaw(70),scale:2)}),
          (id:"inherited",parent:Some("mount"),parts:{"View":(fov_deg:37.)})])"#;
    dir.file("base.layer.ron", base);
    let upper = dir.file(
        "studio.scene.ron",
        r#"(format:1,name:"top",role:Scene,layers:[File("base.layer.ron")],
        over:(entities:{"inherited":(name:Some("Upper camera"))}))"#,
    );
    let reg = Registry::core();
    let open = || Scene::read(&upper, &reg, &Overrides::default());
    let mut scene = open()?;
    let inherited = scene.id("inherited").unwrap();
    let mount = scene.id("mount").unwrap();
    let initial_mount = scene.world().by_id(mount).unwrap();
    let initial_source = scene.voxels()?;
    let initial_start = *scene.start();
    let versions = (
        scene.env_version(),
        scene.effects_version(),
        scene.local_lights().0,
    );

    let verify = |s: &Scene| -> Result<()> {
        let reference = s.stack.compose(&reg)?;
        assert_eq!(s.stage.entities(), reference.entities());
        assert_eq!(s.stage.procedural_hash, reference.procedural_hash);
        assert_eq!(s.stage.notes, reference.notes);
        assert_eq!(s.start(), &initial_start);
        assert_eq!(
            (s.env_version(), s.effects_version(), s.local_lights().0),
            versions
        );
        assert_eq!(s.stage.child_rows(None), reference.child_rows(None));
        assert_eq!(s.world().ids().len(), reference.entities().len());
        for (r, rec) in reference.entities().iter().enumerate() {
            let id = reference.id(r);
            let w = s.world();
            let e = w.by_id(id).unwrap();
            assert_eq!(s.stage.row(&rec.id.0), Some(r));
            assert_eq!(s.stage.defining_row(r), reference.defining_row(r));
            assert_eq!(s.stage.child_rows(Some(r)), reference.child_rows(Some(r)));
            assert_eq!(s.stage.in_use(r), reference.in_use(r));
            assert_eq!(s.stage.placed(r), reference.placed(r));
            assert_eq!(*w.get::<WorldTransform>(e).unwrap(), reference.placed(r));
            assert_eq!(w.get::<Off>(e).is_none(), reference.in_use(r));
            assert_eq!(w.get::<Name>(e).unwrap().0, rec.name);
            assert_eq!(
                w.get::<Tags>(e)
                    .map(|tags| tags.0.clone())
                    .unwrap_or_default(),
                rec.tags
            );
            assert_eq!(
                s.typed::<View>(id).as_deref(),
                reference.part::<View>(rec)?.as_ref()
            );
            assert_eq!(
                w.get::<Parent>(e).map(|p| p.0),
                rec.parent
                    .as_ref()
                    .map(|p| w.by_id(p.id().unwrap()).unwrap())
            );
        }
        Ok(())
    };
    let hide = scene.delete_branch(inherited)?;
    let unhide = scene.apply(hide)?;
    verify(&scene)?;
    assert_eq!(scene.world().by_id(mount), Some(initial_mount));
    assert!(scene
        .world()
        .get::<Off>(scene.world().by_id(inherited).unwrap())
        .is_some());
    let hide_again = scene.apply(unhide)?;
    verify(&scene)?;
    scene.apply(hide_again)?;
    let mut leaf = Record::new("appended", "New editor camera")
        .with(&Transform {
            at: [2., 3., 4.],
            ..Default::default()
        })?
        .with(&View {
            fov_deg: 63.,
            exposure: 1.5,
        })?;
    leaf.tags.push("camera".into());
    leaf.parent = Some(IdText("mount".into()));
    let add = Change::Add(leaf.clone());
    let unadd = scene.apply(add.clone())?;
    assert!(scene.apply(Change::Group(vec![unadd.clone()])).is_err());
    verify(&scene)?;
    assert!(scene.apply(add).is_err());
    let (copy, id) = scene.duplicate_branch(leaf.id.id()?)?;
    let uncopy = scene.apply(copy)?;
    verify(&scene)?;
    let record = scene.id_text(id).unwrap().clone();
    let erase = scene.delete_branch(id)?;
    let restore = scene.apply(erase)?;
    assert!(scene.id(&record.0).is_none());
    verify(&scene)?;
    scene.apply(restore)?;
    verify(&scene)?;
    scene.apply(uncopy)?;
    let readd = scene.apply(unadd)?;
    verify(&scene)?;
    assert!(scene.id("appended").is_none());
    scene.apply(readd)?;
    verify(&scene)?;
    assert_eq!(scene.world().by_id(mount), Some(initial_mount));
    assert!(scene.drain().is_empty());
    assert!(std::sync::Arc::ptr_eq(&initial_source, &scene.voxels()?));
    assert_eq!(scene.save()?, vec![upper.clone()]);
    assert_eq!(dir.read("base.layer.ron"), base);
    let reopened = open()?;
    verify(&reopened)?;
    assert_eq!(scene.stage.entities(), reopened.stage.entities());
    Ok(())
}

#[test]
fn structural_leaf_falls_back_for_referrers_order_and_stronger_opinions() -> Result<()> {
    #[derive(Clone, Serialize, Deserialize)]
    struct LooksAt {
        target: String,
    }
    impl Part for LooksAt {
        const NAME: &'static str = "LooksAt";
    }
    let mut reg = Registry::core();
    reg.part::<LooksAt>().refs = Some(|f, emit| {
        if let Ok(link) = f.to::<LooksAt>() {
            emit(crate::RefTo::Entity(&link.target));
        }
    });
    let dir = Scratch::new("structural-dependencies");
    dir.file(
        "base.layer.ron",
        r#"(format:1,name:"studio",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock")))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),(id:"referent")])"#,
    );
    let upper = dir.file("top.scene.ron",r#"(format:1,name:"top",role:Scene,layers:[File("base.layer.ron")],
        entities:[(id:"looker",parts:{"LooksAt":(target:"last")}),(id:"last",parts:{"Transform":()})])"#);
    let mut s = Scene::read(&upper, &reg, &Overrides::default())?;
    let last = s.id("last").unwrap();
    let undo = s.apply(s.delete_branch(last)?)?;
    assert!(s.notes().iter().any(|note| note
        .0
        .contains("names the entity \"last\", and there is none")));
    s.apply(undo)?;
    assert!(s.notes().is_empty());
    // The last row of a weaker layer belongs before the stronger entity rows.
    let top = s.stack.target();
    let lower = s.stage.defining_row(s.stage.row("referent").unwrap()).0;
    s.set_target(lower)?;
    let undo = s.apply(Change::Add(Record::new("middle", "middle")))?;
    assert!(s.stage.row("middle").unwrap() < s.stage.row("looker").unwrap());
    s.apply(undo)?;
    s.set_target(top)?;
    let id = IdText("referent".into());
    let undo = s.apply(Change::SetOff {
        target: Target::Entity(id.clone()),
        off: true,
    })?;
    s.apply(Change::Rename {
        id: id.clone(),
        name: "temporary".into(),
    })?;
    s.apply(undo)?;
    assert_eq!(s.stage.entity(&id.0).unwrap().name, "");
    assert!(s.stage.in_use(s.stage.row(&id.0).unwrap()));
    // A frozen command-line selector retains precedence across adds and undo.
    let cli = Overrides {
        set: vec![(
            "?Spawn".into(),
            "View".into(),
            "fov_deg".into(),
            "43.".into(),
        )],
        ..Default::default()
    };
    let mut cli = Scene::read(&upper, &reg, &cli)?;
    let undo = cli.apply(Change::Add(
        Record::new("lens", "camera").with(&View::default())?,
    ))?;
    assert_eq!(cli.start().fov_deg, 43.);
    cli.apply(undo)?;
    assert_eq!(cli.start().fov_deg, 43.);
    Ok(())
}

#[test]
fn interior_leaf_splices_keep_every_layer_and_derived_row_addressable() -> Result<()> {
    let dir = Scratch::new("interior-rows");
    let lower = dir.file("base.layer.ron",r#"(format:1,name:"base",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "model":{"block":(from:Made(by:"core:box",with:(size:(4,4,4),material:"rock")))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))),"props":(is:Placed(by:List))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),
          (id:"early",parent:Some("mount"),parts:{"Transform":(at:(2.,0.,0.))}),
          (id:"middle",parent:Some("mount"),parts:{"View":(fov_deg:48.)}),
          (id:"lamp",parent:Some("early"),parts:{"Light":(intensity:3.)}),
          (id:"root-leaf"),(id:"mount",parts:{"Transform":(at:(1000.,4.,-1000.),rot:Yaw(37),scale:2)}),
          (id:"later-leaf",parent:Some("early")),
          (id:"box",parent:Some("mount"),parts:{"Placed":(layer:"props",model:"block")})])"#);
    let upper_text = r#"(format:1,name:"top",role:Scene,layers:[File("base.layer.ron")],
        entities:[(id:"upper-leaf",parent:Some("mount")),(id:"upper-lamp",parent:Some("early"),parts:{"Light":(intensity:7.)})])"#;
    let upper = dir.file("top.scene.ron", upper_text);
    let reg = Registry::core();
    let open = || Scene::read(&upper, &reg, &Overrides::default());
    let mut scene = open()?;
    let original = scene.stage.entities().to_vec();
    // The scene writer normalizes RON whitespace. Compare parsed authored parts
    // and stable row order when crossing the on-disk boundary.
    let authored = |s: &Scene| -> Result<Vec<_>> {
        s.stage
            .entities()
            .iter()
            .map(|record| {
                Ok((
                    record.id.clone(),
                    record.name.clone(),
                    record.parent.clone(),
                    record.off,
                    record.tags.clone(),
                    s.stage.part::<Transform>(record)?,
                    s.stage.part::<View>(record)?,
                    s.stage.part::<Light>(record)?,
                    s.stage.part::<crate::kinds::Placed>(record)?,
                ))
            })
            .collect()
    };
    let initial_authored = authored(&scene)?;
    let lower_id = scene
        .stage
        .defining_row(scene.stage.row("middle").unwrap())
        .0;
    let lamp = scene.id("lamp").unwrap();
    let box_id = scene.id("box").unwrap();
    let source = scene.voxels()?;
    let bounds = scene.placed_bounds(box_id)?;
    let lamp_handle = scene.world().by_id(lamp);
    let verify = |s: &Scene| -> Result<()> {
        let expected = s.stack.compose(&reg)?;
        let w = crate::world::build(&expected, &reg)?;
        let made = crate::effects::build(&expected, &w, &s.stack.built)?;
        assert_eq!(s.stage.entities(), expected.entities());
        assert_eq!(s.stage.child_rows(None), expected.child_rows(None));
        assert_eq!(s.stage.effects_rows, expected.effects_rows);
        assert_eq!(s.local_lights().1, made.lamps.values);
        assert_eq!(s.placed_bounds(box_id)?, bounds);
        assert!(s.stage.child_rows(Some(usize::MAX)).is_empty());
        for (row, record) in expected.entities().iter().enumerate() {
            let id = expected.id(row);
            assert_eq!(s.id_text(id), Some(&record.id));
            assert_eq!(s.stage.row(&record.id.0), Some(row));
            assert_eq!(s.stage.defining_row(row), expected.defining_row(row));
            assert_eq!(
                s.stage.child_rows(Some(row)),
                expected.child_rows(Some(row))
            );
            assert_eq!(s.stage.parents[row], expected.parents[row]);
            assert_eq!(s.stage.placed(row), expected.placed(row));
            assert_eq!(s.stage.in_use(row), expected.in_use(row));
            let e = s.world().by_id(id).unwrap();
            assert_eq!(
                *s.world().get::<WorldTransform>(e).unwrap(),
                expected.placed(row)
            );
            let parent = s
                .world()
                .get::<Parent>(e)
                .map(|parent| *s.world().get::<Id>(parent.0).unwrap());
            assert_eq!(parent, record.parent.as_ref().map(|id| id.id().unwrap()));
        }
        Ok(())
    };
    scene.set_target(lower_id)?;
    let bad = Change::Group(vec![
        Change::Remove(IdText("middle".into())),
        Change::Reparent {
            id: IdText("mount".into()),
            parent: Some(IdText("lamp".into())),
        },
    ]);
    let dirty = scene.stack.dirty();
    assert!(scene.apply(bad).is_err());
    assert_eq!(scene.stack.dirty(), dirty);
    assert_eq!(scene.stage.entities(), original);
    verify(&scene)?;
    let mut inverse = Vec::new();
    for name in ["middle", "root-leaf", "later-leaf"] {
        inverse.push(scene.apply(Change::Remove(IdText(name.into())))?);
        assert!(scene.id(name).is_none());
        verify(&scene)?;
    }
    assert_eq!(scene.world().by_id(lamp), lamp_handle);
    assert!(std::sync::Arc::ptr_eq(&source, &scene.voxels()?));
    // Moving a later parent uses its stable child lookup after the splice. The
    // light and model on its descendants must also update through the normal edit path.
    let early = scene.stage.row("early").unwrap();
    let before = scene.stage.placed(early).at;
    let undo_move = scene.apply(Change::Set {
        target: Target::Entity(IdText("mount".into())),
        kind: "Transform".into(),
        field: "at".into(),
        value: Some(raw("(1001., 4., -1000.)")?),
    })?;
    let moved = scene.stage.placed(early).at;
    assert!((moved[0] - before[0] - 1.).abs() < 1e-7);
    assert!(!scene.take_placement_boxes().is_empty());
    assert_ne!(scene.placed_bounds(box_id)?, bounds);
    scene.apply(undo_move)?;
    verify(&scene)?;
    let undo_light = scene.apply(Change::Set {
        target: Target::Entity(IdText("lamp".into())),
        kind: "Light".into(),
        field: "intensity".into(),
        value: Some(raw("12.")?),
    })?;
    verify(&scene)?;
    scene.apply(undo_light)?;
    assert_eq!(scene.save()?, vec![lower.clone()]);
    let reopened = open()?;
    verify(&reopened)?;
    assert_eq!(authored(&reopened)?, authored(&scene)?);
    // No trailing owner or row may lose its file position as the three holes close.
    while let Some(change) = inverse.pop() {
        let redo = scene.apply(change)?;
        verify(&scene)?;
        let undo = scene.apply(redo)?;
        verify(&scene)?;
        scene.apply(undo)?;
        verify(&scene)?;
    }
    assert_eq!(scene.stage.entities(), original);
    assert_eq!(scene.world().by_id(lamp), lamp_handle);
    assert_eq!(scene.save()?, vec![lower]);
    assert_eq!(authored(&open()?)?, initial_authored);
    assert_eq!(dir.read("top.scene.ron"), upper_text);
    Ok(())
}

#[test]
fn structural_light_commands_match_composition_and_preserve_layer_ownership() -> Result<()> {
    let dir = Scratch::new("structural-light");
    dir.file("base.ron", r#"(format:1,name:"base",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
              "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
              "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock")))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),
                  (id:"early",parent:Some("pivot"),parts:{"Transform":(at:(0.25,0.,0.)),"Light":(intensity:5.)}),
                  (id:"back",parts:{"Light":()}),(id:"shelved",off:true,parts:{"Light":(radius_m:-1.)}),
                  (id:"pivot",parts:{"Transform":(at:(2000000.125,4.,-2000000.25),rot:Yaw(45),scale:2)}),
                  (id:"locked",parts:{"Light":()})])"#);
    dir.file("middle.ron", r#"(format:1,name:"middle",role:Layer,layers:[File("base.ron")],
        over:(entities:{"early":(name:Some("inherited"),parts:{"Light":(intensity:8.)})}),
        entities:[(id:"middle",parts:{"Light":(intensity:3.)})])"#);
    let upper = dir.file("top.ron", r#"(format:1,name:"top",role:Scene,layers:[File("middle.ron")],
        over:(entities:{"locked":(off:Some(false))}),
        entities:[(id:"last",parts:{"Light":(intensity:7.)})])"#);
    let reg = Registry::core();
    let mut scene = Scene::read(&upper, &reg, &Overrides::default())?;
    let first = scene.stage.defining_row(scene.stage.row("early").unwrap()).0;
    let middle = scene.stage.defining_row(scene.stage.row("middle").unwrap()).0;
    let top = scene.stack.target();
    let original = scene.stack.layers().to_vec();
    let other = scene.id("last").unwrap();
    let handle = scene.world().by_id(other);
    let verify = |s: &mut Scene, change| -> Result<Change> {
        let before = s.stage.clone();
        let (version, lights) = s.local_lights();
        let lights = lights.to_vec();
        let effects = s.effects_version();
        s.drain();
        let inverse = s.apply(change)?;
        let expected = s.stack.compose(&reg)?;
        assert_eq!(s.stage, expected);
        let world = crate::world::build(&expected, &reg)?;
        let made = crate::effects::build(&expected, &world, &s.stack.built)?;
        assert_eq!(s.local_lights().1, made.lamps.values);
        assert_eq!(s.local_lights().0, version + u64::from(lights != made.lamps.values));
        let costs = crate::scene::costs_between(&before, &expected, &reg);
        assert_eq!(s.effects_version(), effects + u64::from(costs.contains(&Cost::Effects)));
        assert_eq!(s.drain(), costs.into_iter().filter(|c| *c != Cost::Nothing).collect::<Vec<_>>());
        for &row in &expected.effects_rows {
            let id = expected.id(row);
            let e = s.world().by_id(id).unwrap();
            assert_eq!(s.typed::<Light>(id).as_deref(), expected.part::<Light>(&expected.entities[row])?.as_ref());
            assert_eq!(*s.world().get::<WorldTransform>(e).unwrap(), expected.placed(row));
            assert_eq!(s.world().get::<Off>(e).is_none(), expected.in_use(row));
        }
        assert_eq!(s.world().by_id(other), handle);
        Ok(inverse)
    };
    // Duplicate an inherited light at its composed transform, into the middle layer.
    scene.set_target(middle)?;
    let early = scene.id("early").unwrap();
    let (copy, copy_id) = scene.duplicate_branch(early)?;
    let undo_copy = verify(&mut scene, copy)?;
    let copy_row = scene.stage.number_rows[&copy_id];
    assert_eq!(scene.stage.defining_row(copy_row).0, middle);
    assert_eq!(scene.stage.placed(copy_row), scene.stage.placed(scene.stage.number_rows[&early]));
    assert_eq!(scene.typed::<Light>(copy_id).unwrap().intensity, 8.);
    let delete = scene.delete_branch(copy_id)?;
    let undo_delete = verify(&mut scene, delete)?;
    scene.set_target(top)?;
    verify(&mut scene, undo_delete)?;
    verify(&mut scene, undo_copy)?;
    // Physical middle removal, including a disabled row, and inherited hide/restore.
    for (layer, name) in [(first, "back"), (first, "shelved"), (top, "early"), (middle, "locked")] {
        scene.set_target(layer)?;
        let delete = scene.delete_branch(scene.id(name).unwrap());
        let change = if name == "locked" {
            assert!(delete.is_err());
            Change::SetOff { target: Target::Entity(IdText(name.into())), off: true }
        } else { delete? };
        let restore = verify(&mut scene, change)?;
        scene.set_target(top)?;
        let redo = verify(&mut scene, restore)?;
        let restore = verify(&mut scene, redo)?;
        verify(&mut scene, restore)?;
    }
    assert_eq!(scene.stack.layers(), original);
    // Failed activation and a failing second group member leave every published value intact.
    let bad = Record::new("bad", "").with(&Light { radius_m: -1., ..Default::default() })?;
    scene.save()?;
    let rev = (scene.effects_version(), scene.local_lights().0, scene.inspection_revision());
    let values = scene.local_lights().1.to_vec();
    let stage = scene.stage.clone();
    for change in [Change::Add(bad.clone()),
                   Change::SetOff { target: Target::Entity(IdText("shelved".into())), off: false },
                   Change::Group(vec![Change::Remove(IdText("last".into())), Change::Add(bad)])] {
        assert!(scene.apply(change).unwrap_err().to_string().contains("light radius"));
        assert_eq!(scene.stage, stage);
        assert_eq!(scene.stack.layers(), original);
        assert!(scene.stack.dirty().is_empty());
        assert_eq!(scene.local_lights().1, values);
        assert_eq!((scene.effects_version(), scene.local_lights().0, scene.inspection_revision()), rev);
    }
    // Full composition can replace a light's ID without changing the renderer's data.
    // The following indexed removal must find the replacement, even with no upload.
    let identical = Record::new("same-lamp", "").with(&*scene.typed::<Light>(other).unwrap())?;
    let swapped = scene.apply(Change::Group(vec![Change::Remove(IdText("last".into())), Change::Add(identical)]))?;
    assert_eq!(scene.local_lights(), (rev.1, values.as_slice()));
    let restore = scene.apply(Change::Remove(IdText("same-lamp".into())))?;
    assert_eq!(scene.local_lights().1, &values[..values.len() - 1]);
    scene.apply(restore)?;
    scene.apply(swapped)?;
    assert_eq!(scene.stack.layers(), original);
    let mut limited = Registry::core();
    limited.part_kind_mut("Light").unwrap().most = Some(5);
    let mut limited = Scene::read(&upper, &limited, &Overrides::default())?;
    let change = limited.duplicate_branch(limited.id("early").unwrap())?.0;
    assert!(limited.apply(change).unwrap_err().to_string().contains("5 at most"));
    assert!(limited.stack.dirty().is_empty());
    assert_eq!(limited.local_lights().1, values);
    Ok(())
}

/// Exercise the ordered definition diff separately from parsing, validating
/// and composing a real layer. Timings are diagnostic, never pass criteria.
#[test]
#[ignore = "large asset library timing"]
fn large_asset_table() -> Result<()> {
    use std::time::Instant;

    let scratch = Scratch::new("large_asset_table");
    let reg = Registry::core();
    scratch.file(
        "built.edits/shapes.ron",
        include_str!("../../../assets/scenes/yard/built.edits/shapes.ron"),
    );
    for n in [1_000, 5_000, 10_000, 20_000] {
        let mut extra = String::from("\"model\": {\n");
        for i in 0..n {
            use std::fmt::Write;
            writeln!(
                extra,
                r#""yard:post{i}": (from: Made(by: "core:box", with: (size: (4, 48, 4), material: "oak"))),"#
            )?;
        }
        let file = scratch.file(
            "yard.scene.ron",
            &yard_text().replacen("\"model\": {", &extra, 1),
        );
        let start = Instant::now();
        let mut scene = Scene::read(&file, &reg, &Overrides::default())?;
        let read = start.elapsed();
        assert!(scene.stage.defs.get("model").unwrap().len() >= n);
        let before = scene.stage.clone();
        let start = Instant::now();
        let undo = scene.apply(Change::Rename {
            id: IdText("lantern".into()),
            name: "the lantern".into(),
        })?;
        let rename = start.elapsed();
        let start = Instant::now();
        for _ in 0..3 {
            assert!(crate::scene::costs_between(&before, &scene.stage, &reg).is_empty());
        }
        let diff = start.elapsed() / 3;
        let start = Instant::now();
        scene.apply(undo)?;
        let undo = start.elapsed();
        eprintln!("{n} models, read {read:?}, rename {rename:?}, undo {undo:?}, unchanged definition diff {diff:?}");
        assert_eq!(before, scene.stage);
    }
    Ok(())
}

#[test]
fn definition_revision_survives_entity_edits_and_tracks_hidden_rows() -> Result<()> {
    let scratch = Scratch::new("asset_version");
    let mut scene = yard_in(&scratch);
    let other = yard_in(&scratch);
    let initial = scene.definitions_revision();
    assert_ne!(initial, other.definitions_revision());
    let id = scene.id("lantern").unwrap();
    let handle = scene.world().by_id(id).unwrap();
    let undo = scene.apply(Change::Rename {
        id: IdText("lantern".into()),
        name: "reading lamp".into(),
    })?;
    assert_eq!(scene.definitions_revision(), initial);
    assert_eq!(scene.world().get::<Name>(handle).unwrap().0, "reading lamp");
    scene.apply(undo)?;
    assert_eq!(scene.stage, other.stage);
    assert_eq!(scene.world().by_id(id), Some(handle));
    assert_eq!(scene.definitions_revision(), initial);
    let undo = scene.apply(Change::Group(vec![
        Change::Define {
            kind: "effect".into(),
            name: "first".into(),
            fields: fields("(rate: 1.0)"),
        },
        Change::Define {
            kind: "effect".into(),
            name: "last".into(),
            fields: fields("(rate: 2.0)"),
        },
    ]))?;
    let defined = scene.definitions_revision();
    assert_ne!(defined, initial);
    let hide = scene.apply(Change::SetOff {
        target: Target::Def("effect".into(), "first".into()),
        off: true,
    })?;
    assert_ne!(defined, scene.definitions_revision());
    assert!(scene.stage.definition("effect", "first").is_none());
    assert!(scene.stage.def_defined_in("effect", "first").is_some());
    assert_eq!(
        scene.stage.definition("effect", "last"),
        Some(&fields("(rate: 2.0)"))
    );
    assert_eq!(
        scene.stage.definition_row("effect", "last"),
        Some(scene.defs("effect").count() - 1)
    );
    scene.apply(hide)?;
    assert_ne!(defined, scene.definitions_revision());
    assert_eq!(
        scene.stage.definition("effect", "first"),
        Some(&fields("(rate: 1.0)"))
    );
    scene.apply(undo)?;
    assert_eq!(scene.stage, other.stage);
    Ok(())
}
