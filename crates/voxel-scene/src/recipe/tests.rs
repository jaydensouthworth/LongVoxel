use super::*;
use crate::{CodeInfo, IdText};
use voxel_engine::edit::Shape;

struct Scratch(Project);

impl Scratch {
    fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(format!("lv-document-{}", IdText::mint()));
        fs::create_dir(&root)?;
        fs::write(
            root.join("project.ron"),
            r#"(format:1,name:"testing",cache:".cache",scenes:"levels")"#,
        )?;
        Ok(Self(Project::find(&root)?))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0.root);
    }
}

#[test]
fn publish_only_valid_scenes_inside_project_without_replacing_anything() -> Result<()> {
    let root = Scratch::new()?;
    let p = &root.0;
    let mut reg = Registry::core();
    for invalid in [
        "",
        ".",
        "..",
        "/path",
        "../test",
        r"sub\folder",
        "a/b",
        "../new",
        "a\nb",
        ".git",
        "a:",
        "trailing ",
        " a",
    ] {
        assert!(
            p.create_scene(&reg, "core:flat", invalid).is_err(),
            "{invalid:?}"
        );
    }
    let empty = p.create_scene(&reg, "core:empty", "Test Bay")?;
    let old = fs::read(&empty)?;
    let blank = Scene::read(&empty, &reg, &Default::default())?;
    assert!(blank.terrain()?.is_none());
    assert_eq!(blank.voxels()?.voxel([-4, -5, 6]), 0);
    assert_eq!(blank.frame().voxel_m, 0.0625);
    assert!(blank.generator_parameters()?.fields.0.is_empty());
    assert!(p.create_scene(&reg, "core:flat", "Test Bay").is_err());
    assert_eq!(fs::read(&empty)?, old);
    reg.scene_recipe("broken", "Broken", "", |_, _| {
        Ok(Layer::new("bad", Role::Scene))
    });
    assert!(p.create_scene(&reg, "broken", "Invalid").is_err());
    assert_eq!(fs::read_dir(&p.scenes_dir)?.count(), 1);
    assert_eq!(p.scene_files()?["Test Bay"], empty);
    Ok(())
}

