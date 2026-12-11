//! Publish from one directory, move it, run the packaged executable from
//! a third one and start a deterministic game without naming a scene.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use voxel_scene::package::{Manifest, MANIFEST};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(cwd: &Path, player: &Path, args: &[&str]) -> String {
    let out = Command::new(player)
        .current_dir(cwd)
        .args(args)
        .env("RUST_LOG", "error")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn shipped_player_runs_the_selected_entry_scene_from_an_unrelated_folder() {
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "lv-player-{}-{}",
        std::process::id(),
        voxel_scene::IdText::mint()
    )));
    let tmp = &scratch.0;
    fs::create_dir(tmp).unwrap();
    let app = Path::new(env!("CARGO_BIN_EXE_voxel"));
    let input = "assets/scenes/walk-course/walk.run.ron";
    run(
        tmp,
        app,
        &[
            "--package",
            "build",
            "--scene",
            "waystation",
            "--scene",
            "walk-course",
            "--scene",
            "audio",
            "--entry",
            "walk-course",
            "--include",
            input,
            "--with-player",
        ],
    );
    let moved = tmp.join("moved game");
    fs::rename(tmp.join("build"), &moved).unwrap();
    let manifest = Manifest::read(&moved).unwrap();
    assert_eq!(manifest.entry, "walk-course");
    assert!(moved.join(MANIFEST).is_file());
    let player = moved.join(manifest.player.unwrap());
    let verified = run(tmp, &player, &["--verify-package", "moved game"]);
    assert!(verified.contains("entry  walk-course"));
    let recipe = moved.join(input);
    let output = run(
        tmp,
        &player,
        &[
            "--game",
            recipe.to_str().unwrap(),
            "--game-for-ms",
            "417",
            "--game-save",
            "game-save",
        ],
    );
    assert!(output.contains("Game saved at tick 25"), "{output}");
    assert!(tmp.join("game-save").exists());
    let damage = fs::read(&recipe).unwrap();
    fs::write(&recipe, vec![0; damage.len()]).unwrap();
    let damaged = Command::new(&player)
        .current_dir(tmp)
        .args(["--verify-package", "moved game"])
        .output()
        .unwrap();
    assert!(!damaged.status.success());
    assert!(String::from_utf8_lossy(&damaged.stderr).contains("checksum mismatch"));
}
