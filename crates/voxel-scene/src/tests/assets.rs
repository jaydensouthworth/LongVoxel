use super::*;
use crate::assets::{Asset, AssetIndex, FileRole};

#[test]
fn shipped_scenes_find_clips_actors_voice_files_and_source_geometry() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes");
    let read = |name: &str| {
        AssetIndex::read(
            &root.join(name).join(format!("{name}.scene.ron")),
            &Registry::core(),
        )
    };
    for (scene, rel, kind, key, id) in [
        ("courier", "courier.glb", "mesh", "fox", "courier"),
        ("audio", "chime.wav", "sound", "chime", "sound.chime"),
        (
            "yard-mesh",
            "models/buttress.mtl",
            "model",
            "yard:buttress",
            "imported.buttress",
        ),
        (
            "yard-import",
            "models/arch.vox",
            "model",
            "yard:arch",
            "imported.arch",
        ),
    ] {
        let assets = read(scene)?;
        let file = root.join(scene).join(rel);
        let impact = assets.affected_by_file(&file);
        assert!(
            impact.definitions.contains(&Asset::new(kind, key)),
            "{scene}: {impact:?}"
        );
        assert!(impact.entities.contains(&IdText(id.to_string())));
        assert!(!impact.whole_scene);
        assert!(
            assets.missing().next().is_none(),
            "{scene} {:?}",
            assets.missing().collect::<Vec<_>>()
        );
    }
    let index = read("walker")?;
    let jacket = Asset::new("model", "jacket");
    assert!(index.definitions[&jacket].entities.is_empty());
    assert!(index.direct_use_count(&jacket) > 0);
    let users = index.affected_by("model", "jacket");
    assert!(users.definitions.contains(&Asset::new("rig", "worker")));
    assert!(users.entities.contains(&IdText("worker".into())));
    let palette = read("yard-import")?;
    for material in ["stone", "oak"] {
        assert!(palette
            .affected_by("material", material)
            .entities
            .contains(&IdText("imported.arch".into())));
    }
    let gates = read("waystation")?;
    assert!(gates
        .affected_by("material", "cool")
        .entities
        .contains(&IdText("second/lamp/glass".into())));
    assert!(gates
        .affected_by("material", "pavers")
        .definitions
        .contains(&Asset::new("layer", "ground")));
    Ok(())
}

#[test]
fn scan_moved_project_preserves_shared_users_and_reports_individual_failures() -> Result<()> {
    let dir = Scratch::new("project-assets");
    dir.file(
        "source/project.ron",
        r#"(format:1,name:"demo",scenes:"levels",cache:"cache")"#,
    );
    dir.file(
        "source/audio/shared.ron",
        r#"(format:1,name:"shared",role:Layer,defs:{
        "world":{"main":(depth:5,block:16,voxel_m:0.0625)},
        "material":{"rock":(id:1,look:Hard(albedo:(0.5,0.5,0.5)))},
        "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))),
                 "edits":(is:Edits(store:"../terrain"))},
        "sound":{"bell":(file:"bell.wav"),"music":(file:"unused.wav")}
    })"#,
    );
    for level in ["town", "castle"] {
        dir.file(
            &format!("source/levels/{level}/{level}.scene.ron"),
            r#"(
            format:1,name:"level",role:Scene,layers:[File("../../audio/shared.ron")],
            entities:[(id:"object",off:true,parts:{"AudioEmitter":(sound:"bell")})],
            over:(defs:{"sound":{"music":(file:"music.wav")}})
        )"#,
        );
        dir.file(
            &format!("source/levels/{level}/music.wav"),
            "file in the strongest writer's folder",
        );
    }
    dir.file("source/levels/bad/bad.scene.ron", "(");
    dir.file("source/levels/ignore/file.txt", "unrelated");
    std::fs::rename(dir.0.join("source"), dir.0.join("moved"))?;
    let project = Project::find(&dir.0.join("moved"))?;
    let assets = project.asset_index(&Registry::core())?;
    assert_eq!(assets.failed.len(), 1, "{:?}", assets.failed);
    assert!(assets.failed.contains_key("bad"));
    let bell = project.root.join("audio/bell.wav");
    let affected = assets.users(&bell);
    assert_eq!(
        affected.keys().copied().collect::<Vec<_>>(),
        ["castle", "town"]
    );
    assert_eq!(affected["town"].entities, [IdText("object".into())].into());
    let town = &assets.scenes["town"];
    assert_eq!(town.direct_use_count(&Asset::new("sound", "bell")), 1);
    assert_eq!(town.direct_use_count(&Asset::new("sound", "music")), 0);
    let missing: Vec<_> = town.missing().collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].1.role, FileRole::Sound);
    assert!(
        town.affected_by_file(&project.root.join("audio/shared.ron"))
            .whole_scene
    );
    let music = project.root.join("levels/town/music.wav");
    assert_eq!(
        assets.users(&music).keys().copied().collect::<Vec<_>>(),
        ["town"]
    );
    let side = project.root.join("terrain/regions/123.pack");
    assert!(town
        .affected_by_file(&side)
        .definitions
        .contains(&Asset::new("layer", "edits")));
    std::fs::write(
        &bell,
        "audio bytes are not decoded during authoring queries",
    )?;
    assert!(town.missing().next().is_none());
    Ok(())
}
