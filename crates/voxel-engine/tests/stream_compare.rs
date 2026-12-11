use voxel_engine::world::{compare_trees, GpuNode, META_HOMOG, RES_EXACT};

#[test]
fn retained_solid_matches_at_any_depth_only_when_every_cell_agrees() {
    let water = |res| GpuNode {
        mask: [u32::MAX; 2],
        base: 6,
        meta: META_HOMOG | (u32::from(res) << 26) | (2 << 24),
    };
    let inner = |base| GpuNode {
        mask: [u32::MAX; 2],
        base,
        meta: 2 << 24,
    };
    let mut tree = vec![water(RES_EXACT); 129];
    tree[0] = inner(1);
    tree[64] = inner(65);
    tree[128] = water(1);
    let fresh = [water(2)];
    let agrees = |tree: &[GpuNode]| {
        compare_trees(tree, 0, None, &fresh, 0, None, 1024, &mut |_, _| false).is_ok()
    };
    assert!(agrees(&tree));

    tree[128] = water(3);
    assert!(!agrees(&tree), "a coarser sample");
    tree[128] = water(1);
    tree[128].base = 5;
    assert!(!agrees(&tree), "a different material");
    tree[128] = water(1);
    tree[64].mask[1] = u32::MAX >> 1;
    assert!(!agrees(&tree), "a missing cell");
}
