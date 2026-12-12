//! Variants are ordinary scene files with a portable reference to the
//! base, including its implicit brush store, and a local edit overlay.
use super::*;
use crate::LayerRef;
use std::collections::HashSet;

impl Project {
    /// Inherit a saved scene in this project. Entity definitions,
    /// procedural layers, media and existing terrain remain linked.
    /// New brush strokes default to a private overlay. Unsaved changes
    /// in an open editing session are not included.
    pub fn create_variant(&self, reg: &Registry, base: &Path, name: &str) -> Result<PathBuf> {
        let dest = self.destination(name)?;
        let origin = base
            .canonicalize()
            .with_context(|| format!("Opening base {}", base.display()))?;
        let scenes = self.scenes_dir.canonicalize()?;
        let relative = origin
            .strip_prefix(&scenes)
            .context("Choose a base scene in this project")?;
        let stem = relative
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .context("Expected a project scene folder")?;
        ensure!(
            relative.components().count() == 2
                && self.scene(stem) == self.scenes_dir.join(relative),
            "Choose a saved project scene as the base"
        );

        let parent = Scene::read(&origin, reg, &Overrides::default())?;
        let mut root = Layer::new(name, Role::Scene);
        let link = Path::new("..").join(relative);
        root.layers.push(LayerRef::File(link.clone()));
        let layers = parent.stage().defs_of::<LayerDef>()?;
        let mut used: HashSet<String> = layers.iter().map(|(n, _)| n.to_string()).collect();
        let mut add = |key: &str, kind: LayerIs| -> Result<()> {
            let mut next = key.to_owned();
            let mut suffix = 1;
            while !used.insert(next.clone()) {
                suffix += 1;
                next = format!("{key}-{suffix}");
            }
            root.defs
                .entry("layer")
                .entry(&next)
                .set("is", raw_of(&kind)?);
            Ok(())
        };
        // With no explicit edit layer the loader normally computes the
        // store name from the topmost scene file. Give the base's implicit
        // store an explicit relative path so its edits stay visible.
        if !layers
            .iter()
            .any(|(_, d)| matches!(d.is, LayerIs::Edits { .. }))
        {
            let filename = parent
                .edit_store_path("edits")
                .and_then(Path::file_name)
                .context("Base has no implicit edit store")?;
            add(
                "edits",
                LayerIs::Edits {
                    store: link.with_file_name(filename),
                    ground: false,
                    standing: false,
                },
            )?;
        }
        let store = parent.stores.last().context("Base has no edit layer")?;
        // Manual placement lists remain below sculpting in the sampler.
        add(
            "additions",
            LayerIs::Placed {
                models: Vec::new(),
                by: PlacementBy::List,
            },
        )?;
        add(
            "sculpt",
            LayerIs::Edits {
                store: "sculpt.edits".into(),
                ground: store.ground,
                standing: store.standing,
            },
        )?;
        self.publish_scene(reg, name, dest, root)
    }
}
