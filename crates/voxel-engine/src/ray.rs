//! Exact CPU ray queries on a signed voxel grid.

use anyhow::{ensure, Context, Result};
use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoxelHit<T> {
    pub voxel: [i64; 3],
    pub distance_m: f64,
    /// Distance at the next cell boundary, clipped to the requested reach.
    pub exit_m: f64,
    /// Outward normals of the faces crossed on entry. An edge or corner
    /// can set multiple axes. The initial cell has no entry face.
    pub entry_normal: [i8; 3],
    pub value: T,
}

/// Visit cells along a ray until the callback accepts one. The origin and
/// inclusive reach are in metres. At an exact grid boundary the ray starts
/// in the cell it enters. A ray lying along a boundary uses its positive side.
pub fn cast<T>(
    origin: DVec3,
    direction: DVec3,
    reach_m: f64,
    voxel_m: f64,
    mut visit: impl FnMut([i64; 3]) -> Option<T>,
) -> Result<Option<VoxelHit<T>>> {
    let direction = direction.try_normalize().context("invalid ray direction")?;
    ensure!(origin.is_finite() && reach_m.is_finite() && reach_m >= 0.0, "invalid ray origin or reach");
    ensure!(voxel_m.is_finite() && voxel_m > 0.0, "invalid voxel size");

    let start = origin / voxel_m;
    let reach = reach_m / voxel_m;
    let end = start + direction * reach;
    let in_grid = |v: f64| v >= i64::MIN as f64 && v < -(i64::MIN as f64);
    ensure!((0..3).all(|a| in_grid(start[a]) && in_grid(end[a])), "ray exceeds voxel coordinates");

    let mut voxel = start.floor().as_i64vec3().to_array();
    let mut step = [0_i8; 3];
    let mut next = [f64::INFINITY; 3];
    let mut delta = [f64::INFINITY; 3];
    for a in 0..3 {
        let d = direction[a];
        if d == 0.0 {
            continue;
        }
        let fraction = start[a] - start[a].floor();
        delta[a] = d.abs().recip();
        if d > 0.0 {
            step[a] = 1;
            next[a] = (1.0 - fraction) / d;
        } else {
            step[a] = -1;
            if fraction == 0.0 {
                voxel[a] = voxel[a].checked_sub(1).context("ray left voxel coordinates")?;
                next[a] = delta[a];
            } else {
                next[a] = fraction / -d;
            }
        }
    }

    let mut distance = 0.0;
    let mut entry_normal = [0; 3];
    loop {
        let next_crossing = next[0].min(next[1]).min(next[2]);
        if let Some(value) = visit(voxel) {
            return Ok(Some(VoxelHit {
                voxel, distance_m: distance * voxel_m, exit_m: next_crossing.min(reach) * voxel_m,
                entry_normal, value,
            }));
        }
        distance = next_crossing;
        if distance > reach {
            return Ok(None);
        }
        entry_normal = [0; 3];
        for a in 0..3 {
            if next[a] == distance {
                voxel[a] = voxel[a].checked_add(i64::from(step[a])).context("ray left voxel coordinates")?;
                entry_normal[a] = -step[a];
                next[a] += delta[a];
            }
        }
    }
}

/// First occupied surface voxel, including buried material exposed by carving.
/// The source can also be queried by a background worker independently of a scene.
pub fn cast_surface(source: &dyn crate::source::VoxelSource, origin: DVec3, direction: DVec3, reach_m: f64, voxel_m: f64)
    -> Result<Option<VoxelHit<()>>> {
    // Cache the current 4x4x4 block across consecutive fine voxel visits.
    let mut block = None;
    let mut mask = 0;
    let occupied = |voxel: [i64; 3]| {
        let low = voxel.map(|n| n.div_euclid(4) * 4);
        if block != Some(low) {
            block = Some(low);
            mask = source.sample_block(low, 1, &mut [0; 64], &mut [0.; 3]);
            mask |= source.buried(low, 1, &mut [0; 64]);
        }
        let bit = voxel[0].rem_euclid(4) + 4 * voxel[1].rem_euclid(4) + 16 * voxel[2].rem_euclid(4);
        (mask & (1 << bit) != 0).then_some(())
    };
    cast(origin, direction, reach_m, voxel_m, occupied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_corners_endpoints_and_negative_coordinates() {
        let start = DVec3::new(-2_000_000.0, 0.5, 2_000_000.0);
        let first = cast(start, DVec3::NEG_X, 0.0, 1.0, |_| Some(())).unwrap().unwrap();
        assert_eq!(first.voxel, [-2_000_001, 0, 2_000_000]);
        assert_eq!(first.entry_normal, [0; 3]);

        let accept = |p: [i64; 3]| (p[0] == -2_000_002).then_some(7);
        assert!(cast(start, DVec3::NEG_X, 0.99, 1.0, accept).unwrap().is_none());
        let hit = cast(start, DVec3::NEG_X, 1.0, 1.0, accept).unwrap().unwrap();
        assert_eq!((hit.distance_m, hit.entry_normal, hit.value), (1.0, [1, 0, 0], 7));

        let mut path = Vec::new();
        let hit = cast(DVec3::splat(0.5), DVec3::ONE, 2.0, 1.0, |p| {
            path.push(p);
            (p == [1; 3]).then_some(())
        }).unwrap().unwrap();
        assert_eq!(path, [[0; 3], [1; 3]]);
        assert_eq!(hit.entry_normal, [-1; 3]);
        assert!(cast(start, DVec3::ZERO, 1.0, 1.0, accept).is_err());
        assert!(cast(DVec3::splat(f64::MAX), DVec3::X, 1.0, 1.0, accept).is_err());
    }
}
