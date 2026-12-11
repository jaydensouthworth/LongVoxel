//! Project asset queries. Run before starting the viewer or creating a GPU.
use anyhow::{bail, ensure, Context, Result};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use voxel_scene::assets::{AssetIndex, Impact, ProjectAssets};
use voxel_scene::{Project, Registry};

const USAGE: &str =
    "voxel --assets [--project DIR] [--scene NAME] [--file PATH | --uses KIND NAME]";

enum Query {
    List,
    File(PathBuf),
    Asset(String, String),
}

pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    match report(args, io::stdout().lock()) {
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        other => other,
    }
}

fn report(mut args: impl Iterator<Item = String>, mut out: impl Write) -> Result<()> {
    let mut directory = None;
    let mut scene = None;
    let mut query = Query::List;
    while let Some(flag) = args.next() {
        let mut next = || args.next().context(USAGE);
        match flag.as_str() {
            "--project" => directory = Some(PathBuf::from(next()?)),
            "--scene" => scene = Some(next()?),
            "--file" if matches!(query, Query::List) => query = Query::File(next()?.into()),
            "--uses" if matches!(query, Query::List) => query = Query::Asset(next()?, next()?),
            "--help" => {
                writeln!(out, "{USAGE}")?;
                return Ok(());
            }
            _ => bail!("{USAGE}"),
        }
    }
    let project = if let Some(directory) = directory {
        Project::find(&directory)?
    } else {
        Project::find(&std::env::current_dir()?)
            .or_else(|_| Project::find(&std::env::current_exe()?))?
    };
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    alpine::physics_from(&project.root);
    let index = if let Some(scene) = scene {
        let path = project
            .scene_files()?
            .remove(&scene)
            .with_context(|| format!("unknown project scene {scene:?}"))?;
        let mut index = ProjectAssets::default();
        index.scenes.insert(scene, AssetIndex::read(&path, &reg)?);
        index
    } else {
        project.asset_index(&reg)?
    };
    let mut missing = 0usize;
    let mut matched = 0usize;
    for (name, assets) in &index.scenes {
        for warning in &assets.warnings {
            eprintln!("{name}  warning  {warning}");
        }
        for (path, user) in assets.missing() {
            if !user.role.authoring_only() {
                missing += 1;
            }
            eprintln!(
                "{name}  missing {:?}  {}",
                user.role,
                local(&project, path).display()
            );
        }
        let affected = match &query {
            Query::File(path) => {
                let absolute = project.root.join(path);
                if assets.uses_file(&absolute).is_empty() {
                    continue;
                }
                Some(assets.affected_by_file(&absolute))
            }
            Query::Asset(kind, key) => {
                let impact = assets.affected_by(kind, key);
                if impact.definitions.is_empty() {
                    continue;
                }
                Some(impact)
            }
            Query::List => None,
        };
        matched += 1;
        if let Some(Impact {
            definitions,
            entities,
            whole_scene,
        }) = affected
        {
            if whole_scene {
                writeln!(out, "{name}  whole scene")?;
            } else {
                writeln!(
                    out,
                    "{name}  affected definitions {}  entities {}",
                    definitions.len(),
                    entities.len()
                )?;
            }
            for asset in definitions {
                writeln!(out, "  {}  {}", asset.kind, asset.name)?;
            }
            for id in entities {
                writeln!(out, "  entity  {id}")?;
            }
        } else {
            writeln!(
                out,
                "{name}  definitions {}  inputs {}",
                assets.definitions.len(),
                assets.files.len()
            )?;
            for (path, users) in &assets.files {
                for user in users {
                    let owner = user
                        .asset
                        .as_ref()
                        .map(|a| format!("  {} {}", a.kind, a.name))
                        .unwrap_or_default();
                    writeln!(
                        out,
                        "  {:?}  {}{owner}",
                        user.role,
                        local(&project, path).display()
                    )?;
                }
            }
        }
    }
    if matched == 0 {
        writeln!(out, "No matching scenes")?;
    }
    for (name, err) in &index.failed {
        eprintln!("{name}  {err}");
    }
    ensure!(
        index.failed.is_empty() && missing == 0,
        "{} broken scenes, {missing} missing runtime inputs",
        index.failed.len()
    );
    Ok(())
}

fn local<'a>(project: &Project, path: &'a Path) -> &'a Path {
    path.strip_prefix(&project.root).unwrap_or(path)
}
