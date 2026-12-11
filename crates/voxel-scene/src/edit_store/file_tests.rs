use super::*;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use voxel_engine::material::Material;

fn table(id: u8) -> MaterialRegistry {
    let mut m = MaterialRegistry::new();
    m.set(id, "ice", Material::solid([1.; 3], 0., 0.));
    m
}

fn stamp() -> GroundStamp {
    GroundStamp {
        generator: "core:flat".into(),
        version: 1,
        probe: 99,
        basis: ProbeBasis::Ground,
    }
}

fn sample_store(dir: PathBuf) -> Result<EditStore> {
    let mut store = EditStore::open(dir)?;
    let mut edits = EditLayer::default();
    for x in [-4096, 0, 256, 4096] {
        edits.set([x, 0, 0], 9);
        edits.set([x + 1, 0, 0], 0);
    }
    store.save(vec![], edits.stored_regions(), &stamp(), &table(9), false)?;
    Ok(store)
}

#[test]
fn immutable_file_readers_survive_eviction_replacement_and_copy() -> Result<()> {
    let root = std::env::temp_dir().join(format!("lv-edits-readers-{}", std::process::id()));
    let mut store = sample_store(root.join("source"))?;
    let baseline = std::fs::read(store.dir.join("shapes.ron"))?;
    let readers = Arc::new(store.load(&table(21), 0)?);
    assert_eq!(readers.residency().payload_read_bytes, 0);
    assert_eq!(readers.residency().packed_bytes, 0);
    assert_eq!(readers.residency().copied_file_bytes, 0);
    for x in [-4096, 0, 4096] {
        assert_eq!(readers.put_in([x, 0, 0], 4096), Some(21));
    }
    assert_eq!(readers.residency().page_loads, 0);
    // Two independent layers can retain the same published generation.
    let mut writer = store.load(&table(9), 5000)?;
    let before = writer.capture(Shape::Box {
        lo: [0; 3],
        hi: [0; 3],
    })?;
    writer.set([0; 3], 0);
    store.save(
        vec![],
        writer
            .try_stored_changes(store.generation(&stamp()).unwrap())?
            .unwrap(),
        &stamp(),
        &table(9),
        true,
    )?;
    assert_eq!(store.load(&table(9), 0)?.try_get([0; 3])?, Some(0));
    std::thread::scope(|scope| -> Result<()> {
        let jobs: Vec<_> = [-4096, 0, 4096]
            .map(|x| {
                let r = readers.clone();
                scope.spawn(move || -> Result<()> {
                    for _ in 0..4 {
                        assert_eq!(r.try_get([x, 0, 0])?, Some(21));
                    }
                    Ok(())
                })
            })
            .into_iter()
            .collect();
        for job in jobs {
            job.join().unwrap()?;
        }
        Ok(())
    })?;
    assert_eq!(readers.residency().clean_bytes, 0);
    writer.try_restore(&before)?;
    store.save(
        vec![],
        writer.try_stored_regions()?,
        &stamp(),
        &table(9),
        false,
    )?;
    assert_eq!(std::fs::read(store.dir.join("shapes.ron"))?, baseline);
    let mut copy = EditStore::open(root.join("copy"))?;
    copy.save(
        vec![],
        writer.try_stored_regions()?,
        &stamp(),
        &table(9),
        false,
    )?;
    for e in std::fs::read_dir(&copy.dir)? {
        let e = e?;
        assert_eq!(
            std::fs::read(e.path())?,
            std::fs::read(store.dir.join(e.file_name()))?
        );
    }
    // Replacing every published path leaves the private revision readable,
    // even for pages never requested before.
    std::fs::rename(&store.dir, root.join("previous"))?;
    std::fs::rename(&copy.dir, &store.dir)?;
    std::fs::remove_dir_all(root.join("previous"))?;
    let replaced = store.region([0; 3], store.index.as_ref().unwrap().regions[&[0; 3]]);
    std::fs::write(&replaced, b"another file now occupies this name")?;
    assert!(store.load(&table(9), 0).is_err());
    assert_eq!(readers.try_get([256, 0, 0])?, Some(21));
    assert_eq!(writer.try_get([0; 3])?, Some(9));
    writer.set([257, 0, 0], 0);
    let rebound = remap(&writer, &table(9), &table(44))?;
    assert_eq!(rebound.residency().payload_read_bytes, 0);
    assert!(rebound.residency().writable_chunks > 0);
    assert_eq!(rebound.try_get([257, 0, 0])?, Some(0));
    assert_eq!(rebound.try_get([256, 0, 0])?, Some(44));
    assert_eq!(rebound.try_get([-4096, 0, 0])?, Some(44));
    drop(rebound);
    drop(readers);
    drop(writer);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn legacy_readonly_and_corrupt_index_recover_and_payload_fault_is_fallible() -> Result<()> {
    let root = std::env::temp_dir().join(format!("lv-edits-integrity-{}", std::process::id()));
    let store = sample_store(root.clone())?;
    let path = store.region([0; 3], store.index.as_ref().unwrap().regions[&[0; 3]]);
    let index = path.with_extension("lvi");
    let original = std::fs::read(&index)?;
    // A read-only directory may never retain a derived index. A directory at
    // the output name also exercises this case when tests run as root.
    std::fs::remove_file(&index)?;
    std::fs::create_dir(&index)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555))?;
    }
    let result = store.load(&table(3), 5000);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755))?;
    }
    let legacy = result?;
    assert!(legacy.residency().payload_read_bytes > 0);
    assert_eq!(legacy.residency().packed_bytes, 0);
    assert_eq!(legacy.try_get([256, 0, 0])?, Some(3));
    std::fs::remove_dir(&index)?;
    let rebuilt = store.load(&table(3), 0)?;
    assert_eq!(std::fs::read(&index)?, original);
    let mut bad = original.clone();
    bad[16] ^= 1;
    std::fs::write(&index, &bad)?;
    let repaired = store.load(&table(9), 0)?;
    assert!(repaired.residency().payload_read_bytes > 0);
    assert_eq!(std::fs::read(&index)?, original);
    let neighbour = store.region(
        [-1, 0, 0],
        store.index.as_ref().unwrap().regions[&[-1, 0, 0]],
    );
    std::fs::copy(neighbour.with_extension("lvi"), &index)?;
    let stale = store.load(&table(9), 0)?;
    assert!(stale.residency().payload_read_bytes > 0);
    assert_eq!(std::fs::read(&index)?, original);
    drop(stale);
    // Take the second block's last byte out after the index was made. Open
    // still uses metadata and a healthy sibling remains independently readable.
    let mut f = OpenOptions::new().read(true).write(true).open(&path)?;
    let mut last = [0; 1];
    f.seek(SeekFrom::End(-1))?;
    f.read_exact(&mut last)?;
    f.seek(SeekFrom::End(-1))?;
    f.write_all(&[last[0] ^ 1])?;
    drop(f);
    let mut damaged = store.load(&table(9), 0)?;
    assert_eq!(damaged.residency().payload_read_bytes, 0);
    assert_eq!(damaged.try_get([0; 3])?, Some(9));
    let error = format!("{:#}", damaged.try_get([256, 0, 0]).unwrap_err());
    assert!(
        error.contains("block [1, 0, 0]")
            && error.contains("damaged compressed")
            && error.contains(".lvr")
    );
    damaged.set([256, 0, 0], 0);
    assert_eq!(damaged.residency().writable_chunks, 0);
    assert!(damaged
        .capture(Shape::Box {
            lo: [256, 0, 0],
            hi: [256, 0, 0]
        })
        .is_err());
    assert!(damaged.try_stored_regions().is_err());
    assert_eq!(damaged.try_get([-4096, 0, 0])?, Some(9));
    drop((legacy, rebuilt, repaired, damaged));
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn footprint(stage: &str) -> Result<usize> {
    let all = std::fs::read_dir("/proc/self/fd")?.collect::<std::io::Result<Vec<_>>>()?;
    let regions = all
        .iter()
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .filter(|p| p.extension().is_some_and(|x| x == "lvr"))
        .count();
    let status = std::fs::read_to_string("/proc/self/status")?;
    let rss = status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .unwrap_or("");
    eprintln!(
        "{stage}: {regions} region descriptors, {} total including diagnostic directory, {rss}",
        all.len()
    );
    Ok(regions)
}

