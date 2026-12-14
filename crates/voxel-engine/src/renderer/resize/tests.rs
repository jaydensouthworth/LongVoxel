use super::*;
use crate::renderer::HOLES_WITH;

fn device() -> vk::PhysicalDeviceLimits {
    vk::PhysicalDeviceLimits {
        max_image_dimension2_d: 16384,
        max_storage_buffer_range: u32::MAX,
        ..Default::default()
    }
}

fn layout(w: u32, h: u32) -> Layout {
    Layout::new(w, h, &device()).unwrap()
}

#[test]
fn ray_layout_covers_full_rate_4k_and_odd_ultrawide_frames() {
    let tiles = |w: u32, h: u32| w.div_ceil(32) * h.div_ceil(32);
    assert_eq!(SINGLE, 3839);
    assert!(!split_dispatch(SINGLE));
    assert!(split_dispatch(SINGLE + 1));
    assert!(!split_dispatch(tiles(2560, 1440)));
    assert!(!split_dispatch(tiles(3232, 1216)));
    assert!(split_dispatch(tiles(3840, 1024)));
    assert_eq!(tiles(4225, 1025), 133 * 33);
    assert_eq!(tiles(3840, 2160), 120 * 68);
    assert_eq!(tiles(7680, 4320), 240 * 135);
    let stride = tile_stride(&device());
    assert_eq!(stride, 262144);
    for (w, h) in [
        (1, 1),
        (16384, 1),
        (1, 16384),
        (513, 289),
        (1600, 900),
        (2463, 1388),
        (1920, 1080),
        (2560, 1440),
        (3839, 2159),
        (3840, 2160),
        (3841, 2161),
        (4225, 1025),
        (1025, 4225),
        (5120, 1440),
        (7680, 4320),
        (16384, 4096),
        (16384, 16352),
    ] {
        let count = tiles(w, h);
        let l = layout(w, h);
        assert!(count <= stride);
        assert_eq!(
            l.ray_bytes,
            (u64::from(count) * 1024 + u64::from(HOLE_CAP)) * 16
        );
        let mut limits = device();
        limits.max_storage_buffer_range = l.ray_bytes as u32 - 1;
        assert!(Layout::new(w, h, &limits).is_err());
        limits.max_storage_buffer_range += 1;
        assert!(Layout::new(w, h, &limits).is_ok());
        assert!(count <= tile_stride(&limits));
        assert_eq!(split_dispatch(count), count * 16 + HOLE_CAP / 64 > 65535);
        let groups = (w * h + HOLE_CAP).div_ceil(64);
        let rows = if split_dispatch(tile_stride(&limits)) {
            64
        } else {
            1
        };
        assert!(groups.div_ceil(rows) <= 65535);
        assert!(split_dispatch(count) || count * 16 + HOLES_WITH / 64 <= 65535);
        assert!(w.div_ceil(32) * 16 <= 65535 && h.div_ceil(32) <= 65535);
        assert!(l.pyramid_bytes < l.ray_bytes && l.mirror_bytes < l.ray_bytes);
    }
}

#[test]
fn invalid_sizes_fail_before_any_allocation() {
    let mut limits = device();
    for (w, h) in [
        (0, 10),
        (10, 0),
        (u32::MAX, u32::MAX),
        (16384, 16384),
        (1, 16385),
    ] {
        assert!(Layout::new(w, h, &limits).is_err());
    }
    limits.max_image_dimension2_d = 32768;
    assert!(Layout::new(16385, 1, &limits).is_err());
    limits.max_image_dimension2_d = 4096;
    assert!(Layout::new(4097, 1, &limits).is_err());
    limits.max_image_dimension2_d = 256;
    // The active viewport fits, but the recovery part of the G-buffer does not.
    assert!(Layout::new(256, 256, &limits).is_err());
}

#[test]
fn mirror_requests_never_reach_recovery_rays_on_a_larger_backing() {
    // One mirrored request per pixel, including every missing pixel on
    // a first sparse frame. The two lists grow from opposite ends.
    for alignment in [1, 16, 32, 64, 256] {
        let mut limits = device();
        limits.min_storage_buffer_offset_alignment = alignment;
        for (w, h) in [(1, 1), (32, 32), (511, 287), (2463, 1388), (4096, 2160)] {
            let l = Layout::new(w, h, &limits).unwrap();
            let start = l.ray_offset;
            let recovery = start + u64::from(w.div_ceil(32) * h.div_ceil(32) * 1024) * 16;
            assert!(start >= 32 && start % alignment == 0);
            assert_eq!(l.mirror_bytes, 32 + u64::from(w * h) * 12);
            assert!(l.mirror_bytes <= recovery);
            assert_eq!(l.buffers()[0].2, recovery + u64::from(HOLE_CAP) * 16);
        }
    }
}

