//! Compiles every GLSL shader under `shaders/` to SPIR-V with glslc.

use std::path::PathBuf;
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let shader_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?).join("shaders");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    println!("cargo:rerun-if-changed={}", shader_dir.display());

    let glslc = std::env::var("GLSLC").unwrap_or_else(|_| "glslc".to_string());

    for entry in std::fs::read_dir(&shader_dir)? {
        let path = entry?.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext, "comp" | "vert" | "frag" | "glsl") {
            continue;
        }
        if ext == "glsl" {
            // include-only file; compilation of includers is triggered by rerun-if-changed
            continue;
        }
        let file_name = path.file_name().unwrap().to_str().unwrap();
        let out_path = out_dir.join(format!("{file_name}.spv"));
        let status = Command::new(&glslc)
            .args([
                "--target-env=vulkan1.3",
                "-O",
                "-I",
                shader_dir.to_str().unwrap(),
            ])
            .arg(&path)
            .arg("-o")
            .arg(&out_path)
            .status()
            .map_err(|e| anyhow::anyhow!("failed to run {glslc}: {e} (is glslc on PATH? use `nix develop`)"))?;
        anyhow::ensure!(status.success(), "glslc failed on {}", path.display());
    }
    // the trace pass again, counting what its rays do (debug mode 2)
    let status = Command::new(&glslc)
        .args([
            "--target-env=vulkan1.3",
            "-O",
            "-DTRACE_STATS",
            "-I",
            shader_dir.to_str().unwrap(),
        ])
        .arg(shader_dir.join("trace.comp"))
        .arg("-o")
        .arg(out_dir.join("trace_stats.comp.spv"))
        .status()?;
    anyhow::ensure!(status.success(), "glslc failed on trace.comp (statistics)");
    // ... and once more as the pass that traces rays through leaves that
    // sway, with the walk that moves their voxels
    let status = Command::new(&glslc)
        .args([
            "--target-env=vulkan1.3",
            "-O",
            "-DSWAY_PASS",
            "-I",
            shader_dir.to_str().unwrap(),
        ])
        .arg(shader_dir.join("trace.comp"))
        .arg("-o")
        .arg(out_dir.join("trace_sway.comp.spv"))
        .status()?;
    anyhow::ensure!(status.success(), "glslc failed on trace.comp (sway)");
    for name in ["shade", "resolve"] {
        let status = Command::new(&glslc)
            .args(["--target-env=vulkan1.3", "-O", "-DBODY_REFLECTIONS", "-I"])
            .arg(&shader_dir)
            .arg(shader_dir.join(format!("{name}.comp")))
            .arg("-o")
            .arg(out_dir.join(format!("{name}_bodies.comp.spv")))
            .status()?;
        anyhow::ensure!(status.success(), "glslc failed on {name}.comp (body reflections)");
    }
    // ... and the bodies' vertex shader as it is for a device that can
    // shade a primitive more coarsely than a fragment a pixel
    let status = Command::new(&glslc)
        .args([
            "--target-env=vulkan1.3",
            "-O",
            "-DCOARSE",
            "-I",
            shader_dir.to_str().unwrap(),
        ])
        .arg(shader_dir.join("body.vert"))
        .arg("-o")
        .arg(out_dir.join("body_coarse.vert.spv"))
        .status()?;
    anyhow::ensure!(status.success(), "glslc failed on body.vert (coarse)");
    Ok(())
}
