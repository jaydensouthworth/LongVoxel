//! Each launch is a new copy of the normal walking host and simulation.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::SystemTime,
};

struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Files {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lv-game-slot-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn name(&self, file: &str) -> String {
        self.0.join(file).to_str().unwrap().to_owned()
    }
}
fn engine(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_voxel"))
        .args(args)
        .env("RUST_LOG", "error")
        .output()
        .unwrap()
}
fn ok(args: &[&str]) -> String {
    let out = engine(args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn rejected(args: &[&str], error: &str) {
    let out = engine(args);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(error),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn course() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenes/walk-course")
        .canonicalize()
        .unwrap()
}

#[test]
fn fresh_process_resumes_airborne_and_contact_saves_exactly() {
    let tmp = Files::new();
    let scene = course().join("walk-course.scene.ron");
    let scene = scene.to_str().unwrap();
    let recipe = course().join("walk.run.ron");
    let recipe = recipe.to_str().unwrap();
    let (slot, restored, direct) = (tmp.name("slot"), tmp.name("restored"), tmp.name("direct"));
    for (cut_ms, after_ms, tick) in [(417, 87, 25), (941, 113, 56)] {
        let first = ok(&[
            "--scene",
            scene,
            "--game",
            recipe,
            "--game-for-ms",
            &cut_ms.to_string(),
            "--game-save",
            &slot,
        ]);
        assert!(first.contains(&format!("Game saved at tick {tick}")));
        let mid = fs::read(&slot).unwrap();
        let payload = std::str::from_utf8(&mid[20..]).unwrap();
        if tick == 25 {
            assert!(
                payload.contains("grounded:false") && payload.contains("held:[move_forward]"),
                "{payload}"
            );
        } else {
            assert!(
                !payload.contains("impulses:{}"),
                "contact cut must exercise warm starts"
            );
        }
        let continued = ok(&[
            "--game-load",
            &slot,
            "--game-for-ms",
            &after_ms.to_string(),
            "--game-fps",
            "144",
            "--game-save",
            &restored,
        ]);
        assert!(continued.contains(&format!("Game restored tick {tick}")));
        ok(&[
            "--scene",
            scene,
            "--game",
            recipe,
            "--game-for-ms",
            &(cut_ms + after_ms).to_string(),
            "--game-fps",
            "250",
            "--game-save",
            &direct,
        ]);
        assert_eq!(
            fs::read(&restored).unwrap(),
            fs::read(&direct).unwrap(),
            "serialized player, pending inputs, clock, body and impulse state must agree"
        );
    }
    ok(&["--game-load", &slot, "--game-save", &restored]);
    ok(&["--scene", scene, "--game", recipe, "--game-save", &direct]);
    assert_eq!(fs::read(&restored).unwrap(), fs::read(&direct).unwrap());
}

#[test]
fn incompatible_or_damaged_game_cannot_overwrite_a_slot_or_authored_file() {
    let tmp = Files::new();
    let scene = course().join("walk-course.scene.ron");
    let scene = scene.to_str().unwrap();
    let recipe = course().join("walk.run.ron");
    let recipe = recipe.to_str().unwrap();
    let (slot, bad) = (tmp.name("slot"), tmp.name("broken"));
    ok(&[
        "--scene",
        scene,
        "--game",
        recipe,
        "--game-for-ms",
        "211",
        "--game-save",
        &slot,
    ]);
    let original = fs::read(&slot).unwrap();
    let mut bytes = original.clone();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&bad, &bytes).unwrap();
    rejected(
        &["--game-load", &bad, "--game-save", &slot],
        "checksum mismatch",
    );
    bytes = original.clone();
    bytes[8] = 99;
    fs::write(&bad, &bytes).unwrap();
    rejected(
        &["--game-load", &bad, "--game-save", &slot],
        "unsupported walking save version 99",
    );
    fs::write(&bad, &bytes[..10]).unwrap();
    rejected(&["--game-load", &bad], "unrecognized game slot");
    rejected(
        &[
            "--game-load",
            &slot,
            "--exposure",
            "2.5",
            "--game-save",
            &slot,
        ],
        "save and authored scene differ",
    );
    assert_eq!(original, fs::read(&slot).unwrap());
    let author = fs::read(scene).unwrap();
    let other = tmp.name("protected.scene.ron");
    fs::write(&other, &author).unwrap();
    rejected(
        &[
            "--game-load",
            &slot,
            "--game-for-ms",
            "0",
            "--game-save",
            &other,
        ],
        "another kind of file",
    );
    assert_eq!(fs::read(other).unwrap(), author);
}

#[test]
fn static_walk_restores_and_rejects_changed_ground_or_unsupported_systems() {
    let tmp = Files::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::copy(root.join("project.ron"), tmp.0.join("project.ron")).unwrap();
    let fixture = root.join("crates/voxel-scene/tests/data/stairs");
    let scene = tmp.name("stairs.scene.ron");
    fs::copy(fixture.join("stairs.scene.ron"), &scene).unwrap();
    fs::create_dir(tmp.0.join("stairs.edits")).unwrap();
    for entry in fs::read_dir(fixture.join("stairs.edits")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), tmp.0.join("stairs.edits").join(entry.file_name())).unwrap();
    }
    let recipe = course().join("walk.run.ron");
    let recipe = recipe.to_str().unwrap();
    let (slot, resumed, direct) = (tmp.name("slot"), tmp.name("resumed"), tmp.name("direct"));
    ok(&["--scene", &scene, "--game", recipe, "--game-for-ms", "417", "--game-save", &slot]);
    ok(&["--game-load", &slot, "--game-save", &resumed]);
    ok(&["--scene", &scene, "--game", recipe, "--game-save", &direct]);
    assert_eq!(fs::read(&resumed).unwrap(), fs::read(&direct).unwrap());
    fs::remove_file(tmp.0.join("stairs.edits/shapes.ron")).unwrap();
    rejected(&["--game-load", &slot], "save and authored scene differ");
    let yard = root.join("assets/scenes/yard/yard.scene.ron");
    rejected(&["--scene", yard.to_str().unwrap(), "--game", recipe, "--game-save", &slot], "walking save v1 does not support");
}