#[test]
fn growth_reuses_padding_and_avoids_a_square_when_rotated() {
    let old = layout(1600, 900);
    let native = layout(2463, 1388);
    let grown = old.replacement(native, &device(), None).unwrap().unwrap();
    assert!(grown.fits(native));
    assert!(grown.width - native.width < 128 && grown.height - native.height < 128);
    for (w, h) in [(2463, 1388), (2464, 1388), (2463, 1389), (2304, 1296)] {
        assert!(grown
            .replacement(layout(w, h), &device(), Some(0))
            .unwrap()
            .is_none());
    }
    let portrait = layout(1388, 2463);
    let rotated = grown
        .replacement(portrait, &device(), None)
        .unwrap()
        .unwrap();
    assert!(rotated.fits(portrait));
    assert!(rotated.width - portrait.width < 128);
    assert_eq!(rotated.bytes(), grown.bytes());
    let narrow = layout(1, 16384);
    let thin = rotated
        .replacement(narrow, &device(), None)
        .unwrap()
        .unwrap();
    assert_eq!((thin.width, thin.height), (1, 16384));
}

#[test]
fn tight_budget_can_fit_exact_size_and_never_forces_a_shrink() {
    let current = layout(1600, 900);
    let next = layout(2463, 1388);
    let full = layout(3840, 2160);
    let cost = next.bytes();
    assert_eq!(
        cost,
        86 * 2463 * 1388 + next.ray_offset + next.ray_bytes + next.pyramid_bytes
    );
    let err = current
        .replacement(next, &device(), Some(cost - 1))
        .unwrap_err();
    assert!(err.to_string().contains("2463x1388"));
    // No credit for the current targets until every new allocation succeeds.
    let exact = current
        .replacement(next, &device(), Some(cost))
        .unwrap()
        .unwrap();
    assert_eq!((exact.width, exact.height), (2463, 1388));
    let mut tight = device();
    tight.max_storage_buffer_range = next.ray_bytes as u32;
    let unpadded = current.replacement(next, &tight, None).unwrap().unwrap();
    assert_eq!((unpadded.width, unpadded.height), (2463, 1388));
    assert!(full
        .replacement(current, &device(), Some(0))
        .unwrap()
        .is_none());
    assert!(full
        .replacement(current, &device(), None)
        .unwrap()
        .is_some());
    assert!(layout(640, 480)
        .replacement(layout(16, 16), &device(), None)
        .unwrap()
        .is_none());
}

#[test]
fn incremental_growth_handles_width_and_height_configured_separately() {
    let old = layout(2463, 1388);
    let next = layout(2560, 1353);
    let room = 320 << 20;
    assert!(next.check_budget(Some(room)).is_err());
    let extended = old.extension(next, &device(), room).unwrap();
    assert!(extended.fits(old) && extended.fits(next));
    assert_eq!((extended.width, extended.height), (2560, 1388));
    assert!(old.extension(next, &device(), 0).is_none());
    assert!(old.extension(next, &device(), next.bytes()).is_none());
    assert!(old.extension(layout(1388, 2463), &device(), room).is_none());
    assert!(old.extension(old, &device(), room).is_none());
    assert_eq!(
        IMAGES[..4].iter().map(|i| i.0[0]).collect::<Vec<_>>(),
        [0, 6, 5, 7]
    );
}

#[test]
fn each_parity_has_exactly_one_view_of_each_target() {
    for parity in 0..=1 {
        let mut bindings = IMAGES.map(|(b, _, _)| b[parity]);
        bindings.sort_unstable();
        assert_eq!(
            bindings,
            [0, 5, 6, 7, 8, 11, 14, 17, 18, 22, 24, 27, 34, 36]
        );
        for (out, history) in [(0, 6), (5, 7), (17, 18)] {
            let slot =
                |s: usize, binding| IMAGES.iter().position(|(b, _, _)| b[s] == binding).unwrap();
            assert_eq!(slot(parity, out), slot(1 - parity, history));
            assert_ne!(slot(parity, out), slot(parity, history));
        }
    }
}
