use super::*;
use crate::package::{Manifest, PackageOptions, MANIFEST};
use std::fs;

fn project(dir: &Scratch) -> Result<Project> {
    let path = dir.file(
        "source/project.ron",
        r#"(format:1,name:"quest",cache:"cache",scenes:"scenes")"#,
    );
    dir.file(
        "source/shared/base.ron",
        r#"(format:1,name:"base",role:Layer,
        defs:{"world":{"main":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"ground":(is:Generator(kind:"core:flat",with:(surface:"rock"))),
                     "terrain":(is:Edits(store:"../edits"))},
            "template":{"portal":(file:"portal.ron")}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()})])"#,
    );
    dir.file(
        "source/shared/portal.ron",
        r#"(format:1,name:"portal",role:Layer,
        entities:[(id:"light",parts:{"Light":(intensity:10.,radius_m:4.)})])"#,
    );
    dir.file(
        "source/scenes/start/start.scene.ron",
        r#"(format:1,name:"start",role:Scene,
        layers:[File("../../shared/base.ron"),Places("places")],
        entities:[(id:"entry",from:"portal")])"#,
    );
    fs::create_dir_all(dir.0.join("source/scenes/start/places"))?;
    dir.file(
        "source/scenes/later/later.scene.ron",
        r#"(format:1,name:"later",role:Scene,
        layers:[File("../../shared/base.ron")],entities:[(id:"exit",from:"portal")])"#,
    );
    dir.file("source/cache/generated.lvw", "not a scene file");
    dir.file("source/shared/game.txt", "story");
    dir.file("source/edits/r.old.lvr", "forgotten");
    dir.file("source/scenes/start/places/design.txt", "private notes");
    Project::find(&path)
}

fn start() -> PackageOptions {
    PackageOptions {
        scenes: ["start".into()].into(),
        ..Default::default()
    }
}

#[test]
fn saved_terrain_members_and_explicit_game_inputs_survive_a_move() -> Result<()> {
    use crate::edit_store::{EditStore, GroundStamp, ProbeBasis};
    use voxel_engine::{
        edit::EditLayer,
        material::{Material, MaterialRegistry},
    };
    let dir = Scratch::new("package-move");
    let project = project(&dir)?;
    let reg = Registry::core();
    let mut terrain = EditLayer::default();
    let mut table = MaterialRegistry::new();
    table.set(1, "rock", Material::solid([0.3; 3], 0., 0.));
    let stamp = GroundStamp {
        generator: "core:flat".into(),
        version: 1,
        probe: 99,
        basis: ProbeBasis::Ground,
    };
    let mut store = EditStore::open(project.root.join("edits"))?;
    terrain.set([9_012_345, -7, -22], 1);
    store.save(Vec::new(), terrain.stored_regions(), &stamp, &table, false)?;
    let old = store.package_files()?[1].clone();
    terrain.set([9_012_347, -7, -22], 1);
    store.save(Vec::new(), terrain.stored_regions(), &stamp, &table, false)?;
    let current = store.package_files()?[1].clone();
    assert_ne!(old, current);
    let mut opt = start();
    opt.include.insert("shared/game.txt".into());
    opt.player = Some(dir.file("bin/runner", "test binary"));
    let out = dir.0.join("build/v1");
    let m = project.package(&out, &reg, &opt)?;
    for file in [
        "project.ron",
        "scenes/start/start.scene.ron",
        "shared/portal.ron",
        "shared/base.ron",
        "shared/game.txt",
        "edits/shapes.ron",
    ] {
        assert!(m.files.contains_key(Path::new(file)), "{file}");
    }
    assert!(m.files.contains_key(current.strip_prefix(&project.root)?));
    assert!(!m.files.contains_key(old.strip_prefix(&project.root)?));
    assert!(out.join("scenes/start/places").is_dir());
    for file in [
        "scenes/later",
        "cache/generated.lvw",
        "edits/r.old.lvr",
        "scenes/start/places/design.txt",
    ] {
        assert!(!out.join(file).exists(), "{file}");
    }
    assert!(!fs::read_to_string(out.join(MANIFEST))?.contains(&dir.0.display().to_string()));
    assert_eq!(
        fs::read_to_string(out.join(m.player.as_ref().unwrap()))?,
        "test binary"
    );
    let moved = dir.0.join("new home");
    fs::rename(&out, &moved)?;
    fs::rename(project.root, dir.0.join("unavailable"))?;
    assert_eq!(m, Manifest::verify(&moved, &reg)?);
    let copied = Project::find(&moved)?;
    let scene = Scene::read(&copied.scene("start"), &reg, &Overrides::default())?;
    assert_eq!(scene.local_lights().1.len(), 1);
    assert!(scene.id("entry/light").is_some());
    fs::write(moved.join("shared/game.txt"), "other")?;
    assert!(
        format!("{:#}", Manifest::verify(&moved, &reg).unwrap_err()).contains("shared/game.txt")
    );
    fs::write(moved.join("shared/game.txt"), "story")?;
    fs::remove_file(moved.join("shared/portal.ron"))?;
    assert!(format!("{:#}", Manifest::verify(&moved, &reg).unwrap_err()).contains("portal.ron"));
    Ok(())
}