fn checkpoint(slot: &str, milliseconds: &str) {
    let scene = course().join("walk-course.scene.ron");
    let recipe = course().join("walk.run.ron");
    ok(&[
        "--scene",
        scene.to_str().unwrap(),
        "--game",
        recipe.to_str().unwrap(),
        "--game-for-ms",
        milliseconds,
        "--game-save",
        slot,
    ]);
}

fn inspect(slot: &str, tick: u64, recovery: Option<&str>) {
    let out = engine(&["--game-load", slot, "--game-for-ms", "0"]);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.contains(&format!("Game restored tick {tick},")),
        "{stdout}"
    );
    assert_eq!(
        stderr.contains("from previous generation"),
        recovery.is_some(),
        "{stderr}"
    );
    if let Some(reason) = recovery {
        assert!(stderr.contains(reason), "{stderr}");
    }
}

fn damage(path: &str) {
    let mut data = fs::read(path).unwrap();
    *data.last_mut().unwrap() ^= 1;
    fs::write(path, data).unwrap();
}

#[test]
fn missing_and_checksum_failed_latest_recover_and_rotate_exactly() {
    for (missing, reason) in [
        (false, "checksum mismatch"),
        (true, "latest generation is missing"),
    ] {
        let tmp = Files::new();
        let slot = tmp.name("slot");
        let previous = tmp.name("slot.previous");
        checkpoint(&slot, "417");
        let first = fs::read(&slot).unwrap();
        assert!(!Path::new(&previous).exists());
        checkpoint(&slot, "941");
        let previous_bytes = fs::read(&previous).unwrap();
        assert!(previous_bytes.ends_with(&first));
        inspect(&slot, 56, None);
        ok(&[
            "--game-load",
            &slot,
            "--game-for-ms",
            "0",
            "--game-save",
            &slot,
        ]);
        assert_eq!(fs::read(&previous).unwrap(), previous_bytes);
        if missing {
            fs::remove_file(&slot).unwrap();
        } else {
            damage(&slot);
        }
        inspect(&slot, 25, Some(reason));
        let out = engine(&[
            "--game-load",
            &slot,
            "--game-for-ms",
            "87",
            "--game-save",
            &slot,
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("from previous generation"));
        let direct = tmp.name("direct");
        checkpoint(&direct, "504");
        assert_eq!(fs::read(&slot).unwrap(), fs::read(&direct).unwrap());
        assert_eq!(fs::read(&previous).unwrap(), previous_bytes);
        inspect(&slot, 30, None);
        checkpoint(&slot, "941");
        fs::remove_file(&slot).unwrap();
        inspect(&slot, 30, Some("latest generation is missing"));
    }
}

#[test]
fn unsupported_and_unrelated_generations_are_preserved() {
    let tmp = Files::new();
    let slot = tmp.name("course");
    let previous = tmp.name("course.previous");
    let other = tmp.name("other");
    checkpoint(&slot, "417");
    checkpoint(&slot, "941");
    checkpoint(&other, "504");
    let good = fs::read(&slot).unwrap();
    let recovery = fs::read(&previous).unwrap();
    let replace = [
        "--game-load",
        &other,
        "--game-for-ms",
        "0",
        "--game-save",
        &slot,
    ];
    let mut future = good.clone();
    future[8] = 93;
    for (data, why) in [
        (&future[..], "unsupported walking save version 93"),
        (&b"unrelated file"[..], "another kind of file"),
    ] {
        fs::write(&slot, data).unwrap();
        rejected(&["--game-load", &slot], why);
        rejected(&replace, why);
        assert_eq!(fs::read(&slot).unwrap(), data);
        assert_eq!(fs::read(&previous).unwrap(), recovery);
    }

    // A real v1 primary, another slot's recovery, and a future recovery file
    // are all protected, including when latest has gone missing.
    checkpoint(&other, "941");
    let mut future_recovery = recovery.clone();
    future_recovery[8] = 77;
    for (data, why) in [
        (good.clone(), "another kind of file"),
        (
            fs::read(tmp.name("other.previous")).unwrap(),
            "belongs to a different game slot",
        ),
        (future_recovery, "unsupported walking recovery version 77"),
    ] {
        fs::write(&slot, &good).unwrap();
        fs::write(&previous, &data).unwrap();
        inspect(&slot, 56, None);
        rejected(&replace, why);
        assert_eq!(fs::read(&slot).unwrap(), good);
        fs::remove_file(&slot).unwrap();
        rejected(&["--game-load", &slot], why);
        rejected(&replace, why);
        assert!(!Path::new(&slot).exists());
        assert_eq!(fs::read(&previous).unwrap(), data);
    }
    fs::write(&slot, &good).unwrap();
    fs::write(&previous, recovery).unwrap();
    damage(&slot);
    damage(&previous);
    rejected(&["--game-load", &slot], "previous generation");
    rejected(&replace, "no usable previous generation");
}

#[cfg(unix)]
#[test]
fn recovery_symlinks_protect_their_targets_and_long_filenames_rotate() {
    let tmp = Files::new();
    let slot = tmp.name(&"x".repeat(255));
    let other = tmp.name("other");
    let recovery = tmp.name("other.previous");
    checkpoint(&slot, "417");
    checkpoint(&slot, "941");
    fs::remove_file(&slot).unwrap();
    inspect(&slot, 25, Some("latest generation is missing"));
    checkpoint(&other, "417");
    let bytes = fs::read(&other).unwrap();
    std::os::unix::fs::symlink(&other, &recovery).unwrap();
    rejected(
        &[
            "--game-load",
            &slot,
            "--game-for-ms",
            "0",
            "--game-save",
            &other,
        ],
        "not a regular save file",
    );
    assert_eq!(fs::read(&other).unwrap(), bytes);
    assert!(fs::symlink_metadata(&recovery).unwrap().is_symlink());
}

#[test]
fn concurrent_writers_publish_two_complete_generations() {
    let tmp = Files::new();
    let first = tmp.name("airborne");
    let second = tmp.name("grounded");
    let slot = tmp.name("slot");
    checkpoint(&first, "417");
    checkpoint(&second, "941");
    checkpoint(&slot, "504");
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for source in [&first, &second] {
            let (barrier, slot) = (&barrier, &slot);
            scope.spawn(move || {
                barrier.wait();
                ok(&[
                    "--game-load",
                    source,
                    "--game-for-ms",
                    "0",
                    "--game-save",
                    slot,
                ]);
            });
        }
    });
    let latest = fs::read(&slot).unwrap();
    let (latest_tick, previous_tick) = if latest == fs::read(&first).unwrap() {
        (25, 56)
    } else {
        assert_eq!(latest, fs::read(&second).unwrap());
        (56, 25)
    };
    inspect(&slot, latest_tick, None);
    fs::remove_file(&slot).unwrap();
    inspect(&slot, previous_tick, Some("latest generation is missing"));
}