#[test]
#[ignore = "file-backed edit memory and I/O measurement"]
fn measured_file_pages() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("LV_EDIT_MEASURE_DIR").expect("LV_EDIT_MEASURE_DIR"));
    let mut store = EditStore::open(dir)?;
    if !store.exists() {
        let mut random = 0x769a_20f3u32;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random
        };
        let mut regions = BTreeMap::new();
        for x in -32..32 {
            let mut chunks = Vec::new();
            for i in 0..256usize {
                let mut rows = Box::new(std::array::from_fn(|_| next() as u16));
                rows[0] |= 3;
                let count = rows.iter().map(|v| v.count_ones() as usize).sum();
                let mut materials: Vec<_> = (0..count)
                    .map(|_| if next() & 1 != 0 { 9 } else { 0 })
                    .collect();
                materials[..2].copy_from_slice(&[9, 0]);
                chunks.push(ChunkRecord {
                    local: [((i / 128) * 16 + i % 8) as u8, 0, ((i / 8) % 16) as u8],
                    rows,
                    materials,
                });
            }
            regions.insert([x, 0, 0], chunks);
        }
        store.save(vec![], regions, &stamp(), &table(9), false)?;
    } else {
        let io = || -> u64 {
            std::fs::read_to_string("/proc/self/io")
                .unwrap_or_default()
                .lines()
                .find_map(|line| line.strip_prefix("rchar: ")?.parse().ok())
                .unwrap_or(0)
        };
        #[cfg(target_os = "linux")]
        footprint("before")?;
        let before = io();
        let start = std::time::Instant::now();
        let layer = store.load(&table(9), 2 << 20)?;
        eprintln!(
            "open {:?}, rchar {}, {:?}",
            start.elapsed(),
            io().saturating_sub(before),
            layer.residency()
        );
        #[cfg(target_os = "linux")]
        footprint("opened")?;
        let mut faults = Vec::new();
        for x in -32..32 {
            let at = std::time::Instant::now();
            assert_eq!(layer.try_get([x * 4096, 0, 0])?, Some(9));
            assert_eq!(layer.try_get([x * 4096 + 1, 0, 0])?, Some(0));
            faults.push(at.elapsed());
        }
        faults.sort();
        eprintln!(
            "first page visits p50 {:?}, max {:?}",
            faults[31], faults[63]
        );
        eprintln!(
            "64 sites {:?}, rchar {}, {:?}",
            start.elapsed(),
            io().saturating_sub(before),
            layer.residency()
        );
        drop(layer);
        #[cfg(target_os = "linux")]
        footprint("dropped")?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn cross_device_snapshot_survives_readonly_source_removal() -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let other = Path::new("/dev/shm");
    let Ok(meta) = other.metadata() else {
        return Ok(());
    };
    if meta.dev() == std::env::temp_dir().metadata()?.dev() {
        return Ok(());
    }
    let root = other.join(format!("longvoxel-copy-fallback-{}", std::process::id()));
    let store = sample_store(root.clone())?;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555))?;
    let pinned = store.load(&table(13), 0);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755))?;
    let pinned = pinned?;
    let stats = pinned.residency();
    assert!(stats.file_bytes > 0);
    assert_eq!(stats.copied_file_bytes, stats.file_bytes);
    assert_eq!(stats.payload_read_bytes, stats.file_bytes);
    std::fs::remove_dir_all(root)?;
    for x in [-4096, 0, 256, 4096] {
        assert_eq!(pinned.try_get([x, 0, 0])?, Some(13));
    }
    assert_eq!(pinned.residency().clean_bytes, 0);
    Ok(())
}

