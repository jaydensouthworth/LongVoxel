//! Compiles the renderer's GLSL programs to SPIR-V with glslc.

use std::env;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

fn compile(
    glslc: &OsStr,
    shaders: &Path,
    source: &Path,
    output: &Path,
    define: Option<&str>,
) -> io::Result<()> {
    let mut cmd = Command::new(glslc);
    cmd.args(["--target-env=vulkan1.3", "-O"]);
    if let Some(define) = define {
        cmd.arg(format!("-D{define}"));
    }
    let status = cmd
        .arg("-I")
        .arg(shaders)
        .arg(source)
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| {
            io::Error::other(format!(
                "could not run {glslc:?} for {}: {e}",
                source.display()
            ))
        })?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "glslc failed to build {} ({status})",
            output.display()
        )));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Cargo normally normalizes manifest paths when it reuses a target.
    // option_env! also fingerprints the build-script *executable*. Tracking
    // only the shader directory can rerun another checkout's older recipe.
    if let Some(config) = option_env!("LONGVOXEL_CARGO_CONFIG") {
        println!("cargo:rerun-if-changed={config}");
    }
    println!("cargo:rerun-if-env-changed=LONGVOXEL_CARGO_CONFIG");
    println!("cargo:rerun-if-env-changed=GLSLC");
    let shaders = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("shaders");
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let glslc = env::var_os("GLSLC").unwrap_or_else(|| "glslc".into());
    println!("cargo:rerun-if-changed={}", shaders.display());
    for entry in std::fs::read_dir(&shaders)? {
        let source = entry?.path();
        if matches!(
            source.extension().and_then(OsStr::to_str),
            Some("comp" | "vert" | "frag")
        ) {
            let mut output = source.file_name().unwrap().to_owned();
            output.push(".spv");
            compile(&glslc, &shaders, &source, &out.join(output), None)?;
        }
    }
    for (source, output, define) in [
        ("trace.comp", "trace_stats.comp.spv", "TRACE_STATS"),
        ("trace.comp", "trace_sway.comp.spv", "SWAY_PASS"),
        ("crowd_resolve.frag", "crowd_cached.frag.spv", "CACHED_RECEIVERS"),
        ("crowd_key.frag","crowd_cluster.frag.spv","CLUSTER"),
        ("crowd.mesh", "crowd.mesh.spv","VISIBILITY"),
        ("crowd.mesh", "crowd_mask.mesh.spv","CLIP_KEY"),
        ("crowd_key.frag", "crowd_mask.frag.spv","CLIP_KEY"),
        ("crowd.vert", "crowd_gather.vert.spv","COMPACT_BASE"),
        ("crowd.vert", "crowd_cast.vert.spv", "NEAR_CAST"),
        ("crowd_ground.frag", "crowd_live_ground.frag.spv", "NEAR_RECEIVE"),
        ("crowd_ground.frag", "crowd_under.frag.spv", "UNDER"),
        ("crowd_ground.frag", "crowd_live_under.frag.spv", "LIVE_UNDER"),
        ("crowd_far.frag", "crowd_far_coverage.frag.spv", "MULTISAMPLE"),
        ("crowd.vert", "crowd_window.vert.spv", "WINDOW_ONLY"),
        ("crowd.vert", "crowd_receive.vert.spv", "NEAR_RECEIVE"),
        ("crowd.vert", "crowd_keys.vert.spv", "VISIBILITY"),
        ("crowd.vert", "crowd_compact.vert.spv", "COMPACT_RECEIVE"),
        ("crowd.frag", "crowd_receive.frag.spv", "NEAR_RECEIVE"),
        ("crowd.frag", "crowd_opaque.frag.spv", "OPAQUE"),
        ("crowd.frag", "crowd_opaque_receive.frag.spv", "OPAQUE_RECEIVE"),
        ("shade.comp", "shade_bodies.comp.spv", "BODY_REFLECTIONS"),
        ("shade.comp", "shade_meshes.comp.spv", "MESH_RAYS"),
        ("shade.comp", "shade_query.comp.spv", "MESH_HARDWARE"),
        ("body.frag", "body_query.frag.spv", "MESH_HARDWARE"),
        ("mesh.frag", "mesh_query.frag.spv", "MESH_HARDWARE"),
        ("mesh.frag", "mesh_early.frag.spv", "MESH_EARLY"),
        ("mesh.frag", "mesh_query_early.frag.spv", "MESH_HARDWARE_EARLY"),
        (
            "resolve.comp",
            "resolve_bodies.comp.spv",
            "BODY_REFLECTIONS",
        ),
        ("body.vert", "body_coarse.vert.spv", "COARSE"),
        ("body.frag", "body_mesh.frag.spv", "MESH_RECEIVER"),
    ] {
        compile(
            &glslc,
            &shaders,
            &shaders.join(source),
            &out.join(output),
            Some(define),
        )?;
    }
    Ok(())
}
