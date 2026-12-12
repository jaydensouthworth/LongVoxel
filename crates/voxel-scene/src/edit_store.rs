//! On-disk authored voxel edits. Immutable region revisions are written
//! before atomically replacing the small shapes/index file. Readers that
//! already opened an older index can still finish reading its regions.
mod region;
pub use region::{SessionEdits, SessionVoxelRead};

use crate::place::hash_of;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use voxel_engine::edit::archive::{ChunkRecord, RegionKey, ShapeRecord};
use voxel_engine::edit::{EditLayer, Shape};
use voxel_engine::material::MaterialRegistry;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum ProbeBasis {
    #[default]
    TreeCache,
    Ground,
}

impl ProbeBasis {
    fn legacy(&self) -> bool {
        matches!(self, Self::TreeCache)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct GroundStamp {
    pub generator: String,
    pub version: u32,
    pub probe: u64,
    #[serde(default, skip_serializing_if = "ProbeBasis::legacy")]
    pub basis: ProbeBasis,
}

#[derive(Clone, Serialize, Deserialize)]
enum Geometry {
    Ball { c: [f64; 3], r: f64 },
    Box { lo: [i64; 3], hi: [i64; 3] },
}

#[derive(Clone, Serialize, Deserialize)]
struct SavedShape {
    seq: u64,
    shape: Geometry,
    mat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    top: Option<i64>,
}

impl SavedShape {
    fn capture(s: ShapeRecord, materials: &MaterialRegistry) -> Result<Self> {
        let name = materials.name(s.material);
        ensure!(!name.is_empty(), "no name for edit material {}", s.material);
        Ok(Self {
            seq: s.seq, mat: name.into(), top: (s.top != i64::MAX).then_some(s.top),
            shape: match s.shape {
                Shape::Box { lo, hi } => Geometry::Box { lo, hi },
                Shape::Ball { c, r } => Geometry::Ball { c, r },
            },
        })
    }

    fn record(&self, materials: &MaterialRegistry) -> Result<ShapeRecord> {
        let material = materials.id(&self.mat).with_context(|| format!("missing material {:?}", self.mat))?;
        Ok(ShapeRecord {
            seq: self.seq, material, top: self.top.unwrap_or(i64::MAX),
            shape: match self.shape {
                Geometry::Box { lo, hi } => Shape::Box { lo, hi },
                Geometry::Ball { c, r } => Shape::Ball { c, r },
            },
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Index {
    format: u32,
    over: GroundStamp,
    shapes: Vec<SavedShape>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    regions: BTreeMap<RegionKey, u64>,
}

#[derive(Clone)]
pub(crate) struct EditStore {
    dir: PathBuf,
    index: Option<Index>,
    generation: Option<u64>,
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

impl EditStore {
    pub fn open(dir: PathBuf) -> Result<Self> {
        let path = dir.join("shapes.ron");
        let bytes = read_optional(&path)?;
        let index = bytes
            .as_deref()
            .map(ron::de::from_bytes::<Index>)
            .transpose()
            .with_context(|| format!("reading edit index {}", path.display()))?;
        if let Some(index) = &index {
            ensure!(
                index.format == 1,
                "unrecognized edit index format {}",
                index.format
            );
        }
        Ok(Self {
            dir,
            index,
            generation: bytes.as_deref().map(hash_of),
        })
    }

    fn region(&self, [x, y, z]: RegionKey, hash: u64) -> PathBuf {
        self.dir.join(format!("r.{x}.{y}.{z}.{hash:016x}.lvr"))
    }

    fn region_bytes(&self, key: RegionKey, hash: u64) -> Result<Vec<u8>> {
        let path = self.region(key, hash);
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            hash_of(&bytes) == hash,
            "damaged edit region {}",
            path.display()
        );
        Ok(bytes)
    }

    pub fn index_hash(&self) -> Option<u64> { self.generation }

    /// Only the generation named by the committed index belongs to a
    /// packaged scene. Older content-addressed regions can coexist with it.
    pub(crate) fn package_files(&self) -> Result<Vec<PathBuf>> {
        let Some(index) = &self.index else { return Ok(Vec::new()) };
        let mut paths = vec![self.dir.join("shapes.ron")];
        for (&key, &hash) in &index.regions {
            self.region_bytes(key, hash)?;
            paths.push(self.region(key, hash));
        }
        Ok(paths)
    }

    pub fn exists(&self) -> bool {
        self.index.is_some()
    }

    pub fn ground_note(&self, stamp: &GroundStamp) -> Option<String> {
        self.index.as_ref().filter(|i| i.over != *stamp).map(|i| {
            if i.over.generator == stamp.generator && i.over.version == stamp.version && i.over.basis != stamp.basis {
                return format!("{} uses an older tree-cache ground probe; its edits were read over {} v{}",
                    self.dir.display(), stamp.generator, stamp.version);
            }
            format!(
                "{} was authored over {} v{} probe {:016x}; current ground is {} v{} probe {:016x}",
                self.dir.display(),
                i.over.generator,
                i.over.version,
                i.over.probe,
                stamp.generator,
                stamp.version,
                stamp.probe
            )
        })
    }

    pub fn load(&self, materials: &MaterialRegistry, clean_budget: usize) -> Result<EditLayer> {
        let Some(index) = &self.index else {
            return Ok(EditLayer::default());
        };
        let shapes = index.shapes.iter().map(|s| s.record(materials)).collect::<Result<Vec<_>>>()
            .with_context(|| format!("reading edit shapes in {}", self.dir.display()))?;
        let mut layer = EditLayer::from_records(&shapes, &BTreeMap::new())?;
        layer.set_clean_budget(clean_budget);
        if !index.regions.is_empty() {
            let snapshot = region::SnapshotDir::new()?;
            for (&key, &hash) in &index.regions {
                let path = self.region(key, hash);
                region::open(&path, &snapshot, key, hash, &index.over, materials, &mut layer)
                    .with_context(|| format!("reading {}", path.display()))?;
            }
        }
        layer.mark_archive_saved(self.generation.unwrap());
        Ok(layer)
    }

    pub fn generation(&self, stamp: &GroundStamp) -> Option<u64> {
        self.index.as_ref().filter(|i| i.over == *stamp).and(self.generation)
    }

    pub fn save(
        &mut self,
        saved_shapes: Vec<ShapeRecord>,
        records: BTreeMap<RegionKey, Vec<ChunkRecord>>,
        stamp: &GroundStamp,
        materials: &MaterialRegistry,
        changed_only: bool,
    ) -> Result<Vec<PathBuf>> {
        if saved_shapes.is_empty() && records.is_empty() && self.index.is_none() {
            return Ok(Vec::new());
        }
        let shapes = saved_shapes.into_iter().map(|s| SavedShape::capture(s, materials)).collect::<Result<Vec<_>>>()?;
        let index_path = self.dir.join("shapes.ron");
        std::fs::create_dir_all(&self.dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join(".write.lock"))?;
        lock.lock()?;
        let current = read_optional(&index_path)?;
        ensure!(
            current.as_deref().map(hash_of) == self.generation,
            "authored edits changed on disk in {}",
            self.dir.display()
        );
        let mut written = Vec::new();
        let mut regions = if changed_only {
            self.index.as_ref().context("missing base edit manifest")?.regions.clone()
        } else {
            BTreeMap::new()
        };
        for (key, records) in records {
            if records.is_empty() {
                regions.remove(&key);
                continue;
            }
            let old_hash = self
                .index
                .as_ref()
                .and_then(|i| i.regions.get(&key))
                .copied();
            let old = old_hash.map(|h| self.region_bytes(key, h)).transpose()?;
            let bytes = region::encode(key, &records, stamp, materials, old.as_deref())?;
            let hash = hash_of(&bytes);
            regions.insert(key, hash);
            if old.as_deref() != Some(bytes.as_slice()) {
                let path = self.region(key, hash);
                let temporary = path.with_extension("writing");
                let mut file = File::create(&temporary)?;
                std::io::Write::write_all(&mut file, &bytes)?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(temporary, &path)?;
                if let Err(e) = region::write_outline(&path, &bytes, &records, hash) {
                    log::warn!("could not cache the index for {}: {e:#}", path.display());
                }
                written.push(path);
            }
        }
        let index = Index {
            format: 1,
            over: stamp.clone(),
            shapes,
            regions,
        };
        let mut text =
            ron::ser::to_string_pretty(&index, ron::ser::PrettyConfig::new().depth_limit(3))?;
        text.push('\n');
        if current.as_deref() != Some(text.as_bytes()) {
            crate::write::write_file(&index_path, &text)?;
            written.push(index_path);
        }
        self.generation = Some(hash_of(text.as_bytes()));
        self.index = Some(index);
        Ok(written)
    }
}

#[derive(Clone)]
pub(crate) struct StoredLayer {
    pub name: String,
    pub store: EditStore,
    pub ground: bool,
    pub standing: bool,
    pub saved_revision: Option<u64>,
    observed: u64,
    versions: crate::change::revision::Versions,
}

impl StoredLayer {
    // Direct users of the shared Edited source need not go through Scene.
    // A skipped revision breaks the history chain, even if the next change
    // is an otherwise valid inverse of an earlier brush.
    fn observe(&mut self, revision: u64) {
        if revision != self.observed {
            self.versions.invalidate();
            self.observed = revision;
        }
    }

    pub fn wrote(&mut self, revision: u64) {
        self.observe(revision);
        self.versions.write();
        self.saved_revision = Some(revision);
    }

    pub fn brushed(&mut self, previous: u64, edge: crate::change::revision::Edge) -> crate::change::revision::Edge {
        self.observe(previous);
        let inverse = self.versions.apply(edge);
        self.observed = previous.wrapping_add(1);
        self.saved_revision = if self.versions.changed() { None } else { Some(self.observed) };
        inverse
    }

    // After a rebuild an equivalent new source starts its cache revision
    // at zero. Carry across the content identities, including unsaved work.
    pub fn inherit(&mut self, old: &Self, revision: u64) {
        self.versions = old.versions;
        self.observed = old.observed;
        self.observe(revision);
        self.observed = 0;
        self.saved_revision = (old.saved_revision == Some(revision)).then_some(0);
    }

    pub fn needs_write(&mut self) {
        self.saved_revision = None;
        self.versions = Default::default();
        self.versions.invalidate();
    }

    pub fn open(stack: &crate::Stack, stage: &crate::Stage) -> Result<Vec<Self>> {
        use crate::kinds::{LayerDef, LayerIs};
        let mut result = Vec::new();
        for (name, def) in stage.defs_of::<LayerDef>()? {
            if let LayerIs::Edits {
                store,
                ground,
                standing,
            } = def.is
            {
                let origin = stage
                    .def_field_written_in("layer", name, "is")
                    .context("edit layer has no source file")?;
                let dir = origin
                    .parent()
                    .context("edit layer has no parent directory")?
                    .join(store);
                ensure!(
                    !result.iter().any(|s: &Self| s.store.dir == dir),
                    "two edit layers share {}",
                    dir.display()
                );
                result.push(Self {
                    name: name.to_owned(),
                    store: EditStore::open(dir)?,
                    ground,
                    standing,
                    saved_revision: Some(0),
                    observed: 0,
                    versions: Default::default(),
                });
            }
        }
        if result.is_empty() {
            let root = &stack.layers()[stack.file_layer_count() - 1].path;
            let name = root
                .file_name()
                .context("scene has no filename")?
                .to_string_lossy();
            let stem = name
                .strip_suffix(".scene.ron")
                .or_else(|| name.strip_suffix(".ron"))
                .unwrap_or(&name);
            result.push(Self {
                name: String::from("edits"),
                store: EditStore::open(root.with_file_name(format!("{stem}.edits")))?,
                ground: false,
                standing: false,
                saved_revision: Some(0),
                observed: 0,
                versions: Default::default(),
            });
        }
        Ok(result)
    }
}

impl GroundStamp {
    /// Sample generated ground and procedural instances at fixed absolute
    /// coordinates. World units and typed generator settings can change
    /// ground outside the samples. Render cache formats, window dimensions
    /// and packing code have no bearing on an authored edit's substrate.
    pub fn of(
        stage: &crate::Stage,
        reg: &crate::Registry,
        source: &dyn voxel_engine::source::VoxelSource,
    ) -> Result<Self> {
        let (_, generator, params) = stage.generator()?;
        let version = reg
            .packs
            .get(crate::registry::pack_of(&generator))
            .context("generator pack missing")?
            .version;
        let mut hash = crate::key::KeyHasher::new();
        let world = stage.world()?;
        hash.value(&world.voxel_m);
        hash.value(&world.block);
        hash.u64(world.place_seed);
        let make = reg.generators.get(generator.as_str()).context("generator missing")?;
        hash.u64((make.key)(&params)?);
        for (x, z) in [
            (0, 0),
            (8192, 8192),
            (512000, 475136),
            (-3276800, 256),
            (3276800, -256),
        ] {
            for (y, cell) in [(0, 256), (496, 1), (16384, 64)] {
                let o = [x, y, z];
                let mut mats = [0; 64];
                let mask = source.sample_block(o, cell, &mut mats, &mut [0.; 3]);
                hash.u64(mask);
                for (i, m) in mats.iter().enumerate() {
                    if mask & (1 << i) != 0 {
                        hash.bytes(&[*m]);
                    }
                }
                if source.instance_block() > 0 {
                    if let Some(hit) =
                        source.instance_at(o.map(|v| {
                            v.div_euclid(source.instance_block()) * source.instance_block()
                        }))
                    {
                        hash.u64(u64::from(hit.prefab));
                        for v in hit.block {
                            hash.u64(u64::from(v));
                        }
                    }
                }
            }
        }
        Ok(Self {
            generator,
            version,
            probe: hash.finish(),
            basis: ProbeBasis::Ground,
        })
    }
}

impl EditStore {
    pub fn same_file(&self, other: &EditStore) -> bool {
        self.dir == other.dir
    }
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

pub(crate) fn remap(
    layer: &EditLayer,
    old: &MaterialRegistry,
    new: &MaterialRegistry,
) -> Result<EditLayer> {
    let id = |m| {
        new.id(old.name(m))
            .with_context(|| format!("authored voxels require material {:?}", old.name(m)))
    };
    let mut shapes = layer.stored_shapes();
    for s in &mut shapes {
        s.material = id(s.material)?;
    }
    let ids=std::array::from_fn(|i| new.id(old.name(i as u8)));
    if let Some(rebound) = layer.rebind_pages(&shapes, &ids)? { return Ok(rebound); }
    let mut regions = layer.try_stored_regions()?;
    for r in regions.values_mut() {
        for chunk in r {
            for m in &mut chunk.materials {
                *m = id(*m)?;
            }
        }
    }
    EditLayer::from_records(&shapes, &regions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_engine::material::Material;

    // Run setup and loading as separate processes so peak RSS describes loading.
    #[test]
    #[ignore = "edit-region memory measurement"]
    fn measured_region_load() {
        let dir = PathBuf::from(std::env::var_os("LV_EDIT_MEASURE_DIR").unwrap());
        let mut table = MaterialRegistry::new();
        table.set(9, "ice", Material::solid([1.0; 3], 0., 0.));
        let mut store = EditStore::open(dir).unwrap();
        if !store.exists() {
            let stamp = GroundStamp { generator: "core:flat".into(), version: 1, probe: 99, basis: ProbeBasis::Ground };
            let mut layer = EditLayer::default();
            for region in -32..32 {
                for z in 0..16 {
                    for x in 0..16 {
                        let p = [region * 4096 + x * 16, 0, z * 16];
                        layer.set(p, 9);
                        layer.set([p[0] + 1, 0, p[2]], 0);
                    }
                }
            }
            store.save(Vec::new(), layer.stored_regions(), &stamp, &table, false).unwrap();
        } else {
            let start = std::time::Instant::now();
            let edits = store.load(&table, 2 << 20).unwrap();
            eprintln!("opened {:?} in {:?}", edits.residency(), start.elapsed());
            for region in -32..32 {
                assert_eq!(edits.get([region * 4096, 0, 0]), Some(9));
                assert_eq!(edits.get([region * 4096 + 1, 0, 0]), Some(0));
            }
            eprintln!("loaded {:?} in {:?}, {:?}", edits.size(), start.elapsed(), edits.residency());
        }
    }

    #[test]
    fn saves_keep_exact_shape_bits_and_reject_another_writers_stale_index() {
        let dir = std::env::temp_dir().join(format!("lv-saved-shapes-{}", std::process::id()));
        let mut first = EditStore::open(dir.clone()).unwrap();
        let mut competing = EditStore::open(dir.clone()).unwrap();
        let stamp = GroundStamp { generator: "core:flat".into(), version: 1, probe: 99, basis: ProbeBasis::Ground };
        let mut table = MaterialRegistry::new();
        table.set(9, "ice", Material::solid([1.0;3], 0., 0.));
        let c = [-0.0, f64::from_bits(0x4027000000000001), -3276800.125];
        let r = f64::from_bits(0x4060000000000001);
        let mut layer = EditLayer::default();
        let rise = layer.fill_from_below(Shape::Ball { c, r }, 9);
        layer.raise(rise, 20);
        first.save(layer.stored_shapes(), layer.stored_regions(), &stamp, &table, false).unwrap();
        layer.set([3,4,5],9);
        assert!(competing.save(layer.stored_shapes(), layer.stored_regions(), &stamp, &table, false).is_err());
        let reopened = EditStore::open(dir.clone()).unwrap();
        let records = reopened.load(&table, 2 << 20).unwrap().stored_shapes();
        let Shape::Ball { c: restored, r: radius } = records[0].shape else { panic!("missing sphere") };
        assert_eq!(restored.map(f64::to_bits), c.map(f64::to_bits));
        assert_eq!(radius.to_bits(), r.to_bits());
        assert_eq!((records[0].seq, records[0].top), (rise as u64, 20));
        assert!(reopened.ground_note(&GroundStamp {probe: 5, ..stamp.clone()}).is_some());
        let mut older = reopened.clone();
        older.index.as_mut().unwrap().over = ron::from_str(r#"(generator:"core:flat",version:1,probe:123)"#).unwrap();
        assert!(older.ground_note(&stamp).unwrap().contains("older tree-cache ground probe"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod file_tests;