#[test]
fn released_walking_slots_resume_across_lossless_world_encodings() {
    let tmp = Files::new();
    let slot = tmp.name("old");
    let resumed = tmp.name("resumed");
    let direct = tmp.name("direct");
    let recipe = course().join("walk.run.ron");
    ok(&[
        "--scene",
        "walk-course",
        "--game",
        recipe.to_str().unwrap(),
        "--game-for-ms",
        "504",
        "--game-save",
        &direct,
    ]);
    // Unmodified release executables wrote these tick-25 snapshots using
    // --scene walk-course --game .../walk.run.ron --game-for-ms 417.
    let v8 = include_bytes!("data/walking-v1/eeba886.lvsave");
    let v9 = include_bytes!("data/walking-v1/d40e3de.lvsave");
    let forest_memo = include_bytes!("data/walking-v1/23c4e5b.lvsave");
    assert_ne!(&v8[..], &v9[..]);
    assert_ne!(&v8[..], &forest_memo[..]);
    for legacy in [&v8[..], &v9[..], &forest_memo[..]] {
        fs::write(&slot, legacy).unwrap();
        ok(&[
            "--game-load",
            &slot,
            "--game-for-ms",
            "0",
            "--game-save",
            &resumed,
        ]);
        assert_eq!(fs::read(&resumed).unwrap(), v8);
        ok(&[
            "--game-load",
            &slot,
            "--game-for-ms",
            "87",
            "--game-save",
            &resumed,
        ]);
        assert_eq!(fs::read(&resumed).unwrap(), fs::read(&direct).unwrap());
        rejected(
            &["--game-load", &slot, "--exposure", "2.5"],
            "save and authored scene differ",
        );
    }
    // A well-formed checkpoint from an unknown world basis must still fail
    // even when every other field and the payload checksum are valid.
    let body = std::str::from_utf8(&v8[20..])
        .unwrap()
        .replace("basis:4487288940859867857", "basis:123");
    assert!(body.contains("basis:123"));
    let mut checksum = voxel_scene::key::KeyHasher::new();
    checksum.bytes(body.as_bytes());
    let mut unknown = v8[..12].to_vec();
    unknown.extend_from_slice(&checksum.finish().to_le_bytes());
    unknown.extend_from_slice(body.as_bytes());
    fs::write(&slot, &unknown).unwrap();
    rejected(
        &["--game-load", &slot, "--game-save", &slot],
        "save and authored scene differ",
    );
    assert_eq!(fs::read(&slot).unwrap(), unknown);
}

