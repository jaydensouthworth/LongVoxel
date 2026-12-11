//! Release-mode CPU measurements, independent of the viewer and renderer.
use std::{hint::black_box, time::Instant};
use voxel_engine::edit::{EditLayer, Shape};

#[test]
#[ignore = "measure writable edit blocks in a fresh process per material distribution"]
fn writable_blocks() {
    let distribution = std::env::var("LV_EDIT_PATTERN").unwrap_or_else(|_| "pair".into());
    let writes = match &*distribution {
        "uniform" => 1,
        "sparse" => 2,
        "pair" | "palette" | "full" => 256,
        _ => panic!("LV_EDIT_PATTERN expects uniform, sparse, pair, palette or full"),
    };
    let material = |i: i64| match &*distribution {
        "sparse" | "pair" => [0, 253][(i % 2) as usize],
        "palette" => ((i * 71) % 13) as u8,
        "full" => ((i * 29) % 251) as u8,
        _ => 7,
    };
    let at = |k: i64, i: i64| {
        [
            (k % 128 - 64) * 16 + i % 16,
            (k / 128 - 64) * 16 + i / 16,
            0,
        ]
    };
    let mut layer = EditLayer::default();
    let start = Instant::now();
    for k in 0..16_384 {
        for i in 0..writes {
            layer.set(at(k, i), material(i));
        }
    }
    let write = start.elapsed();
    let mut sum = 0u64;
    let start = Instant::now();
    for _ in 0..(256 / writes) {
        for k in 0..16_384 {
            for i in 0..writes {
                sum += u64::from(black_box(&layer).get(at(k, i)).unwrap());
            }
        }
    }
    let read = start.elapsed();
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let rss = status
        .lines()
        .find(|s| s.starts_with("VmRSS"))
        .unwrap_or("RSS unavailable");
    assert_eq!(
        sum,
        (0..writes).map(|i| u64::from(material(i))).sum::<u64>() * 16_384 * (256 / writes as u64)
    );
    eprintln!(
        "{distribution} {:?} {rss}  write {write:?} read {read:?}",
        layer.size()
    );
}

#[test]
#[ignore = "measure brush writes and complete capture, fill, undo and redo cycles"]
fn brush_cycles() {
    for history in [false, true] {
        for (case, samples) in [
            ("box", 128),
            ("sphere", 128),
            ("paint", 128),
            ("small", 2000),
            ("pixel", 20000),
        ] {
            let mut layer = EditLayer::default();
            layer.set_clean_budget(2 << 20);
            let mut times = Vec::with_capacity(samples);
            for i in 0..samples {
                let at = [-13 + (i as i64 % 7), 13, 18];
                let brush = match case {
                    "box" => Shape::Box {
                        lo: at,
                        hi: at.map(|x| x + 79),
                    },
                    "pixel" => Shape::Box { lo: at, hi: at },
                    "small" => Shape::Ball {
                        c: at.map(|x| x as f64 + 0.6),
                        r: 3.,
                    },
                    _ => Shape::Ball {
                        c: at.map(|x| x as f64 + 0.4),
                        r: 38.,
                    },
                };
                let mat = if case == "paint" {
                    (i % 23) as u8
                } else {
                    [0, 13][i % 2]
                };
                let start = Instant::now();
                let undo = history.then(|| layer.capture(brush).unwrap());
                black_box(&mut layer).fill(black_box(brush), mat);
                if let Some(before) = undo {
                    let redo = layer.try_restore(&before).unwrap();
                    black_box(layer.try_restore(&redo).unwrap());
                }
                times.push(start.elapsed());
                assert_eq!(layer.get(at), Some(mat));
            }
            times.sort_unstable();
            eprintln!(
                "{case} history={history} n={samples} p50 {:?} p99 {:?}",
                times[samples / 2],
                times[99 * samples / 100]
            );
        }
    }
}