#[test]
fn fail_before_publication_and_refuse_to_clobber_any_prior_output() -> Result<()> {
    let dir = Scratch::new("package-atomic");
    let project = project(&dir)?;
    let reg = Registry::core();
    let out = dir.0.join("build");
    let mut opt = start();
    opt.include.insert("shared/missing".into());
    assert!(project.package(&out, &reg, &opt).is_err());
    assert!(!out.exists());
    let mut bad = start();
    bad.scenes.insert("missing".into());
    assert!(project.package(&out, &reg, &bad).is_err());
    assert!(!out.exists());
    // An absolute in-project reference appears to work until staging.
    // The staged project must resolve its own layer at its new path.
    let path = project.scene("start");
    let base = project.root.join("shared/base.ron");
    let original = fs::read_to_string(&path)?;
    let absolute = ron::to_string(&base)?;
    fs::write(
        &path,
        original.replace(r#""../../shared/base.ron""#, &absolute),
    )?;
    assert!(project.package(&out, &reg, &start()).is_err());
    assert!(!out.exists());
    assert!(fs::read_dir(&dir.0)?.all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".building")));
    fs::write(&path, original)?;
    let m = project.package(&out, &reg, &Default::default())?;
    assert_eq!(m.scenes.len(), 2);
    assert_eq!(
        m.files.keys().filter(|p| p.ends_with("portal.ron")).count(),
        1
    );
    let file = out.join(MANIFEST);
    let bytes = fs::read(&file)?;
    assert!(project.package(&out, &reg, &start()).is_err());
    assert_eq!(fs::read(&file)?, bytes);
    let mut wrong = m;
    wrong.files.insert(
        "../elsewhere".into(),
        wrong.files[Path::new("project.ron")].clone(),
    );
    fs::write(file, ron::to_string(&wrong)?)?;
    assert!(format!("{:#}", Manifest::verify(&out, &reg).unwrap_err()).contains("project-relative"));
    Ok(())
}

#[test]
fn named_game_dependencies_resolve_where_the_file_field_was_written() -> Result<()> {
    #[derive(Clone, Serialize, Deserialize)]
    struct Dialog {
        file: PathBuf,
    }
    impl Part for Dialog {
        const NAME: &'static str = "quest:dialog";
    }
    let dir = Scratch::new("package-game");
    let project = project(&dir)?;
    let mut reg = Registry::core();
    reg.def::<Dialog>().files = Some(|fields| Ok(vec![("file", fields.to::<Dialog>()?.file)]));
    let source = project.root.join("shared/base.ron");
    let layer = fs::read_to_string(&source)?;
    fs::write(
        source,
        layer.replace(
            "defs:{",
            r#"defs:{"quest:dialog":{"intro":(file:"never.txt")},"#,
        ),
    )?;
    let path = project.scene("start");
    let text = fs::read_to_string(&path)?;
    fs::write(
        &path,
        text.replace(
            "entities:[",
            r#"over:(defs:{"quest:dialog":{"intro":(file:"here.txt")}}),entities:["#,
        ),
    )?;
    let dialog = dir.file("source/scenes/start/here.txt", "Welcome");
    let index = crate::assets::AssetIndex::read(&path, &reg)?;
    assert!(index
        .affected_by_file(&dialog)
        .definitions
        .contains(&crate::assets::Asset::new("quest:dialog", "intro")));
    let out = dir.0.join("copy");
    let m = project.package(&out, &reg, &start())?;
    assert!(m.files.contains_key(Path::new("scenes/start/here.txt")));
    assert!(!m.files.contains_key(Path::new("shared/never.txt")));
    fs::remove_file(dialog)?;
    assert_eq!(Manifest::verify(&out, &reg)?, m);
    Ok(())
}