#[test]
fn generated_surface_and_authored_voxels_rebuild_undo_and_reopen_independently() -> Result<()> {
    let root = Scratch::new()?;
    let reg = Registry::core();
    let file = root.0.create_scene(&reg, "core:flat", "Land")?;
    let open = || Scene::read(&file, &reg, &Default::default());
    let mut scene = open()?;
    let height = |s: &Scene| s.terrain().unwrap().unwrap().height_m(0., 0., 1.);
    let point = [-19, 10, 1];
    let check = |s: &Scene| {
        assert_eq!(
            s.voxels().unwrap().voxel(point),
            s.material("clay").unwrap()
        )
    };
    assert_eq!(height(&scene), 0.);
    assert_eq!(
        scene
            .generator_parameters()?
            .fields
            .get("depth_m")
            .unwrap()
            .get_ron(),
        "0.5"
    );
    assert!(scene.generator_change("depth_m", "0.5").is_err());
    assert!(scene.generator_change("height", "4.5").is_err());
    assert!(scene.generator_change("top_m", "true").is_err());
    for (field, value) in [("top_m", "NaN"), ("depth_m", "inf"), ("top_m", "1.0e30")] {
        let invalid = scene.generator_change(field, value)?;
        assert!(scene.apply(invalid).is_err());
        assert!(!scene.has_unsaved_changes());
    }
    scene.apply(Change::Voxels {
        layer: "edits".into(),
        material: "clay".into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
    })?;
    let invalid = scene.generator_change("surface", r#""no-such-material""#)?;
    assert!(scene.plan_world_change(invalid)?.run().is_err());
    check(&scene);
    let change = scene.generator_change("top_m", "0.25")?;
    let stage = scene.plan_world_change(change)?.run()?;
    assert_eq!(height(&scene), 0.);
    assert_eq!(height(stage.scene()), 0.25);
    check(stage.scene());
    let (undo, _) = stage.install(&mut scene)?;
    let (redo, _) = scene.plan_world_change(undo)?.run()?.install(&mut scene)?;
    assert_eq!(height(&scene), 0.);
    check(&scene);
    scene.plan_world_change(redo)?.run()?.install(&mut scene)?;
    scene.save()?;
    assert!(!fs::read_to_string(&file)?.contains("depth_m"));
    let reopened = open()?;
    check(&reopened);
    assert_eq!(height(&reopened), 0.25);
    Ok(())
}

#[test]
fn game_code_can_supply_its_own_recipe_and_omitted_fields() -> Result<()> {
    #[derive(serde::Serialize, serde::Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Sector {
        seed: u64,
        lanes: [f64; 2],
    }

    let root = Scratch::new()?;
    let mut reg = Registry::core();
    reg.pack(
        "game",
        CodeInfo {
            version: 1,
            fingerprint: 52,
        },
    );
    reg.generator::<Sector>("game:dust", |_, _, _| {
        Ok(Ground {
            source: Arc::new(Empty),
            terrain: None,
        })
    });
    reg.scene_recipe("game:spiral", "Spiral", "", |project, name| {
        assert_eq!(project.name, "testing");
        assert_eq!(name, "Spiral 02");
        let mut doc = starter()?;
        doc.needs.push("game".into());
        doc.defs
            .entry("layer")
            .entry("base")
            .set("is", raw(r#"Generator(kind:"game:dust",with:(seed:12))"#)?);
        Ok(doc)
    });
    let file = root.0.create_scene(&reg, "game:spiral", "Spiral 02")?;
    let mut scene = Scene::read(&file, &reg, &Default::default())?;
    assert_eq!(scene.generator_parameters()?.kind, "game:dust");
    let change = scene.generator_change("lanes", "(1.5,2.75)")?;
    scene
        .plan_world_change(change)?
        .run()?
        .install(&mut scene)?;
    let updated: Sector = scene.generator_parameters()?.fields.to()?;
    assert_eq!(updated.lanes, [1.5, 2.75]);
    assert_eq!(updated.seed, 12);
    Ok(())
}

#[test]
fn save_as_isolates_inherited_stores_and_includes_unsaved_brush_work() -> Result<()> {
    let project = Scratch::new()?;
    let p = &project.0;
    let reg = Registry::core();
    let base = p.create_scene(&reg, "core:flat", "base")?;
    let file = p.scene("derived");
    fs::create_dir(file.parent().unwrap())?;
    fs::write(
        &file,
        r#"(format:1,name:"derived",role:Scene,layers:[File("../base/base.scene.ron")])"#,
    )?;
    let open = |path: &Path| Scene::read(path, &reg, &Default::default());
    let mut s = open(&file)?;
    let point = [25, 64, 32];
    let material = |s: &Scene| s.voxels().unwrap().voxel(point);
    let paint = |name: &str| Change::Voxels {
        layer: "edits".into(),
        material: name.into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
    };
    s.apply(paint("jade"))?;
    s.save()?;
    let plan = s.plan_save_as("stale")?;
    s.apply(paint("clay"))?;
    assert!(plan.run().is_err());
    assert!(!p.scene("stale").parent().unwrap().exists());
    s.apply(Change::Rename {
        id: IdText("view".into()),
        name: "Scouting camera".into(),
    })?;
    let copy = s.plan_save_as("annex")?.run()?;
    assert!(s.has_unsaved_changes());
    assert_eq!(material(&open(&base)?), s.material("jade").unwrap());
    assert_eq!(
        open(&file)?.stage().entity("view").unwrap().name,
        "Main camera"
    );
    let mut independent = open(&copy)?;
    assert_eq!(
        independent.stage().entity("view").unwrap().name,
        "Scouting camera"
    );
    assert_eq!(material(&independent), s.material("clay").unwrap());
    independent.apply(paint("linen"))?;
    independent.save()?;
    assert_eq!(material(&open(&copy)?), s.material("linen").unwrap());
    assert_eq!(material(&open(&base)?), s.material("jade").unwrap());
    s.save()?;
    assert_eq!(material(&open(&base)?), s.material("clay").unwrap());
    assert_eq!(material(&open(&copy)?), s.material("linen").unwrap());
    assert!(s.plan_save_as("annex")?.run().is_err());
    Ok(())
}

#[test]
fn save_as_carries_scene_local_templates_and_implicit_store_after_source_moves() -> Result<()> {
    use crate::package::PackageOptions;
    let scratch = Scratch::new()?;
    let reg = Registry::core();
    let foreign = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = scratch.0.root.join("playground");
    foreign.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into()].into(),
            ..Default::default()
        },
    )?;
    let p = Project::find(&dir)?;
    let original = p.scene("waystation");
    let mut s = Scene::read(&original, &reg, &Default::default())?;
    let point = [-2, 240, 0];
    s.apply(Change::Voxels {
        layer: "edits".into(),
        material: "gold".into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
    })?;
    let (_, variant) = s.template_variant(s.id("third").unwrap(), "welcoming")?;
    s.apply(variant)?;
    let (_, share) = s.share_template_changes(s.id("first").unwrap())?;
    s.apply(share)?;
    let path = s.plan_save_as("crossroads")?.run()?;
    fs::rename(original.parent().unwrap(), scratch.0.root.join("relocated"))?;
    let again = Scene::read(&path, &reg, &Default::default())?;
    assert_eq!(again.stage().entities(), s.stage().entities());
    assert_eq!(again.voxels()?.voxel(point), s.material("gold").unwrap());
    let index = again.asset_index()?;
    assert!(index.missing().next().is_none());
    use crate::assets::Asset;
    assert!(index.definitions[&Asset::new("template", "welcoming")]
        .uses
        .contains(&Asset::new("template", "gate")));
    let package = scratch.0.root.join("build");
    p.package(
        &package,
        &reg,
        &PackageOptions {
            scenes: ["crossroads".into()].into(),
            ..Default::default()
        },
    )?;
    fs::rename(&p.scenes_dir, scratch.0.root.join("undocked"))?;
    let bundled = Scene::read(
        &Project::find(&package)?.scene("crossroads"),
        &reg,
        &Default::default(),
    )?;
    assert_eq!(bundled.stage().entities(), again.stage().entities());
    assert!(bundled.asset_index()?.missing().next().is_none());
    Ok(())
}

