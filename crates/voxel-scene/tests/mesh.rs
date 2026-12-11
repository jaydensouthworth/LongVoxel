use anyhow::Result;
use glam::{DVec3, Vec3};
use std::{fs, path::Path};
use voxel_scene::{
    mesh::{Asset, Poses},
    Overrides, Registry, Scene,
};

const GLB: &[u8] = include_bytes!("../../../assets/scenes/courier/courier.glb");
const SCENE: &str = include_str!("../../../assets/scenes/courier/courier.scene.ron");

fn scene() -> Result<Scene> {
    Scene::read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/courier/courier.scene.ron"),
        &Registry::core(),
        &Overrides::default(),
    )
}

#[test]
fn weighted_vertices_stay_in_bounds_and_selection_follows_the_skin_at_signed_2000_km() -> Result<()>
{
    let scene = scene()?;
    let id = scene.id("courier").unwrap();
    let mut actors = scene.meshes()?;
    let asset = actors.asset("fox").unwrap();
    assert_eq!(
        asset.clips().map(|c| c.0).collect::<Vec<_>>(),
        ["look", "stride"]
    );
    assert_eq!(actors.joint_count(), 15);
    assert!(asset.geometry().vertices.iter().any(|v| v.weights[1] > 0.));
    let mut poses = Poses::default();
    let mut reference = None;
    for x in [0., -2_000_000., 2_000_000.] {
        let at = DVec3::new(x, x, -x);
        let eye = at + DVec3::new(3., 1.125, 0.);
        actors.actors_mut().next().unwrap().root.at = at.to_array();
        for frame in 0..24 {
            actors.pose(frame as f64 * 0.05, eye, &mut poses)?;
            let bounds = poses.bounds(id).unwrap();
            let g = actors.asset("fox").unwrap().geometry();
            for v in &g.vertices {
                let point = eye + v.skinned(&poses.frame().joints).as_dvec3();
                assert!(point.cmpge(bounds.lo.into()).all() && point.cmple(bounds.hi.into()).all());
            }
            let hit = actors.pick(&poses, eye, -DVec3::X, 5.)?.unwrap();
            assert_eq!(hit.entity, id);
            assert!((2.6..3.05).contains(&hit.distance_m));
            assert!(hit.normal.x > 0.);
            assert!(actors
                .pick(&poses, eye, -DVec3::X, hit.distance_m - 0.001)?
                .is_none());
            assert!(actors.pick(&poses, eye, DVec3::Y, 5.)?.is_none());
            if frame == 3 {
                let pose = (poses.frame().joints.clone(), hit.triangle, hit.distance_m);
                if let Some(saved) = &reference {
                    assert_eq!(&pose, saved);
                } else {
                    reference = Some(pose);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn time_sampling_wraps_in_reverse_and_holds_clamped_poses() -> Result<()> {
    let mut actors = scene()?.meshes()?;
    let mut poses = Poses::default();
    let duration = actors
        .asset("fox")
        .unwrap()
        .clips()
        .find(|c| c.0 == "stride")
        .unwrap()
        .1;
    let eye = DVec3::new(34., 9., 32.);
    actors.pose(duration * 0.25, eye, &mut poses)?;
    let first = poses.frame().joints.clone();
    actors.pose(duration * 0.75, eye, &mut poses)?;
    assert_ne!(poses.frame().joints, first);
    actors.actors_mut().next().unwrap().speed = -1.;
    actors.pose(duration * 0.75, eye, &mut poses)?;
    assert_eq!(poses.frame().joints, first);
    actors.actors_mut().next().unwrap().looping = false;
    actors.pose(0., eye, &mut poses)?;
    let start = poses.frame().joints.clone();
    actors.pose(15., eye, &mut poses)?;
    assert_eq!(poses.frame().joints, start);
    actors.actors_mut().next().unwrap().clip = "missing".into();
    assert!(actors.pose(0., eye, &mut poses).is_err());
    Ok(())
}

#[test]
fn branch_edits_batch_instances_and_do_not_reopen_mesh_files() -> Result<()> {
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = Temp(std::env::temp_dir().join(format!("courier-scene-{}", std::process::id())));
    fs::create_dir_all(&dir.0)?;
    let file = dir.0.join("courier.scene.ron");
    let source = dir.0.join("courier.glb");
    fs::write(&file, SCENE)?;
    fs::write(&source, GLB)?;
    let read = || Scene::read(&file, &Registry::core(), &Overrides::default());
    let mut s = read()?;
    let basis = s.game_save_basis()?;
    fs::write(&source, static_glb())?;
    assert!(s.check_game_save_basis(Some(basis)).is_err());
    fs::write(&source, GLB)?;
    let mut actors = s.meshes()?;
    fs::remove_file(&source)?;
    let original = s.id("courier").unwrap();
    let (change, other) = s.duplicate_branch(original)?;
    s.apply(change)?;
    assert!(actors.try_sync_instances(&s)?);
    assert_eq!(actors.actors().len(), 2);
    assert_eq!(actors.assets().len(), 1);
    let mut poses = Poses::default();
    actors.pose(0., DVec3::ZERO, &mut poses)?;
    assert_eq!(poses.frame().batches.len(), 1);
    assert_eq!(poses.frame().batches[0].count, 2);
    assert_eq!(poses.frame().joints.len(), 30);
    assert!(poses.bounds(other).is_some());
    let restore = s.apply(s.delete_branch(original)?)?;
    assert!(actors.try_sync_instances(&s)?);
    assert_eq!(actors.actors()[0].id, other);
    s.apply(restore)?;
    fs::write(&source, GLB)?;
    s.save()?;
    let reopened = read()?.meshes()?;
    assert_eq!(reopened.actors().len(), 2);
    assert!(reopened.actors().iter().any(|a| a.id == other));
    Ok(())
}

fn static_glb() -> Vec<u8> {
    // A hierarchy with child first, non-indexed triangle and material tint.
    let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[1]}],
        "nodes":[{"translation":[0,2,0],"mesh":0},{"children":[0],"scale":[1,2,1]}],
        "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.125,0.5,1,1]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}]}"#.to_vec();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut out = b"glTF".to_vec();
    for n in [2, 64 + json.len() as u32, json.len() as u32] {
        out.extend(n.to_le_bytes());
    }
    out.extend(b"JSON");
    out.extend(json);
    out.extend(36u32.to_le_bytes());
    out.extend(b"BIN\0");
    for n in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
        out.extend(n.to_le_bytes());
    }
    out
}

#[test]
fn accepts_unskinned_geometry_and_rejects_malformed_streams() -> Result<()> {
    let input = static_glb();
    let model = Asset::from_glb(&input)?;
    assert_eq!(model.geometry().joints, 1);
    assert_eq!(model.geometry().indices, [0, 1, 2]);
    assert_eq!(
        Vec3::from(model.geometry().vertices[0].albedo),
        Vec3::new(0.125, 0.5, 1.)
    );
    for n in 0..input.len() {
        assert!(Asset::from_glb(&input[..n]).is_err());
    }
    let change = |src: &[u8], tag: &str, byte| {
        let mut bytes = src.to_vec();
        let pos = src
            .windows(tag.len())
            .position(|s| s == tag.as_bytes())
            .unwrap();
        bytes[pos + tag.len() - 1] = byte;
        bytes
    };
    for bad in [
        change(&input, r#""POSITION":0"#, b'7'),
        change(&input, r#""count":3"#, b'0'),
        change(&input, r#""count":3"#, b'6'),
        change(&input, r#""children":[0"#, b'1'),
        change(&input, r#""componentType":5126"#, b'3'),
        change(GLB, r#""node":10"#, b'9'),
    ] {
        assert!(Asset::from_glb(&bad).is_err());
    }
    Ok(())
}
