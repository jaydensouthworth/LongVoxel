//! CPU cost of publishing a light edit to the renderer and encoding its two frame slots.
use super::*;
use std::hint::black_box;
use std::time::Instant;

const ORIGIN: [f64; 3] = [2_000_000., 0., -2_000_000.];

fn light(i: usize) -> PointLight {
    PointLight {
        position: [
            ORIGIN[0] + (i % 97) as f64 * 24.,
            ((i / 97) % 17) as f64 * 12.,
            ORIGIN[2] + (i / (17 * 97)) as f64 * 24.,
        ],
        color: [1., 0.5, 0.25],
        intensity: 4.,
        radius_m: 8.,
    }
}

fn measure(
    label: &str,
    mut lights: Vec<PointLight>,
    mut edit: impl FnMut(&mut Vec<PointLight>, usize),
) -> Result<()> {
    let count = lights.len();
    let mut tree = LightTree::build(&lights)?;
    let bytes = (count * 2 + 1) * size_of::<GpuLightNode>();
    let mut slots = [vec![0u8; bytes], vec![0u8; bytes]];
    for slot in &mut slots {
        tree.write(ORIGIN, slot);
    }
    let mut times = [(); 4].map(|_| Vec::new());
    let mut pending: [LightWrites; 2] = Default::default();
    for i in 0..=120 {
        edit(&mut lights, i);
        let start = Instant::now();
        let changes = tree.apply(tree.prepare(black_box(&lights))?);
        for slot in &mut pending {
            slot.merge(&changes);
        }
        let updated = start.elapsed();
        pending[0].upload(&tree, ORIGIN, black_box(&mut slots[0]));
        let first_frame = start.elapsed();
        pending[1].upload(&tree, ORIGIN, black_box(&mut slots[1]));
        let both = start.elapsed();
        if i > 0 {
            for (samples, elapsed) in times.iter_mut().zip([
                updated,
                first_frame - updated,
                first_frame,
                both - first_frame,
            ]) {
                samples.push(elapsed);
            }
        }
    }
    for (phase, mut samples) in [
        "update",
        "first slot write",
        "update + first slot",
        "second slot write",
    ]
    .into_iter()
    .zip(times)
    {
        samples.sort();
        eprintln!(
            "local light {label} {phase} lights={count} n={} p50={:?} p99={:?} max={:?}",
            samples.len(),
            samples[samples.len().div_ceil(2) - 1],
            samples[(99 * samples.len()).div_ceil(100) - 1],
            samples.last().unwrap()
        );
    }
    Ok(())
}

#[test]
#[ignore = "release CPU timings for light edits and both renderer upload slots"]
fn local_light_refresh_profile() -> Result<()> {
    for count in [1_000, 10_000, 99_999] {
        measure(
            "add/remove",
            (0..count).map(light).collect(),
            |lights, i| {
                if i % 2 == 0 {
                    lights.push(light(count));
                } else {
                    lights.pop();
                }
            },
        )?;
    }
    let count = 99_999;
    let grid = || (0..count).map(light).collect();
    measure("front insertion/removal", grid(), |lights, i| {
        if i % 2 == 0 {
            lights.insert(0, light(0));
        } else {
            lights.remove(0);
        }
    })?;
    measure("distant move", grid(), |lights, i| {
        lights[count / 2].position = if i % 2 == 0 {
            [-100_000., 0., 300_000.]
        } else {
            light(count / 2).position
        };
    })?;
    measure("radius and radiance", grid(), |lights, i| {
        let l = &mut lights[count / 2];
        l.radius_m = if i % 2 == 0 { 1000. } else { 8. };
        l.intensity = if i % 2 == 0 { 20. } else { 4. };
    })?;
    let coincident = (0..count)
        .map(|i| PointLight {
            intensity: (i + 1) as f32,
            ..light(0)
        })
        .collect();
    measure("coincident radiance", coincident, |lights, i| {
        lights[count - 1].intensity = if i % 2 == 0 { 0.5 } else { count as f32 };
    })
}
