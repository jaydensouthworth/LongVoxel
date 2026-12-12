use super::*;
use crate::{
    animation::{ActorKind, Marker},
    audio::{AudioEmitter, Playback},
    import::MediaKind::{Mesh, Sound},
    mesh::MeshActor,
    package::{Manifest, PackageOptions},
};
use std::fs;

const FOX: &[u8] = include_bytes!("../../../../assets/scenes/courier/courier.glb");
const CHIME: &[u8] = include_bytes!("../../../../assets/scenes/audio/chime.wav");
const STEP: &[u8] = include_bytes!("../../../../assets/scenes/footsteps/left.wav");

fn fixture(dir: &Scratch) -> Result<(Project, Scene)> {
    let start = dir.file(
        "author/project.ron",
        r#"(format:1,name:"clips",scenes:"scenes",cache:"cache")"#,
    );
    let project = Project::find(&start)?;
    let file = dir.file(
        "author/scenes/start/start.scene.ron",
        r#"(format:1,name:"start",role:Scene,
        defs:{"world":{"main":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "layer":{"ground":(is:Generator(kind:"core:flat",with:(surface:"rock")))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()})])"#,
    );
    fs::write(project.root.join("fox.glb"), FOX)?;
    fs::write(project.root.join("chime.WAV"), CHIME)?;
    Ok((
        project,
        Scene::read(&file, &Registry::core(), &Overrides::default())?,
    ))
}

fn actor() -> Result<Record> {
    Record::new("runner", "").with(&MeshActor {
        mesh: "fox".into(),
        clip: "stride".into(),
        phase_s: 0.,
        speed: 1.,
        looping: true,
    })
}

#[test]
fn runtime_and_source_packages_follow_managed_mesh_and_sound_after_relocation() -> Result<()> {
    let dir = Scratch::new("media-package");
    let (project, mut s) = fixture(&dir)?;
    let reg = Registry::core();
    let mut revisions = Vec::new();
    for (kind, file, name) in [(Mesh, "fox.glb", "fox"), (Sound, "chime.WAV", "chime")] {
        let job = s
            .plan_media_import(kind, Path::new("../../").join(file).as_path(), None)?
            .run()?;
        let out = s.commit_media_import(job)?;
        assert_eq!(name, out.name);
        assert!(out.undo.is_some());
        assert!(out
            .path
            .starts_with(project.root.join("scenes/start/imports")));
        assert_eq!(s.media_file(kind, name)?, out.path);
        assert!(!s.media_source(kind, name)?.unwrap().needs_reimport());
        revisions.push(out.path.strip_prefix(&project.root)?.to_owned());
        let same = s.plan_media_reimport(kind, name)?.run()?;
        assert!(s.commit_media_import(same)?.undo.is_none());
    }
    let row = actor()?.with(&AudioEmitter {
        sound: "chime".into(),
        playback: Playback::OnMarker("foot.left".into()),
        ..Default::default()
    })?;
    s.apply(Change::Add(row))?;
    let id = s.id("runner").unwrap();
    let t = s.timeline(id, ActorKind::Mesh, None, &s.meshes()?)?;
    s.apply(t.set_markers(
        &s,
        vec![Marker {
            t: 0.3,
            name: "foot.left".into(),
        }],
    )?)?;
    s.save()?;
    for (name, sources) in [("player", false), ("studio", true)] {
        let folder = dir.0.join(name);
        project.package(
            &folder,
            &reg,
            &PackageOptions {
                scenes: ["start".into()].into(),
                sources,
                ..Default::default()
            },
        )?;
        for rel in &revisions {
            assert!(folder.join(rel).is_file());
            assert_eq!(
                folder.join(rel).with_extension("source.ron").is_file(),
                sources
            );
        }
        for source in ["fox.glb", "chime.WAV"] {
            assert_eq!(folder.join(source).is_file(), sources);
        }
    }
    fs::rename(&project.root, dir.0.join("moved"))?;
    for name in ["player", "studio"] {
        let folder = dir.0.join(name);
        Manifest::verify(&folder, &reg)?;
        let file = Project::find(&folder)?.scene("start");
        let copy = Scene::read(&file, &reg, &Overrides::default())?;
        let meshes = copy.meshes()?;
        let tl = copy.timeline(copy.id("runner").unwrap(), ActorKind::Mesh, None, &meshes)?;
        assert_eq!(tl.markers[0].name, "foot.left");
        assert_eq!(copy.audio().len(), 1);
        let clip = voxel_audio::Clip::read(&copy.audio()[0].file)?;
        assert!(clip.sample_rate() > 0 && !clip.samples().is_empty());
        for (kind, key) in [(Mesh, "fox"), (Sound, "chime")] {
            let source = copy.media_source(kind, key)?;
            assert_eq!(source.is_some(), name == "studio");
            if let Some(source) = source {
                assert!(source.source.starts_with(&folder));
                assert!(!source.needs_reimport());
            }
        }
    }
    Ok(())
}