#[test]
fn alpine_fingerprint_changes_only_spare_core_worlds() {
    use voxel_scene::{CodeInfo, Overrides, Registry, Scene};

    let tmp = Files::new();
    let src = fs::read_to_string(course().join("walk-course.scene.ron")).unwrap();
    let root = tmp.0.join("course.scene.ron");
    let mut old = Registry::core();
    alpine::register(&mut old);
    old.pack(
        "alpine",
        CodeInfo {
            version: 1,
            fingerprint: 0x16d5_a03a_4b29_8d21,
        },
    );
    let mut updated = old.clone();
    updated.pack(
        "alpine",
        CodeInfo {
            version: 1,
            fingerprint: 0x1234_5678_9abc_def0,
        },
    );
    let open = |reg| Scene::read(&root, reg, &Overrides::default()).unwrap();

    fs::write(&root, &src).unwrap();
    let original = open(&old).game_save_basis().unwrap();
    assert_eq!(
        open(&updated)
            .check_game_save_basis(Some(original))
            .unwrap(),
        original
    );
    for (before, after) in [
        ("role: Scene,", "role: Scene, needs: [\"alpine\"],"),
        ("\"Spawn\": ()", "\"viewer:flight\": (), \"Spawn\": ()"),
        ("\"world\":", "\"model\": {\"stones\": (from: Made(by: \"alpine:boulders\", with: (count: 1)))}, \"world\":"),
        ("\"core:flat\", with: (top_m: 0.0, surface: \"stone\")", "\"alpine:ground\", with: (seed: 1337)"),
    ] {
        let changed = src.replace(before, after);
        assert_ne!(changed, src);
        fs::write(&root, changed).unwrap();
        let active = open(&old).game_save_basis().unwrap();
        let newer = open(&updated);
        let rejected = newer.check_game_save_basis(Some(active)).unwrap_err();
        assert!(rejected.to_string().contains("save and authored scene differ"), "{after}: {rejected}");
        let current = newer.game_save_basis().unwrap();
        assert_ne!(active, current);
        assert_eq!(newer.check_game_save_basis(Some(current)).unwrap(), current);
    }
}

