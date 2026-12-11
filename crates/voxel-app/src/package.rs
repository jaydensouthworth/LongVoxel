//! Package verification and publication are deliberately windowless.
use anyhow::{bail, ensure, Context, Result};
use std::path::PathBuf;
use voxel_scene::package::{Manifest, PackageOptions, MANIFEST};
use voxel_scene::{Project, Registry};

const USAGE: &str = "voxel --package OUT [--project DIR] [--scene NAME]... [--entry NAME] \
    [--sources] [--include FILE]... [--with-player]\nvoxel --verify-package DIR";

/// The packaged player opens its entry scene when launched by itself.
/// Ordinary development builds and explicit scene names keep their defaults.
pub fn player_entry() -> Result<Option<String>> {
    let exe = std::env::current_exe()?;
    let Some(root) = exe.parent() else {
        return Ok(None);
    };
    if !root.join(MANIFEST).try_exists()? {
        return Ok(None);
    }
    let manifest = Manifest::read(root)?;
    Ok(manifest
        .player
        .filter(|name| root.join(name) == exe)
        .map(|_| manifest.entry))
}

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let verify = args.next().as_deref() == Some("--verify-package");
    let path = args.next().context(USAGE)?;
    if path == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    ensure!(!path.starts_with("--") && !path.is_empty(), "{USAGE}");
    let dir = PathBuf::from(path);
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    let manifest = if verify {
        ensure!(args.next().is_none(), "{USAGE}");
        Manifest::verify(&dir, &reg)?
    } else {
        let mut options = PackageOptions::default();
        let mut project = None;
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--project" => project = Some(PathBuf::from(args.next().context(USAGE)?)),
                "--scene" => {
                    options.scenes.insert(args.next().context(USAGE)?);
                }
                "--entry" => options.entry = Some(args.next().context(USAGE)?),
                "--sources" => options.sources = true,
                "--include" => {
                    options.include.insert(args.next().context(USAGE)?.into());
                }
                "--with-player" => options.player = Some(std::env::current_exe()?),
                _ => bail!("{USAGE}"),
            }
        }
        let project = if let Some(path) = project {
            Project::find(&path)?
        } else {
            Project::find(&std::env::current_dir()?)
                .or_else(|_| Project::find(&std::env::current_exe()?))?
        };
        project.package(&dir, &reg, &options)?
    };
    println!(
        "{} {} in {}  {} scenes  {} files  {} bytes",
        if verify { "Verified" } else { "Packaged" },
        manifest.project,
        dir.display(),
        manifest.scenes.len(),
        manifest.files.len(),
        manifest.total_bytes()
    );
    println!("  entry  {}", manifest.entry);
    for scene in &manifest.scenes {
        println!("  scene  {scene}");
    }
    Ok(())
}