#[test]
fn reject_incompatible_mesh_revisions_and_recover_sound_with_undo() -> Result<()> {
    let dir = Scratch::new("media-replace");
    let (project, mut s) = fixture(&dir)?;
    for (kind, file) in [(Mesh, "fox.glb"), (Sound, "chime.WAV")] {
        let plan = s.plan_media_import(kind, &project.root.join(file), None)?;
        s.commit_media_import(plan.run()?)?;
    }
    let mut row = actor()?;
    row.off = true;
    s.apply(Change::Add(row))?;
    s.save()?;
    let mesh = s.media_file(Mesh, "fox")?;
    let sound = s.media_file(Sound, "chime")?;
    let mut changed = FOX.to_vec();
    let i = changed.windows(6).position(|s| s == b"stride").unwrap();
    changed[i..i + 6].copy_from_slice(b"stride".to_ascii_uppercase().as_slice());
    fs::write(project.root.join("fox.glb"), changed)?;
    assert!(s.media_source(Mesh, "fox")?.unwrap().needs_reimport());
    let job = s.plan_media_reimport(Mesh, "fox")?.run()?;
    assert!(s.commit_media_import(job).is_err());
    assert_eq!(s.media_file(Mesh, "fox")?, mesh);
    assert!(!s.has_unsaved_changes());
    fs::write(project.root.join("chime.WAV"), b"bad")?;
    assert!(s.plan_media_reimport(Sound, "chime")?.run().is_err());
    fs::write(project.root.join("chime.WAV"), STEP)?;
    let job = s.plan_media_reimport(Sound, "chime")?.run()?;
    let stale = s.plan_media_reimport(Sound, "chime")?.run()?;
    let out = s.commit_media_import(job)?;
    assert!(s.commit_media_import(stale).is_err());
    assert_ne!(out.path, sound);
    assert_eq!(fs::read(&out.path)?, STEP);
    let redo = s.apply(out.undo.unwrap())?;
    assert_eq!(s.media_file(Sound, "chime")?, sound);
    assert_eq!(fs::read(&sound)?, CHIME);
    assert!(!s.has_unsaved_changes());
    s.apply(redo)?;
    assert_eq!(s.media_file(Sound, "chime")?, out.path);
    assert_eq!(
        fs::read_dir(sound.parent().unwrap().parent().unwrap())?.count(),
        3
    );
    Ok(())
}

#[test]
fn cancelled_and_concurrent_imports_cannot_overwrite_other_revisions() -> Result<()> {
    let dir = Scratch::new("media-cancel");
    let (project, mut s) = fixture(&dir)?;
    let path = project.root.join("fox.glb");
    assert!(s.plan_media_import(Sound, &path, None).is_err());
    let jobs = (0..3)
        .map(|_| s.plan_media_import(Mesh, &path, None))
        .collect::<Result<Vec<_>>>()?;
    let mut prepared = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|j| scope.spawn(move || j.run()))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    drop(prepared.pop());
    let a = s.commit_media_import(prepared.pop().unwrap())?;
    let b = s.commit_media_import(prepared.pop().unwrap())?;
    assert_ne!(a.name, b.name);
    assert_eq!(fs::read(&a.path)?, FOX);
    assert_eq!(fs::read(&b.path)?, FOX);
    assert_eq!(
        fs::read_dir(a.path.parent().unwrap().parent().unwrap())?.count(),
        2
    );
    Ok(())
}