#[test]
fn runtime_package_and_authoring_copy_follow_different_import_inputs() -> Result<()> {
    let dir = Scratch::new("package-model");
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let reg = Registry::core();
    let mut opt = PackageOptions {
        scenes: ["yard-mesh".into(), "courier".into(), "audio".into()].into(),
        ..Default::default()
    };
    let runtime = project.package(&dir.0.join("runtime"), &reg, &opt)?;
    opt.sources = true;
    let all = project.package(&dir.0.join("sources"), &reg, &opt)?;
    for file in ["buttress.lvm", "hum.wav", "courier.glb", "yard.scene.ron"] {
        assert!(runtime.files.keys().any(|p| p.ends_with(file)), "{file}");
    }
    for file in ["buttress.mtl", "buttress.obj", "buttress.import.ron"] {
        assert!(!runtime.files.keys().any(|p| p.ends_with(file)));
        assert!(all.files.keys().any(|p| p.ends_with(file)), "{file}");
    }
    assert_eq!(Manifest::verify(&dir.0.join("runtime"), &reg)?, runtime);
    Ok(())
}

#[test]
fn generated_layer_opens_its_own_project_after_a_move() -> Result<()> {
    let dir = Scratch::new("generated-package");
    let project = project(&dir)?;
    let mut reg = Registry::core();
    reg.maker_from("core:story", |_, _, dir| {
        let project = Project::find(dir)?;
        let story = fs::read_to_string(project.root.join("shared/game.txt"))?;
        anyhow::ensure!(story == "story", "read another project's story");
        Ok(crate::MadeLayer {
            layer: Layer::new("dialogue", Role::Layer),
            built: Default::default(),
        })
    });
    reg.maker_input("core:story", "shared/game.txt");
    let source = project.scene("start");
    let original = fs::read_to_string(&source)?;
    fs::write(
        &source,
        original.replace("layers:[", r#"layers:[Made(by:"core:story",with:()),"#),
    )?;
    let output = dir.0.join("portable");
    let mut opts = start();
    opts.entry = Some("later".into());
    assert!(project.package(&output, &reg, &opts).is_err());
    assert!(!output.exists());
    opts.scenes.insert("later".into());
    let built = project.package(&output, &reg, &opts)?;
    assert_eq!(built.entry, "later");
    assert!(built.files.contains_key(Path::new("shared/game.txt")));
    fs::write(project.root.join("shared/game.txt"), "original project")?;
    assert_eq!(Manifest::verify(&output, &reg)?, built);
    Ok(())
}

#[test]
fn only_authoring_builds_require_valid_import_metadata() -> Result<()> {
    let dir = Scratch::new("package-bad-sidecar");
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let reg = Registry::core();
    let mut opts = PackageOptions {
        scenes: ["yard-mesh".into()].into(),
        ..Default::default()
    };
    let stage = dir.0.join("stage");
    project.package(&stage, &reg, &opts)?;
    let broken = stage.join("assets/scenes/yard-mesh/models/buttress.source.ron");
    fs::write(&broken, "unreadable(")?;
    let local = Project::find(&stage)?;
    let playable = local.package(&dir.0.join("runtime"), &reg, &opts)?;
    assert!(!playable
        .files
        .keys()
        .any(|p| p.ends_with("buttress.source.ron")));
    opts.sources = true;
    let author = dir.0.join("author");
    assert!(
        format!("{:#}", local.package(&author, &reg, &opts).unwrap_err())
            .contains("buttress.source.ron")
    );
    assert!(!author.exists());
    Ok(())
}

#[test]
fn cancelling_any_build_phase_leaves_no_partial_copy() -> Result<()> {
    use crate::package::Phase::*;
    let dir = Scratch::new("cancel-package");
    let project = project(&dir)?;
    let reg = Registry::core();
    let out = dir.0.join("builds/test");
    let opt = start();
    for end in [Collect, Copy, Verify, Resolve, Open, Publish] {
        let mut phases = Vec::new();
        let error = project
            .package_with(&out, &reg, &opt, |step| {
                assert!(step.total > step.completed && !step.path.as_os_str().is_empty());
                phases.push(step.phase);
                anyhow::ensure!(step.phase != end, "stopped at {end:?}");
                Ok(())
            })
            .unwrap_err();
        assert!(format!("{error:#}").contains("stopped at"));
        assert_eq!(phases.last(), Some(&end));
        assert!(!out.exists());
        if let Ok(mut builds) = fs::read_dir(out.parent().unwrap()) {
            assert!(builds.next().is_none(), "{end:?} left staging files");
        }
    }
    let built = project.package(&out, &reg, &opt)?;
    let mut checked = 0;
    let verified = Manifest::verify_with(&out, &reg, |step| {
        if step.phase == Verify {
            checked += 1
        }
        Ok(())
    })?;
    assert_eq!(checked, verified.files.len());
    assert_eq!(built, verified);
    Ok(())
}
