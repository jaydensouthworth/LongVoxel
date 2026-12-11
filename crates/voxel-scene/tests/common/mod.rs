use voxel_engine::world::{META_HOMOG, META_LEAF};
use voxel_scene::Built;

// Fetch the material actually packed for this root, including coarse leaves.
pub fn material(built: &Built, tree: usize, metres: [f64; 3]) -> Option<u8> {
    let tree = &built.trees[tree];
    let mut size = 4i64.pow(tree.depth);
    let mut local =
        [0, 1, 2].map(|a| (metres[a] * tree.units_per_m + tree.offset[a]).floor() as i64);
    if local.iter().any(|&v| v < 0 || v >= size) {
        return None;
    }
    let mut index = tree.root as usize;
    loop {
        let node = built.world.nodes[index];
        let mask = u64::from(node.mask[0]) | (u64::from(node.mask[1]) << 32);
        size /= 4;
        let [x, y, z] = local.map(|v| v / size);
        let bit = 1u64 << (x + 4 * y + 16 * z);
        if mask & bit == 0 {
            return None;
        }
        if node.meta & META_HOMOG != 0 {
            return Some(node.base as u8);
        }
        let slot = (node.base + (mask & (bit - 1)).count_ones()) as usize;
        if node.meta & META_LEAF != 0 {
            if node.has_direct_material() {
                return Some(node.base as u8);
            }
            return Some((built.world.materials_packed[slot / 4] >> (8 * (slot % 4))) as u8);
        }
        index = slot;
        local = local.map(|v| v % size);
    }
}