#[test]
fn array_rules_keep_models_and_restore_implicit_parameters_on_undo() -> Result<()> {
    let reg = Registry::core();
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(&p.scene("arcade"), &reg, &Overrides::default())?;
    let rule = |s: &Scene| s.layer_parameters("gallery");
    let original = rule(&s)?;
    assert_eq!(original.kind, "core:array");
    let before = s.stage().defs_of::<LayerDef>()?[1].1.clone();
    assert!(s.layer_parameter_change("props", "count", "(1,1)").is_err());
    assert!(s
        .layer_parameter_change("gallery", "count", "true")
        .is_err());
    assert!(s
        .layer_parameter_change("gallery", "count", "(11,7)")
        .is_err());
    let change = s.layer_parameter_change("gallery", "count", "(2,3)")?;
    let plan = s.plan_world_change(change)?;
    let (undo, _) = plan.run()?.install(&mut s)?;
    assert_eq!(
        rule(&s)?
            .fields
            .get("count")
            .unwrap()
            .into_rust::<(u32, u32)>()?,
        (2, 3)
    );
    let LayerIs::Placed { models, .. } = &s.stage().defs_of::<LayerDef>()?[1].1.is else {
        panic!("lost placement")
    };
    assert_eq!(models, &["arch"]);
    s.plan_world_change(undo)?.run()?.install(&mut s)?;
    assert_eq!(rule(&s)?.fields, original.fields);
    assert_eq!(s.stage().defs_of::<LayerDef>()?[1].1, before);
    Ok(())
}

