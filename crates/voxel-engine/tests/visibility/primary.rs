use super::{
    fixture::{Page, N},
    gpu::{Bench, Case, Pass},
};
use anyhow::{ensure, Result};

const W: u32 = 1280;
const H: u32 = 720;
const SOURCE: &str = include_str!("primary.comp");

// Independent integer grid walk in quarter-voxel units. Compare rational
// crossing times by cross multiplication. Neither camera has zero components.
fn first(page: &Page, x: i32, y: i32, tilt: bool, phase: Option<i32>) -> Option<[usize; 3]> {
    let (mut u, mut v, mut f) = (2 * x + 1 - W as i32, 2 * y + 1 - H as i32, 1080);
    if let Some(j) = phase {
        u *= 32;
        v = v * 32 + 2 * j - 31;
        f *= 32;
    }
    let (eye, dir) = if tilt {
        ([513, 665, 66], [5 * u, -3 * f - 4 * v, 4 * f - 3 * v])
    } else {
        ([513, 666, 65], [u, -v, 1080])
    };
    let mut p = eye.map(|v| v / 4);
    let speed = dir.map(i32::abs);
    let mut dist: [i32; 3] = std::array::from_fn(|k| {
        if dir[k] > 0 {
            4 - eye[k] % 4
        } else {
            eye[k] % 4
        }
    });
    while p.iter().all(|v| (0..N as i32).contains(v)) {
        let cell = p.map(|v| v as usize);
        if page.occupied(cell) {
            return Some(cell);
        }
        let mut axis = 0;
        for k in 1..3 {
            if dist[k] * speed[axis] < dist[axis] * speed[k] {
                axis = k;
            }
        }
        let num = dist[axis];
        for k in 0..3 {
            if dist[k] * speed[axis] == num * speed[k] {
                p[k] += dir[k].signum();
                dist[k] += 4;
            }
        }
    }
    None
}

fn covers(id: u32, cell: Option<[usize; 3]>) -> bool {
    match cell {
        None => id == u32::MAX,
        Some(p) => {
            id >> 24 <= 6
                && (0..3)
                    .all(|k| ((id >> (8 * k)) & 255) == (p[k] as u32 & (u32::MAX << (id >> 24))))
        }
    }
}

pub fn run(b: &mut Bench, page: &Page, name: &str, rounds: usize) -> Result<()> {
    for (tilt, camera) in [(false, "ALIGNED"), (true, "TILTED")] {
        let walk = [Pass {
            pipeline: b.compile(SOURCE, &[camera, "WALK"])?,
            groups: W * H / 64,
            args: [0; 4],
        }];
        let col = [Pass {
            pipeline: b.compile(SOURCE, &[camera])?,
            groups: W * 2 * (H / 2).div_ceil(32) / 64,
            args: [0; 4],
        }];
        let crop = [Pass {
            pipeline: b.compile(SOURCE, &[camera, "CROP"])?,
            ..col[0]
        }];
        let cases = [
            Case::new("traceSVO", &walk),
            Case::new("column32", &col),
            Case::new("columnCrop", &crop),
        ];
        let n = (W * H) as usize;
        let index = b.read(&cases[0], n)?;
        let ids = b.read(&cases[1], n)?;
        ensure!(
            ids == b.read(&cases[2], n)?,
            "{camera} beam crop dropped a first hit"
        );
        let mut differences = 0;
        for i in 0..n {
            let different = ids[i] != index[i];
            if different || i % 251 == 0 {
                let (x, y) = ((i as u32 % W) as i32, (i as u32 / W) as i32);
                let cell = first(page, x, y, tilt, None);
                ensure!(
                    covers(ids[i], cell),
                    "{camera} pixel ({x},{y}) column {:#x} walk {:#x} oracle {cell:?}",
                    ids[i],
                    index[i]
                );
                if different {
                    ensure!(
                        !covers(index[i], cell),
                        "both cell IDs contain the same hit"
                    );
                    differences += 1;
                }
            }
        }
        let label = format!("{name} primary {camera}");
        let hits = ids.iter().filter(|&&v| v != u32::MAX).count();
        println!("{label} checked={n} hits={hits} engine_differences={differences}");
        let times = b.measure(&label, &cases, rounds)?;
        println!(
            "{label} ratio={:.4}x cropped={:.4}x",
            times[0] / times[1],
            times[0] / times[2]
        );
    }
    Ok(())
}

pub fn jitter(b: &mut Bench, page: &Page, name: &str, rounds: usize) -> Result<()> {
    const PLANE: u32 = W * 80;
    const N: usize = (32 * PLANE) as usize;
    let mut phase = |defs: &[&str]| -> Result<Pass> {
        let defs = [&["JITTER", "TILTED"][..], defs].concat();
        Ok(Pass {
            pipeline: b.compile(SOURCE, &defs)?,
            groups: PLANE / 64,
            args: [0; 4],
        })
    };
    let walk = [Pass {
        groups: 32 * PLANE / 64,
        ..phase(&["WALK"])?
    }];
    let direct = [phase(&["CROP"])?];
    let events = [phase(&["CROP", "XOR_EVENTS"])?, phase(&["SCAN"])?];
    let cases = [
        Case::new("trace32", &walk),
        Case::new("joint", &direct),
        Case {
            clear_bytes: 4 * N as u64,
            ..Case::new("xor+scan", &events)
        },
        Case::new("scan", &events[1..]),
    ];
    let index = b.read(&cases[0], N)?;
    let ids = b.read(&cases[1], N)?;
    ensure!(
        b.read(&cases[2], N)? == ids,
        "reconstructed IDs differ from joint traversal"
    );
    let mut differences = 0;
    let mut changes = 0;
    for i in 0..N {
        let different = ids[i] != index[i];
        if i >= PLANE as usize && ids[i] != ids[i - PLANE as usize] {
            changes += 1;
        }
        if different || i % 251 == 0 {
            let x = (i as u32 % W) as i32;
            let row = (i as u32 % PLANE / W) as i32;
            let y = 72 * (row / 8) + 32 + row % 8;
            let j = (i as u32 / PLANE) as i32;
            let cell = first(page, x, y, true, Some(j));
            ensure!(
                covers(ids[i], cell),
                "{name} jitter ({x},{y},{j}) got {:#x}, expected {cell:?}",
                ids[i]
            );
            if different {
                ensure!(
                    !covers(index[i], cell),
                    "both jitter IDs contain the same hit"
                );
                differences += 1;
            }
        }
    }
    let label = format!("{name} jitter");
    println!("{label} checked={N} changes={changes} engine_differences={differences}");
    let times = b.measure(&label, &cases, rounds)?;
    println!(
        "{label} joint={:.3}x xor={:.3}x",
        times[0] / times[1],
        times[0] / times[2]
    );
    Ok(())
}
