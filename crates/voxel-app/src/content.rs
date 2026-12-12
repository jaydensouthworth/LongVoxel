//! The application's content registry is shared by the editor, runtime,
//! import/index tools and package verifier. A game can supply a different
//! registry without adding any branches to the inspector or the renderer.
mod sector;

use anyhow::Result;
use std::path::Path;
use voxel_scene::{Layer, Project, Registry};

pub fn registry() -> Registry {
    let mut code = Registry::core();
    alpine::register(&mut code);
    code.scene_recipe(
        "alpine:range",
        "Alpine range",
        "Stream the Alpine mountain landscape and author a separate layer",
        |project, _| {
            anyhow::ensure!(
                project.scene("alpine").is_file(),
                "This template needs the project's alpine scene"
            );
            Layer::parse(
                Path::new("range.scene.ron"),
                include_str!("content/range.scene.ron"),
            )
        },
    );
    sector::register(&mut code);
    code
}

/// Also useful to headless project tools. The CLI and picker share
/// validation, duplicate-name protection and atomic publication.
pub fn new_scene(mut args: impl Iterator<Item = String>) -> Result<()> {
    const USAGE: &str = "Usage: voxel --new-scene TEMPLATE NAME  or  voxel --new-scene --list";
    let template = args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?;
    let code = registry();
    if template == "--list" {
        for item in code.scene_recipes() {
            println!("{:18} {:18} {}", item.id, item.title, item.description);
        }
    } else {
        let name = args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?;
        anyhow::ensure!(args.next().is_none(), "{USAGE}");
        let project = Project::find(&std::env::current_dir()?)?;
        let file = project.create_scene(&code, &template, &name)?;
        println!("{}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_scene::{Change, IdText, Overrides, Scene, Target};

    #[test]
    fn unrelated_saves_keep_their_basis_and_sky_survives_a_scene_roundtrip() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let course = project.scene("walk-course");
        let mut old = Registry::core();
        alpine::register(&mut old);
        let code = registry();
        let basis = |r| Scene::read(&course, r, &Overrides::default())?.game_save_basis();
        assert_eq!(basis(&code)?, basis(&old)?);
        let tmp = std::env::temp_dir().join(format!("lv-orbit-{}", IdText::mint()));
        std::fs::create_dir(&tmp)?;
        std::fs::write(
            tmp.join("project.ron"),
            r#"(format:1,name:"test",cache:"cache",scenes:"tables")"#,
        )?;
        let p = Project::find(&tmp)?;
        let root = p.create_scene(&code, "orbital:belt", "Orbit")?;
        let open = || Scene::read(&root, &code, &Overrides::default());
        let mut s = open()?;
        assert!(s.terrain()?.is_none());
        let before = s.env_version();
        let b = s.env().backdrop.unwrap();
        let t = voxel_engine::atmosphere::sky_terms(&s.env(), -2_000_000.);
        assert_eq!(t.amb_down, b.ambient);
        assert_eq!(t.amb_up, b.ambient);
        assert_eq!(t.air_density, 0.);
        assert!(t.sun_color.is_finite());
        let undo = s.apply(Change::Set {
            target: Target::Entity(IdText("sky".into())),
            kind: "Air".into(),
            field: "stars".into(),
            value: Some(voxel_scene::file::raw("0.0")?),
        })?;
        assert_eq!(s.env_version(), before + 1);
        assert_eq!(s.env().backdrop.unwrap().stars, 0.);
        s.apply(undo)?;
        assert_eq!(s.env().backdrop, Some(b));
        let edit = s.generator_change("count", "64")?;
        s.plan_world_change(edit)?.run()?.install(&mut s)?;
        s.save()?;
        let read = open()?;
        assert_eq!(read.env().backdrop, Some(b));
        assert_eq!(
            read.generator_parameters()?
                .fields
                .get("count")
                .unwrap()
                .get_ron(),
            "64"
        );
        std::fs::remove_dir_all(tmp)?;
        Ok(())
    }
}