#[test]
fn undo_and_redo_recognize_the_written_rows_and_voxels_across_rebuilds() -> Result<()> {
    let root = Scratch::new()?;
    let reg = Registry::core();
    let file = root.0.create_scene(&reg, "core:flat", "Work")?;
    let open = || Scene::read(&file, &reg, &Default::default());
    let mut s = open()?;
    let point = [0, 4, 0];
    let rename = |name: &str| Change::Rename {
        id: IdText("sun".into()),
        name: name.into(),
    };
    let stroke = Change::Voxels {
        layer: "edits".into(),
        material: "clay".into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
    };
    let both = Change::Group(vec![rename("Star"), stroke.clone()]);
    let original = fs::read(&file)?;
    let undo = s.apply(both.clone())?;
    assert!(s.has_unsaved_changes());
    let redo = s.apply(undo)?;
    assert!(!s.has_unsaved_changes());
    assert!(s.save()?.is_empty());
    assert_eq!(fs::read(&file)?, original);
    let undo = s.apply(redo)?;
    assert!(s.has_unsaved_changes());
    s.save()?;
    let redo = s.apply(undo)?;
    assert!(s.has_unsaved_changes());
    let undo = s.apply(redo)?;
    assert!(!s.has_unsaved_changes());
    assert!(s.save()?.is_empty());
    let generator = s.generator_change("top_m", "-10.0")?;
    let (back, _) = s.plan_world_change(generator)?.run()?.install(&mut s)?;
    assert!(s.has_unsaved_changes());
    s.plan_world_change(back)?.run()?.install(&mut s)?;
    assert!(!s.has_unsaved_changes());
    let redo = s.apply(undo)?;
    assert!(s.has_unsaved_changes());
    s.apply(redo)?;
    assert!(!s.has_unsaved_changes());

    let stale = s.apply(rename("Renamed"))?;
    let remove = s.apply(Change::Rename {
        id: IdText("view".into()),
        name: "A second edit".into(),
    })?;
    s.apply(stale)?;
    assert!(s.has_unsaved_changes());
    assert!(!s.save()?.is_empty());
    assert_eq!(
        open()?.stage().entity("view").unwrap().name,
        "A second edit"
    );
    s.apply(remove)?;
    s.save()?;

    // An external writer between brush and undo cannot be hidden by
    // taking the same number of steps back through the history.
    let other = [100, 30, -17];
    let clay = s.material("clay").unwrap();
    let brush = s.apply(stroke)?;
    s.edit_layer("edits")?.edit(|layer| {
        layer.fill(
            Shape::Box {
                lo: other,
                hi: other,
            },
            clay,
        )
    });
    s.apply(brush)?;
    assert!(s.has_unsaved_changes());
    s.save()?;
    assert_eq!(open()?.voxels()?.voxel(other), clay);
    Ok(())
}

#[test]
fn palette_edits_keep_painted_voxels_history_and_stable_slots() -> Result<()> {
    use crate::{kinds::Look, Cost};
    let root = Scratch::new()?;
    let reg = Registry::core();
    let file = root.0.create_scene(&reg, "core:flat", "Palette")?;
    let open = || Scene::read(&file, &reg, &Default::default());
    let mut scene = open()?;
    let install = |s: &mut Scene, c| s.plan_world_change(c)?.run()?.install(s).map(|r| r.0);
    let name = "signal red";
    let base = scene.new_material(Some("clay"))?;
    assert_ne!(base.id, scene.material("clay").unwrap());
    for bad in ["", "  ", " air", "clay", "air", "x\ny"] {
        assert!(scene.define_material(bad, &base).is_err());
    }
    let change = scene.define_material(name, &base)?;
    let undo_add = install(&mut scene, change)?;
    assert_eq!(scene.material_definition(name)?, base);
    assert!(scene.define_material("stale copy", &base).is_err());
    assert!(scene.material_change(name, &base).is_err());
    let mut def = base.clone();
    def.emission = f32::NAN;
    assert!(scene.material_change(name, &def).is_err());
    def.emission = 2.25;
    let (change, cost) = scene.material_change(name, &def)?;
    assert_eq!(cost, Cost::Reupload);
    scene.drain();
    let undo_glow = scene.apply(change)?;
    assert_eq!(scene.drain(), vec![Cost::Reupload]);
    let point = [482, 32, -57];
    let undo_paint = scene.apply(Change::Voxels {
        layer: "edits".into(),
        material: name.into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
    })?;
    def.look = Look::Hard {
        albedo: [1., 0.01, 0.02],
        vary: 0.16,
        drift: 0.08,
    };
    let (change, cost) = scene.material_change(name, &def)?;
    assert_eq!(cost, Cost::World);
    let undo_color = install(&mut scene, change)?;
    scene.save()?;
    for s in [&scene, &open()?] {
        assert_eq!(s.material_definition(name)?, def);
        assert_eq!(s.voxels()?.voxel(point), base.id);
        assert!(!s.has_unsaved_changes());
    }
    let redo_color = install(&mut scene, undo_color)?;
    assert!(scene.has_unsaved_changes());
    // Removing a referenced material must fail without changing the scene.
    assert!(scene.plan_world_change(undo_add.clone())?.run().is_err());
    let redo_paint = scene.apply(undo_paint)?;
    let redo_glow = scene.apply(undo_glow)?;
    let redo_add = install(&mut scene, undo_add)?;
    assert_eq!(scene.material(name), None);
    assert_eq!(scene.voxels()?.voxel(point), 0);
    assert!(scene.has_unsaved_changes());
    install(&mut scene, redo_add)?;
    scene.apply(redo_glow)?;
    scene.apply(redo_paint)?;
    install(&mut scene, redo_color)?;
    assert!(!scene.has_unsaved_changes());
    assert_eq!(scene.material_definition(name)?, def);
    assert_eq!(scene.voxels()?.voxel(point), base.id);
    Ok(())
}

