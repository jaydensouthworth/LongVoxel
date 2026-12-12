use super::*;

#[test]
fn masks_keep_every_fine_hit_after_large_translations() -> Result<()> {
    let field = |m: i64| {
        Field::create(
            &Sector {
                center_m: [m as f64, -(m as f64), 0.],
                count: 4,
                ..Default::default()
            },
            &Tree {
                voxel_m: 0.0625,
                origin_m: [0.; 3],
                far: false,
            },
            [1, 2, 3, 4, 5],
        )
    };
    let home = field(0)?;
    let mut count = 0;
    for m in [-2_000_000, 2_000_000] {
        let translated = field(m)?;
        let mut dice = Dice(127);
        for _ in 0..1800 {
            let p = [0; 3].map(|_| (dice.symmetric() * 149.).floor() as i64);
            let v = [p[0] + 16 * m, p[1] - 16 * m, p[2]];
            let sample = |s: &Field, p, step| {
                let mut mat = [0; 64];
                let bits = s.sample_block(p, step, &mut mat, &mut [0.; 3]);
                (bits, mat)
            };
            let hit = sample(&translated, v, 1);
            assert_eq!(hit, sample(&home, p, 1));
            if hit.0 & 1 == 0 {
                continue;
            }
            count += 1;
            for size in [4, 16, 64, 256, 1024, 4096] {
                let base = v.map(|i| i.div_euclid(size) * size);
                let [x, y, z] = std::array::from_fn(|k| (v[k] - base[k]) / (size / 4));
                let bit = 1 << (x + 4 * y + 16 * z);
                assert_ne!(translated.classify(base, size), RegionClass::Empty);
                assert_ne!(translated.child_mask(base, size) & bit, 0);
                assert_ne!(sample(&translated, base, size / 4).0 & bit, 0);
            }
        }
    }
    assert!(count > 200);
    Ok(())
}
