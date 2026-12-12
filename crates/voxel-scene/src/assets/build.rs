use super::*;
use crate::{
    animation::Rig,
    audio::Sound,
    builtin::{BallAsk, BoxAsk, FlatAsk},
    hand,
    import::ImportSource,
    kinds::{LayerDef, LayerIs, MaterialDef, ModelDef, ModelRef, Placed},
    mesh::Mesh,
    Fields, Kind, LayerRef, Part, Record, RefTo, Template,
};
use voxel_engine::place::VoxelModel;

impl AssetIndex {
    fn file(&mut self, path: &Path, role: FileRole, key: Option<&Asset>) {
        self.files
            .entry(resolve(path))
            .or_default()
            .insert(FileUse {
                role,
                asset: key.cloned(),
            });
    }

    pub(crate) fn collect(
        stack: &Stack,
        stage: &Stage,
        reg: &Registry,
        scan: Scan,
    ) -> Result<Self> {
        let mut index = Self::default();
        for layer in stack.source_layers() {
            index.file(&layer.path, FileRole::SceneLayer, None);
            for under in &layer.layers {
                if let LayerRef::Made { by, .. } = under {
                    if let Some(files) = reg.maker_inputs.get(by.as_str()) {
                        let project = Project::find(layer.path.parent().unwrap_or(Path::new(".")))?;
                        for file in files {
                            index.file(&project.root.join(file), FileRole::GameData, None);
                        }
                    }
                }
                if let LayerRef::Places(path) = under {
                    index.file(
                        &layer.path.parent().unwrap_or(Path::new("")).join(path),
                        FileRole::Places,
                        None,
                    );
                }
            }
        }
        index.deferred_places.extend(
            stack
                .places()
                .filter(|(_, place)| !place.resident)
                .map(|(_, place)| resolve(&place.file)),
        );
        let mut compiler = stack.template_compiler(stage, reg)?;
        for (kind, defs) in stage.defs.iter() {
            let metadata = reg.def_kind(kind);
            for (name, fields) in defs.iter() {
                let asset = Asset::new(kind, name);
                let mut def = Definition {
                    defined_in: stage.def_defined_in(kind, name).map(resolve),
                    ..Default::default()
                };
                references(metadata, fields, &mut def.uses);
                let source = |field: &str, file: &Path| -> Result<PathBuf> {
                    let path = stage
                        .def_field_written_in(kind, name, field)
                        .with_context(|| format!("{kind} {name:?} has no source for {field}"))?;
                    Ok(path.parent().unwrap_or(Path::new("")).join(file))
                };
                if let Some(files) = metadata.and_then(|k| k.files) {
                    for (field, file) in files(fields)
                        .with_context(|| format!("collecting files for {kind} {name:?}"))?
                    {
                        index.file(&source(field, &file)?, FileRole::GameData, Some(&asset));
                    }
                }
                match kind {
                    Template::NAME => {
                        let spec = fields.to::<Template>()?.resolved(stage, name)?;
                        for file in std::iter::once(&spec.file).chain(&spec.patches) {
                            index.file(file, FileRole::Template, Some(&asset));
                        }
                        match compiler.compile(name) {
                            Ok(template) => {
                                for base in &template.inherits {
                                    def.uses.insert(Asset::new(Template::NAME, base));
                                }
                                for file in &template.files {
                                    index.file(file, FileRole::Template, Some(&asset));
                                }
                                for (row, _) in &template.rows {
                                    entity_refs(reg, stage, row, &mut def.uses)?;
                                }
                            }
                            Err(error) if scan != Scan::Inspect => {
                                return Err(error)
                                    .with_context(|| format!("collecting template {name:?}"))
                            }
                            Err(error) => {
                                // A broken, as yet unused template can be repaired
                                // without losing access to unrelated assets.
                                index.warnings.insert(format!("{error:#}"));
                                compiler = stack.template_compiler(stage, reg)?;
                            }
                        }
                    }
                    LayerDef::NAME => match fields.to::<LayerDef>()?.is {
                        LayerIs::Edits { store, .. } => {
                            index.file(&source("is", &store)?, FileRole::Edits, Some(&asset))
                        }
                        LayerIs::Placed { models, .. } => {
                            for model in models {
                                def.uses.insert(model_asset(stage, &model));
                            }
                        }
                        LayerIs::Generator { kind, with } if kind == "core:flat" => {
                            let flat = with.into_rust::<FlatAsk>()?;
                            for name in [flat.surface, flat.under] {
                                if !name.is_empty() {
                                    def.uses.insert(Asset::new(MaterialDef::NAME, &name));
                                }
                            }
                        }
                        _ => {}
                    },
                    ModelDef::NAME => match stage.model_ref(name)? {
                        ModelRef::File(path) => {
                            index.file(&path, FileRole::Model, Some(&asset));
                            match std::fs::File::open(&path)
                                .map_err(anyhow::Error::from)
                                .and_then(|f| VoxelModel::lvm_header(std::io::BufReader::new(f)))
                            {
                                Ok((_, palette)) => {
                                    for (_, material) in palette {
                                        def.uses.insert(Asset::new(MaterialDef::NAME, &material));
                                    }
                                }
                                Err(e) if scan != Scan::Inspect => {
                                    return Err(e).with_context(|| {
                                        format!("model {name:?} at {}", path.display())
                                    })
                                }
                                Err(e) => {
                                    index.warnings.insert(format!(
                                        "model {name:?} at {}: {e:#}",
                                        path.display()
                                    ));
                                }
                            }
                            if scan != Scan::Runtime {
                                if let Err(e) = index.import_inputs(&path, &asset) {
                                    if scan == Scan::Authoring {
                                        return Err(e)
                                            .with_context(|| format!("inputs of model {name:?}"));
                                    }
                                    index
                                        .warnings
                                        .insert(format!("inputs of model {name:?}: {e:#}"));
                                }
                            }
                        }
                        ModelRef::Made { by, with } => {
                            let mat = match by.as_str() {
                                "core:box" => Some(with.into_rust::<BoxAsk>()?.material),
                                "core:ball" => Some(with.into_rust::<BallAsk>()?.material),
                                _ => None,
                            };
                            if let Some(material) = mat {
                                def.uses.insert(Asset::new(MaterialDef::NAME, &material));
                            }
                        }
                    },
                    Rig::NAME => {
                        for bone in fields.to::<Rig>()?.parts {
                            def.uses.insert(model_asset(stage, &bone.model));
                        }
                    }
                    Sound::NAME | Mesh::NAME => {
                        let (path, role) = if kind == Sound::NAME {
                            (
                                source("file", &fields.to::<Sound>()?.file)?,
                                FileRole::Sound,
                            )
                        } else {
                            (source("file", &fields.to::<Mesh>()?.file)?, FileRole::Mesh)
                        };
                        index.file(&path, role, Some(&asset));
                        if scan != Scan::Runtime && path.with_extension("source.ron").is_file() {
                            if let Err(e) = index.import_inputs(&path, &asset) {
                                if scan == Scan::Authoring {
                                    return Err(e)
                                        .with_context(|| format!("inputs of {kind} {name:?}"));
                                }
                                index
                                    .warnings
                                    .insert(format!("inputs of {kind} {name:?}: {e:#}"));
                            }
                        }
                    }
                    _ => {}
                }
                for key in &def.uses {
                    index
                        .dependants
                        .entry(key.clone())
                        .or_default()
                        .insert(asset.clone());
                }
                index.definitions.insert(asset, def);
            }
        }
        let mut direct = BTreeSet::new();
        for row in stage.entities() {
            direct.clear();
            entity_refs(reg, stage, row, &mut direct)?;
            for key in &direct {
                index
                    .definitions
                    .entry(key.clone())
                    .or_default()
                    .entities
                    .push(row.id.clone());
            }
        }
        for key in index.dependants.keys() {
            index.definitions.entry(key.clone()).or_default();
        }
        for (k, item) in &index.definitions {
            if item.defined_in.is_none() {
                index
                    .warnings
                    .insert(format!("no active definition for {} {:?}", k.kind, k.name));
            }
        }
        Ok(index)
    }

