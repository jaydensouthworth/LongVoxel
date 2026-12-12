//! Compare the SVO a GPU sees with the exact editor source at Y=0.
mod common;
use anyhow::Result;
use std::fs;
use voxel_scene::{IdText, Project, Registry, Scene};

#[test]
fn startup_and_private_previews_include_both_sides_of_the_zero_plane() -> Result<()> {
    let root = std::env::temp_dir().join(format!("lv-workshop-{}", IdText::mint()));
    fs::create_dir(&root)?;
    fs::write(
        root.join("project.ron"),
        r#"(format:1,name:"test",cache:"cache",scenes:"scenes")"#,
    )?;
    let project = Project::find(&root)?;
    let reg = Registry::core();
    let file = project.create_scene(&reg, "core:flat", "floor")?;
    let scene = Scene::read(&file, &reg, &Default::default())?;
    for y in [4., 22., -2.] {
        let at = [-5., y, -4.];
        let built = scene.build_voxels_at(at, 0.002)?;
        let source = scene.voxels()?;
        for x in [-4, 0, 3] {
            let pos = [x, -1, -1];
            let center = pos.map(|v| (v as f64 + 0.5) * scene.frame().voxel_m);
            assert_eq!(
                common::material(&built, 0, center),
                Some(source.voxel(pos)),
                "y={y}"
            );
            assert_eq!(
                common::material(&built, 0, [center[0], 0.03125, center[2]]),
                None
            );
        }
        let tree = &built.trees[0];
        let local = [0, 1, 2].map(|a| at[a] * tree.units_per_m + tree.offset[a]);
        assert_eq!(
            voxel_engine::stream::follow_by(local, 4i64.pow(tree.depth), tree.units_per_m),
            [0; 3]
        );
    }
    fs::remove_dir_all(root)?;
    Ok(())
}