#[test]
fn truncated_linked_revision_reports_a_page_error_without_losing_the_other_regions() -> Result<()> {
    let root = std::env::temp_dir().join(format!("lv-truncated-snapshot-{}", std::process::id()));
    let store = sample_store(root.clone())?;
    let pinned = store.load(&table(9), 0)?;
    let file = store.region([0; 3], store.index.as_ref().unwrap().regions[&[0; 3]]);
    File::options().write(true).open(file)?.set_len(0)?;
    let message = format!("{:#}", pinned.try_get([256, 0, 0]).unwrap_err());
    assert!(message.contains(".lvr") && message.contains("block [1, 0, 0]"));
    assert_eq!(pinned.try_get([-4096, 0, 0])?, Some(9));
    drop(pinned);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "sparse edit descriptor scaling under an externally set ulimit"]
fn measured_distributed_regions() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("LV_EDIT_FD_DIR").expect("LV_EDIT_FD_DIR"));
    let mut store = EditStore::open(dir)?;
    const REGIONS: i64 = 2048;
    let keys = -(REGIONS / 2)..REGIONS / 2;
    if !store.exists() {
        let mut edits = EditLayer::default();
        for x in keys.clone() {
            edits.set([x * 4096, 0, 0], 9);
            edits.set([x * 4096 + 1, 0, 0], 0);
        }
        store.save(vec![], edits.stored_regions(), &stamp(), &table(9), false)?;
    }
    let before = footprint("before")?;
    let start = std::time::Instant::now();
    let layer = store.load(&table(17), 0)?;
    let opened = start.elapsed();
    assert_eq!(footprint("opened")?, before);
    for x in keys.clone() {
        assert_eq!(layer.put_in([x * 4096, 0, 0], 4096), Some(17));
    }
    assert_eq!(layer.residency().page_loads, 0);
    let coarse = start.elapsed() - opened;
    let first = std::time::Instant::now();
    for x in keys {
        assert_eq!(layer.try_get([x * 4096, 0, 0])?, Some(17));
    }
    let exact = first.elapsed();
    assert_eq!(layer.residency().page_loads, REGIONS as u64);
    assert_eq!(layer.residency().clean_bytes, 0);
    let close = std::time::Instant::now();
    drop(layer);
    eprintln!(
        "{REGIONS} regions open {opened:?}, coarse all {coarse:?}, exact all {exact:?}, drop {:?}",
        close.elapsed()
    );
    assert_eq!(footprint("dropped")?, before);
    Ok(())
}