    fn import_inputs(&mut self, path: &Path, asset: &Asset) -> Result<()> {
        let metadata = path.with_extension("source.ron");
        if metadata.is_file() {
            self.file(&metadata, FileRole::ImportMetadata, Some(asset));
        }
        let Some(mut source) = ImportSource::read(path)? else {
            return Ok(());
        };
        self.file(&source.source, FileRole::ImportSource, Some(asset));
        if source.inputs.is_empty() {
            // Legacy recipes have no input list. Discover the OBJ/VOX and
            // every material library only on this explicit authoring query.
            source = ImportSource::snapshot(&source.source, &source.fallback)?;
        }
        for input in source.inputs {
            self.file(&input.path, FileRole::ImportSource, Some(asset));
        }
        Ok(())
    }
}

fn references(metadata: Option<&Kind>, fields: &Fields, out: &mut BTreeSet<Asset>) {
    if let Some(scan) = metadata.and_then(|kind| kind.refs) {
        scan(fields, &mut |r| {
            if let RefTo::Def { kind, name } = r {
                out.insert(Asset::new(kind, name));
            }
        });
    }
}

fn model_asset(stage: &Stage, name: &str) -> Asset {
    let set = hand::model_key(stage, name).map_or(name, |(set, _)| set);
    Asset::new(ModelDef::NAME, set)
}

fn entity_refs(
    reg: &Registry,
    stage: &Stage,
    row: &Record,
    out: &mut BTreeSet<Asset>,
) -> Result<()> {
    if let Some(link) = &row.from {
        out.insert(Asset::new(Template::NAME, link));
    }
    for (kind, fields) in row.parts.iter() {
        if kind == Placed::NAME {
            let placed = fields.to::<Placed>()?;
            out.insert(model_asset(stage, &placed.model));
            out.insert(Asset::new(LayerDef::NAME, &placed.layer));
        }
        references(reg.part_kind(kind), fields, out);
    }
    Ok(())
}
