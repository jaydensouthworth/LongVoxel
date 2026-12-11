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