#[test]
fn variants_inherit_world_brush_stores_and_entities_with_private_overlays() -> Result<()> {
    use crate::package::PackageOptions;
    for implicit in [false, true] {
        let scratch = Scratch::new()?;
        let p = &scratch.0;
        let reg = Registry::core();
        let file = p.create_scene(&reg, "core:flat", "Base")?;
        if implicit {
            let mut layer = starter()?;
            layer.name = "Base".into();
            layer
                .defs
                .entry("layer")
                .0
                .retain(|(key, _)| key != "edits");
            fs::write(&file, layer.text(Some(&reg)))?;
        }
        let open = |file: &Path| Scene::read(file, &reg, &Default::default());
        let at = [-22, 76, 0];
        let fresh = [310, 59, 200];
        let paint = |s: &mut Scene, point, mat: &str| -> Result<()> {
            let layer = s.edit_layer_names().next_back().unwrap().to_string();
            s.apply(Change::Voxels {
                layer,
                material: mat.into(),
                brush: Shape::Box {
                    lo: point,
                    hi: point,
                },
            })?;
            Ok(())
        };
        let check = |s: &Scene, p, mat: &str| {
            assert_eq!(s.voxels().unwrap().voxel(p), s.material(mat).unwrap())
        };
        let mut base = open(&file)?;
        paint(&mut base, at, "clay")?;
        base.save()?;
        let child = p.create_variant(&reg, &file, "Autumn")?;
        assert!(p.create_variant(&reg, &file, "Autumn").is_err());
        assert!(p.create_variant(&reg, &file, "../Lost").is_err());
        let mut autumn = open(&child)?;
        check(&autumn, at, "clay");
        assert_eq!(
            autumn.edit_layer_names().collect::<Vec<_>>(),
            ["edits", "sculpt"]
        );
        assert!(autumn.shared_edit_store("edits"));
        assert!(!autumn.shared_edit_store("sculpt"));
        assert!(!base.shared_edit_store("edits"));
        paint(&mut autumn, at, "jade")?;
        autumn.apply(Change::Rename {
            id: IdText("view".into()),
            name: "Bridge".into(),
        })?;
        autumn.save()?;
        check(&open(&file)?, at, "clay");
        assert_eq!(
            open(&file)?.stage().entity("view").unwrap().name,
            "Main camera"
        );
        paint(&mut base, fresh, "carbon")?;
        base.apply(Change::Rename {
            id: IdText("sun".into()),
            name: "Sunset".into(),
        })?;
        base.save()?;
        let nested = p.create_variant(&reg, &child, "Dusk")?;
        let mut dusk = open(&nested)?;
        assert_eq!(dusk.edit_layer_names().next_back(), Some("sculpt-2"));
        check(&dusk, at, "jade");
        check(&dusk, fresh, "carbon");
        paint(&mut dusk, at, "linen")?;
        dusk.save()?;
        check(&open(&child)?, at, "jade");
        let bundle = p.root.join("runtime");
        p.package(
            &bundle,
            &reg,
            &PackageOptions {
                scenes: ["Dusk".into()].into(),
                ..Default::default()
            },
        )?;
        fs::rename(&p.scenes_dir, p.root.join("source-moved"))?;
        let relocated = open(&Project::find(&bundle)?.scene("Dusk"))?;
        check(&relocated, at, "linen");
        check(&relocated, fresh, "carbon");
        assert_eq!(relocated.stage().entity("view").unwrap().name, "Bridge");
        assert_eq!(relocated.stage().entity("sun").unwrap().name, "Sunset");
    }
    Ok(())
}

