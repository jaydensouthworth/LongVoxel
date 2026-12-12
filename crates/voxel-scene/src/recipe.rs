//! Game-provided starting scenes and generator parameter editing.
//! A recipe writes ordinary layer data once. Only the generator and
//! other runtime components are needed to play the resulting document.
use crate::{
    file::{raw, raw_of},
    kinds::{LayerDef, LayerIs, PlacementBy},
    package::Staging,
    registry::ParameterFields,
    Change, Fields, Ground, Layer, Overrides, Project, Registry, Role, Scene, Target,
};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use voxel_engine::source::{RegionClass, VoxelSource};

type Author = dyn Fn(&Project, &str) -> Result<Layer> + Send + Sync;

#[derive(Clone)]
pub struct SceneRecipe {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    author: Arc<Author>,
}

impl Registry {
    /// Register alongside a game's generators. The new scene receives
    /// the caller's name and path. Its references are relative to the
    /// new scene folder, or project-relative where the kind supports it.
    pub fn scene_recipe(
        &mut self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        author: impl Fn(&Project, &str) -> Result<Layer> + Send + Sync + 'static,
    ) {
        self.recipes.insert(
            id,
            SceneRecipe {
                id,
                title,
                description,
                author: Arc::new(author),
            },
        );
    }

    pub fn scene_recipes(&self) -> impl ExactSizeIterator<Item = &SceneRecipe> {
        self.recipes.values()
    }
}

impl Project {
    pub(crate) fn destination(&self, name: &str) -> Result<PathBuf> {
        ensure!(
            !name.is_empty()
                && name.trim() == name
                && !name.starts_with('.')
                && !name.ends_with('.')
                && !name
                    .chars()
                    .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)),
            "Use a scene name without a path, leading dot or surrounding spaces"
        );
        Ok(self.scene(name))
    }

    /// Write a fresh scene only after the staged layer and its referenced
    /// generator, materials and placeable models have opened successfully.
    pub fn create_scene(&self, reg: &Registry, recipe: &str, name: &str) -> Result<PathBuf> {
        let dest = self.destination(name)?;
        let recipe = reg
            .recipes
            .get(recipe)
            .with_context(|| format!("Unknown scene template {recipe:?}"))?;
        let root = (recipe.author)(self, name)?;
        self.publish_scene(reg, name, dest, root)
    }

    fn publish_scene(
        &self,
        reg: &Registry,
        name: &str,
        dest: PathBuf,
        mut root: Layer,
    ) -> Result<PathBuf> {
        let parent = dest.parent().context("missing scene folder")?;
        let stage = Staging::new(parent)?;
        let file = stage.path.join(dest.file_name().unwrap());
        ensure!(
            root.role == Role::Scene,
            "Scene template must produce a scene root"
        );
        root.path = file.clone();
        root.name = name.into();
        fs::write(&file, root.text(Some(reg)))?;
        let scene = Scene::read(&file, reg, &Overrides::default())?;
        scene.voxels()?;
        drop(scene);
        stage.publish(parent)?;
        Ok(dest)
    }
}

/// Includes defaults filled in by the registered Rust parameter type.
/// Field values are RON, including nested structures and enum variants.
#[derive(Debug, Clone)]
pub struct GeneratorParameters {
    pub layer: String,
    pub kind: String,
    pub fields: Fields,
}

impl Scene {
    pub fn root_file(&self) -> &Path {
        let layers = self.stack().layers();
        &layers[self.stack().file_layer_count() - 1].path
    }

    pub fn generator_parameters(&self) -> Result<GeneratorParameters> {
        self.layer_parameters(self.stage().generator()?.0)
    }

    fn procedural(&self, layer: &str) -> Result<LayerIs> {
        self.defs("layer")
            .find(|(key, _)| *key == layer)
            .with_context(|| format!("No layer {layer:?}"))?
            .1
            .to::<LayerDef>()
            .map(|l| l.is)
    }