#[test]
fn walking_compatibility_checks_model_bytes_and_gameplay_definitions() {
    let tmp = Files::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::copy(root.join("project.ron"), tmp.0.join("project.ron")).unwrap();
    let scene = tmp.name("walk-course.scene.ron");
    let text = fs::read_to_string(course().join("walk-course.scene.ron"))
        .unwrap()
        .replace(
            "\"world\":",
            "\"model\": {\"prop\": (from: File(\"prop.lvm\"))},\n        \"world\":",
        );
    fs::write(&scene, &text).unwrap();
    let model = tmp.0.join("prop.lvm");
    let arch = root.join("assets/scenes/yard-import/models/arch.lvm");
    fs::copy(&arch, &model).unwrap();
    let slot = tmp.name("model-slot");
    let recipe = course().join("walk.run.ron");
    ok(&[
        "--scene",
        &scene,
        "--game",
        recipe.to_str().unwrap(),
        "--game-for-ms",
        "417",
        "--game-save",
        &slot,
    ]);
    let checkpoint = fs::read(&slot).unwrap();
    let resume = [
        "--game-load",
        &slot,
        "--game-for-ms",
        "0",
        "--game-save",
        &slot,
    ];
    fs::copy(
        root.join("assets/scenes/yard-mesh/models/buttress.lvm"),
        &model,
    )
    .unwrap();
    rejected(&resume, "save and authored scene differ");
    fs::copy(&arch, &model).unwrap();
    for changed in [
        text.replace("-9.81", "-8.0"),
        text.replace("top_m: 0.0", "top_m: 1.0"),
    ] {
        fs::write(&scene, changed).unwrap();
        rejected(&resume, "save and authored scene differ");
        assert_eq!(fs::read(&slot).unwrap(), checkpoint);
    }
    fs::write(&scene, text).unwrap();
    ok(&resume);
    assert_eq!(fs::read(&slot).unwrap(), checkpoint);
}

