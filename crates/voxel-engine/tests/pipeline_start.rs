//! Cold start, renderer recreation and a new device in one process.
//! Use a fresh LV_PIPELINE_CACHE directory for the first run, then reuse it.
use anyhow::Result;
use std::time::Instant;
use voxel_engine::{gpu::Gpu, renderer::TraceRenderer};

#[test]
#[ignore = "requires a Vulkan device"]
fn time_terrain_pipeline_startup() -> Result<()> {
    for session in 0..2 {
        let start = Instant::now();
        let mut gpu = Gpu::new(false)?;
        println!(
            "device {session} creation took {:.2} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
        for (index, w) in [832, 832, 1025].into_iter().enumerate() {
            let start = Instant::now();
            let renderer = TraceRenderer::new(&mut gpu, w, 513)?;
            println!(
                "device {session} renderer {index} width {w} took {:.2} ms",
                start.elapsed().as_secs_f64() * 1e3
            );
            renderer.destroy(&mut gpu);
        }
        let finish = Instant::now();
        drop(gpu);
        println!(
            "device {session} shutdown took {:.2} ms",
            finish.elapsed().as_secs_f64() * 1e3
        );
    }
    Ok(())
}