#[test]
fn region_capture_paste_and_model_export_survive_reopen_and_undo() -> Result<()> {
    use crate::VoxelStamp;
    use voxel_engine::place::AxisRotation;
    let scratch = Scratch::new()?;
    let p = &scratch.0;
    let reg = Registry::core();
    let file = p.create_scene(&reg, "core:flat", "Garden")?;
    let mut s = Scene::read(&file, &reg, &Default::default())?;
    let box_edit = |lo, hi, m: &str| Change::Voxels {
        layer: "edits".into(),
        brush: Shape::Box { lo, hi },
        material: m.into(),
    };
    let lo = [-11, -39, 13];
    let hi = [4, 6, 20];
    let stale = s.plan_copy_voxels(lo, hi)?;
    s.apply(box_edit([-2, 0, 14], [1, 6, 16], "clay"))?;
    assert!(stale.run().is_err());
    s.apply(box_edit([-3, -37, 18], [-2, 1, 19], "air"))?;
    let stamp = s.plan_copy_voxels(lo, hi)?.run()?;
    assert_eq!(stamp.size(), [16, 46, 8]);
    let grid = stamp.model(&s)?;
    let voxel = |i: usize| [i as i64 % 16, i as i64 / 16 % 46, i as i64 / (16 * 46)];
    let origin = s.voxels()?;
    for (i, &m) in grid.voxels().iter().enumerate() {
        let a = voxel(i);
        let pos = std::array::from_fn(|k| lo[k] + a[k]);
        let value = if pos[1] < -8
            && !((-3..=-2).contains(&pos[0]) && pos[1] >= -37 && (18..=19).contains(&pos[2]))
        {
            s.material("carbon").unwrap()
        } else {
            origin.voxel(pos)
        };
        assert_eq!(m, value, "wrong material at {pos:?}");
    }
    let turn = AxisRotation::from_axes([-3, 2, 1]).unwrap();
    let rotated = stamp.rotated(turn)?;
    assert_eq!(rotated.size(), [8, 46, 16]);
    let at = [-32_000_011, 300, 32_000_017];
    let end = [at[0] + 7, at[1] + 45, at[2] + 15];
    s.apply(box_edit(at, end, "jade"))?;
    s.save()?;
    let jade = s.material("jade").unwrap();
    for air in [false, true] {
        let undo = s.apply(rotated.paste("edits", at, air))?;
        let check = |s: &Scene| {
            let visible = s.voxels().unwrap();
            for (i, &mat) in grid.voxels().iter().enumerate() {
                let [x, y, z] = voxel(i);
                let target = [at[0] + 7 - z, at[1] + y, at[2] + x];
                assert_eq!(
                    visible.voxel(target),
                    if air || mat != 0 { mat } else { jade }
                );
            }
        };
        check(&s);
        let redo = s.apply(undo)?;
        assert!(!s.has_unsaved_changes());
        assert_eq!(s.voxels()?.voxel(at), jade);
        let undo = s.apply(redo)?;
        check(&s);
        s.apply(undo)?;
    }
    assert!(VoxelStamp::dimensions([0; 3], [500; 3]).is_err());
    assert!(VoxelStamp::dimensions([i64::MIN; 3], [0; 3]).is_err());
    assert!(VoxelStamp::dimensions(hi, lo).is_err());
    let invalid = [i64::MAX; 3];
    assert!(s.apply(stamp.paste("edits", invalid, false)).is_err());
    assert!(!s.has_unsaved_changes());
    let exported = s.commit_model_import(s.plan_stamp_model("Lintel", &stamp)?.run()?)?;
    assert_eq!(exported.name, "Lintel");
    assert_eq!(s.bake_model("Lintel")?.voxels(), grid.voxels());
    assert!(s.model_source("Lintel")?.is_none());
    let redo = s.apply(exported.undo.unwrap())?;
    assert!(s.bake_model("Lintel").is_err());
    s.apply(redo)?;
    s.apply(rotated.paste("edits", at, true))?;
    s.save()?;
    let reopened = Scene::read(&file, &reg, &Default::default())?;
    assert_eq!(reopened.bake_model("Lintel")?.voxels(), grid.voxels());
    assert_eq!(
        reopened
            .plan_copy_voxels(at, end)?
            .run()?
            .model(&reopened)?
            .voxels(),
        rotated.model(&reopened)?.voxels()
    );
    Ok(())
}