#[test]
fn session_excavation_round_trips_100_km_and_collides_at_both_sites() {
    let tmp = Files::new();
    let slot = tmp.name("far");
    let direct = tmp.name("direct");
    let resumed = tmp.name("returned");
    let course = course();
    let recipe = course.join("excavation.run.ron");
    let scene_file = course.join("walk-course.scene.ron");
    let before = fs::read(&scene_file).unwrap();
    let start = |ms: &str, target: &str| {
        ok(&[
            "--scene",
            scene_file.to_str().unwrap(),
            "--game",
            recipe.to_str().unwrap(),
            "--game-for-ms",
            ms,
            "--game-save",
            target,
        ])
    };
    let initial = start("1000", &slot);
    assert!(
        initial.contains("Game voxel [-1600000, 7, 0] = stone (2)"),
        "{initial}"
    );
    assert!(initial.contains("eye DVec3(-100000.0, 2.125"), "{initial}");
    let data = fs::read(&slot).unwrap();
    assert_eq!(&data[8..12], &2u32.to_le_bytes());
    let unchanged = tmp.name("same");
    let reopen = ok(&[
        "--game-load",
        &slot,
        "--game-for-ms",
        "0",
        "--game-save",
        &unchanged,
    ]);
    assert!(
        reopen.contains("0 payload bytes read, 0 clean bytes"),
        "{reopen}"
    );
    assert_eq!(fs::read(unchanged).unwrap(), data);
    let pending = tmp.name("scheduled");
    start("0", &pending);
    assert_eq!(&fs::read(&pending).unwrap()[8..12], &2u32.to_le_bytes());
    ok(&[
        "--game-load",
        &pending,
        "--game-for-ms",
        "1000",
        "--game-save",
        &pending,
    ]);
    assert_eq!(fs::read(pending).unwrap(), data);

    let after = ok(&[
        "--game-load",
        &slot,
        "--game-fps",
        "144",
        "--game-save",
        &resumed,
    ]);
    let remote = after
        .lines()
        .find(|line| line.starts_with("Game voxel [-1600000, 7, 0]"))
        .unwrap();
    let (_, counts) = remote.split_once("file ").unwrap();
    let (total, rest) = counts.split_once(" bytes, read ").unwrap();
    let (read, loads) = rest.split_once(" bytes, ").unwrap();
    let read: u64 = read.parse().unwrap();
    assert!(read > 0 && read < total.parse::<u64>().unwrap());
    assert_eq!(loads, "1 page loads");
    assert!(after.contains("Game voxel [0, -1, 0] = air (0)"), "{after}");
    assert!(
        after.contains("Game voxel [12, -1, 0] = stone (2)"),
        "{after}"
    );
    assert!(after.contains("eye DVec3(0.0, 1.125"), "{after}");
    start("2400", &direct);
    assert_eq!(fs::read(&resumed).unwrap(), fs::read(direct).unwrap());
    assert_eq!(fs::read(scene_file).unwrap(), before);
    assert!(data.len() < 32768, "{} bytes", data.len());
}

#[test]
fn game_slot_recovers_lazy_voxel_damage_and_preserves_the_previous_cut() {
    let tmp = Files::new();
    let slot = tmp.name("mine");
    let previous = tmp.name("mine.previous");
    let copy = tmp.name("fresh");
    let recipe = course().join("excavation.run.ron");
    let scene = course().join("walk-course.scene.ron");
    ok(&[
        "--scene",
        scene.to_str().unwrap(),
        "--game",
        recipe.to_str().unwrap(),
        "--game-for-ms",
        "1000",
        "--game-save",
        &slot,
    ]);
    let first = fs::read(&slot).unwrap();
    ok(&[
        "--game-load",
        &slot,
        "--game-for-ms",
        "400",
        "--game-save",
        &slot,
    ]);
    let explicit = tmp.name("explicit");
    ok(&[
        "--game-load-previous",
        &slot,
        "--game-for-ms",
        "0",
        "--game-save",
        &explicit,
    ]);
    assert_eq!(fs::read(explicit).unwrap(), first);
    let old_previous = fs::read(&previous).unwrap();
    // The manifest stays healthy; damage only independently compressed pages.
    let mut bad = fs::read(&slot).unwrap();
    let start = 24 + u32::from_le_bytes(bad[20..24].try_into().unwrap()) as usize;
    bad[start..].fill(0);
    fs::write(&slot, bad).unwrap();
    let out = engine(&[
        "--game-load",
        &slot,
        "--game-for-ms",
        "1400",
        "--game-save",
        &slot,
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("from previous generation") && stderr.contains("checksum"),
        "{stderr}"
    );
    assert_eq!(fs::read(&previous).unwrap(), old_previous);
    fs::write(&copy, first).unwrap();
    ok(&[
        "--game-load",
        &copy,
        "--game-for-ms",
        "1400",
        "--game-save",
        &copy,
    ]);
    assert_eq!(fs::read(&slot).unwrap(), fs::read(&copy).unwrap());
}