    fn parameters<'a>(
        &'a self,
        layer: &'a mut LayerIs,
    ) -> Result<(
        &'a str,
        &'a mut Box<ron::value::RawValue>,
        &'a ParameterFields,
    )> {
        match layer {
            LayerIs::Generator { kind, with } => {
                let registration = self
                    .registry()
                    .generators
                    .get(kind.as_str())
                    .context("Unknown generator")?;
                Ok((kind, with, &registration.fields))
            }
            LayerIs::Placed {
                by: PlacementBy::Rule { kind, with },
                ..
            } => {
                let registration = self
                    .registry()
                    .rules
                    .get(kind.as_str())
                    .context("Unknown placement rule")?;
                Ok((kind, with, &registration.fields))
            }
            _ => anyhow::bail!("Select a procedural layer"),
        }
    }

    /// Reflected settings, including typed defaults, for game-defined
    /// terrain and scatter rules. Manual placements and edit stores
    /// have no procedural parameters.
    pub fn layer_parameters(&self, name: &str) -> Result<GeneratorParameters> {
        let mut layer = self.procedural(name)?;
        let (kind, with, read) = self.parameters(&mut layer)?;
        Ok(GeneratorParameters {
            layer: name.into(),
            kind: kind.into(),
            fields: read(with)?,
        })
    }

    pub fn generator_change(&self, field: &str, value: &str) -> Result<Change> {
        self.layer_parameter_change(self.stage().generator()?.0, field, value)
    }

    /// Change just one setting, leaving its siblings implicit when they
    /// were implicit. The complete model list stays bound to a rule.
    /// Apply with Scene::plan_world_change so generation runs off the UI.
    pub fn layer_parameter_change(&self, name: &str, field: &str, value: &str) -> Result<Change> {
        let mut layer = self.procedural(name)?;
        let (kind, with, read) = self.parameters(&mut layer)?;
        let all = read(with)?;
        ensure!(
            all.get(field).is_some(),
            "{kind} has no parameter {field:?}"
        );
        let mut written = with.into_rust::<Fields>()?;
        written.set(field, raw(value)?);
        *with = raw(&written.text())?;
        let typed = read(with)?;
        ensure!(all != typed, "{field} is unchanged");
        Ok(Change::Set {
            target: Target::Def("layer".into(), name.into()),
            kind: String::new(),
            field: "is".into(),
            value: Some(raw_of(&layer)?),
        })
    }
}

struct Empty;
impl VoxelSource for Empty {
    fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
        RegionClass::Empty
    }
    fn child_mask(&self, _: [i64; 3], _: i64) -> u64 {
        0
    }
    fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
        0
    }
}

pub(crate) fn register(reg: &mut Registry) {
    reg.validate_generator::<crate::builtin::FlatAsk>("core:flat", |ask, world| {
        ensure!(
            ask.top_m.is_finite() && ask.depth_m.is_finite() && ask.depth_m >= 0.,
            "core:flat requires a finite height and a non-negative finite depth"
        );
        ensure!(
            ask.top_m.abs() + ask.depth_m < i64::MAX as f64 * world.voxel_m * 0.5,
            "core:flat height or depth exceeds the signed voxel range"
        );
        Ok(())
    });
    reg.generator::<()>("core:empty", |_, _, _| {
        Ok(Ground {
            source: Arc::new(Empty),
            terrain: None,
        })
    });
    reg.scene_recipe(
        "core:empty",
        "Empty",
        "Camera, sun and palette on an empty construction grid",
        |_, _| {
            let mut layer = starter()?;
            layer.defs.entry("layer").entry("base").set(
                "is",
                raw_of(&LayerIs::Generator {
                    kind: "core:empty".to_owned(),
                    with: raw("()")?,
                })?,
            );
            Ok(layer)
        },
    );
    reg.scene_recipe(
        "core:flat",
        "Workshop",
        "Level ground for building with voxel brushes, models and prefabs",
        |_, _| starter(),
    );
}

fn starter() -> Result<Layer> {
    Layer::parse(
        Path::new("starter.scene.ron"),
        include_str!("recipe/starter.scene.ron"),
    )
}

mod variant;

#[cfg(test)]
mod tests;
