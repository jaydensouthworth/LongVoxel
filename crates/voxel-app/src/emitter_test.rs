//! `--emitter-test`: what each emitter is in the middle of goes with it
//! when the scene's list of emitters changes.
//!
//! The engine's particles keep, for each emitter, whether it has let off
//! its burst and when its next is due - by the emitter's place in the
//! list (voxel-engine, `particles.rs`). A scene's list is made again
//! from its rows whenever one of them changes (voxel-scene,
//! `effects.rs`), and an emitter taken out of it moves every one after
//! it up a place. The particles are told where each has gone
//! (`HeadlessRenderer::remap_emitters`); told nothing, the emitter that moves
//! into the first one's place lets off its burst a second time.
//!
//! The test, of a scene with three emitters or more (its first no
//! burst's, the next one a burst's: `tools/measure/emitter_remap.sh` has
//! one such), with the camera held still: the same frames four times
//! over, each from nothing -
//! - with the scene left as it is, twice: what two runs of one thing
//!   differ by;
//! - with the entity that carries the first emitter put out of use half
//!   way, and the particles told;
//! - the same, and the particles told nothing: the fault, which the test
//!   has to be able to see.
//!
//! The last frame of each is compared with the first run's, and kept
//! (`<out>_kept.png`, `_kept_again`, `_told`, `_untold`). It holds if
//! the told run is as near the first as the first is to itself, and the
//! untold one is not. The first emitter's own particles are no part of
//! what is compared if the camera looks away from them.

use anyhow::{ensure, Context as _, Result};
use std::path::Path;
use voxel_engine::gpu::Gpu;
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::types::FrameSetup;
use voxel_scene::effects::emitters_moved;
use voxel_scene::{Change, Scene, Target};

/// How two pictures differ: the mean, over their pixels, of the most any
/// channel differs by (of 255), and how many pixels differ by more than 8.
fn differ(a: &[u8], b: &[u8]) -> (f64, usize) {
    let (mut sum, mut over) = (0u64, 0usize);
    for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let d = (0..3).map(|c| x[c].abs_diff(y[c])).max().unwrap_or(0);
        sum += d as u64;
        over += (d > 8) as usize;
    }
    (sum as f64 / (a.len() / 4).max(1) as f64, over)
}

/// `renderer_for`: a renderer as the run's own is made, with the world,
/// its materials and its light, and no effects yet; `size`: of its
/// pictures. `setup`: the frame to draw, by its number. `out`: where a
/// picture of the run would be written; each of the four is written
/// beside it.
pub fn run(
    scene: &mut Scene,
    gpu: &mut Gpu,
    renderer_for: &mut dyn FnMut(&mut Gpu, u32, u32) -> Result<HeadlessRenderer>,
    (width, height): (u32, u32),
    setup: &dyn Fn(u32) -> FrameSetup,
    frames: u32,
    out: &Path,
) -> Result<()> {
    let first = scene.emitters().iter().flatten().next().cloned().context("--emitter-test: no entity of this scene carries an emitter")?;
    ensure!(scene.emitters().len() >= 3, "--emitter-test: the scene has {} emitters; it takes the first of three away", scene.emitters().len());
    ensure!(frames >= 8, "--emitter-test: {frames} frames (--frames) is too few to change anything half way");
    let half = frames / 2;
    log::info!(
        "emitter-test: {} emitters; the entity \"{first}\", which carries the first, is taken away after frame {half} of {frames}",
        scene.emitters().len()
    );

    let mut pictures: Vec<Vec<u8>> = Vec::new();
    // (taken away?, the particles told?)
    for (name, away, told) in [("kept", false, false), ("kept_again", false, false), ("told", true, true), ("untold", true, false)] {
        let mut renderer = renderer_for(gpu, width, height)?;
        let mut undo = None;
        let draw = (|| -> Result<Vec<u8>> {
            renderer.set_effects(gpu, scene.effects().clone())?;
            for frame in 0..frames {
                if away && frame == half {
                    let (before, version) = (scene.emitters().to_vec(), scene.effects_version());
                    // (put out of use, which is how a thing of any layer is
                    // taken out of a scene from the layer being written: its
                    // emitter is in the list no longer)
                    undo = Some(scene.apply(Change::SetOff { target: Target::Entity(first.clone()), off: true })?);
                    // (what whoever draws a scene does when its effects have
                    // been made again: the particles told where each emitter
                    // has gone, and the effects set anew)
                    ensure!(scene.effects_version() != version, "--emitter-test: an emitter was taken away and the scene's effects are as they were");
                    renderer.set_effects(gpu, scene.effects().clone())?;
                    if told {
                        renderer.remap_emitters(&emitters_moved(&before, scene.emitters()))?;
                        // A different viewport renders first. A process-wide
                        // remap would be consumed here and the main view's
                        // near brazier would fire again.
                        let mut preview = renderer_for(gpu, 64, 64)?;
                        let draw = preview.set_effects(gpu, scene.effects().clone())
                            .and_then(|()| preview.render(gpu, &setup(frame + 1)));
                        preview.destroy(gpu);
                        draw?;
                    }
                }
                renderer.render(gpu, &setup(frame + 1))?;
            }
            renderer.read_pixels(gpu)
        })();
        renderer.destroy(gpu);
        // Even a failed frame leaves the scene as the caller handed it to us.
        if let Some(undo) = undo {
            scene.apply(undo)?;
        }
        let pixels = draw?;
        let file = out.with_file_name(format!(
            "{}_{name}.png",
            out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "emitter_test".into())
        ));
        save_png(&file, width, height, &pixels)?;
        pictures.push(pixels);
    }

    let said = |what: &str, (mean, over): (f64, usize)| log::info!("emitter-test: {what}: {mean:.4}/255 in the mean, {over} px beyond 8/255");
    let (noise, told, untold) = (differ(&pictures[0], &pictures[1]), differ(&pictures[0], &pictures[2]), differ(&pictures[0], &pictures[3]));
    said("the scene left as it is, against itself", noise);
    said("the first emitter taken away and the particles told, against the scene left as it is", told);
    said("the first emitter taken away and the particles told nothing, against the scene left as it is", untold);
    // (as near as a thing is to itself: twice what two runs of the same
    // differed by, and a little, since those two are one sample of it)
    let within = |d: (f64, usize)| d.0 <= 2.0 * noise.0 + 0.02 && d.1 <= 2 * noise.1 + 16;
    match (within(told), within(untold)) {
        (true, false) => log::info!("ok: an emitter taken away leaves the others what they were in the middle of; left untold, they are not what they were"),
        (false, _) => anyhow::bail!("FAILED: an emitter edit changed the picture after another viewport rendered"),
        (true, true) => anyhow::bail!("FAILED: the test saw nothing of the fault: with the particles told nothing the picture is the same (is the second emitter's effect a burst's, and in view?)"),
    }
    Ok(())
}
