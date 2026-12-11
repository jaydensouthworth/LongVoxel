//! Validate a streamed tree against a fresh build at the same location.

use super::{homog_res, GpuNode, PrefabTable, META_HOMOG, META_LEAF, RES_EXACT};

/// The finest cell size anything in the subtree of node `idx` (of `size`)
/// was sampled at; -1 if it holds what no closer look at one block of
/// `mat` could have missed: a prefab link, or a block its source called
/// solid something else.
fn finest_sampled(t: &[GpuNode], prefabs: Option<&PrefabTable>, idx: u32, size: i64, mat: u32) -> i64 {
    let n = &t[idx as usize];
    if prefabs.is_some_and(|p| p.is_link(n)) {
        return -1;
    }
    if n.meta & META_LEAF != 0 {
        return size / 4;
    }
    if n.meta & META_HOMOG != 0 {
        let r = homog_res(n.meta);
        return if r != RES_EXACT {
            4i64.pow(r as u32)
        } else if n.base == mat {
            i64::MAX
        } else {
            -1
        };
    }
    let m = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
    (0..m.count_ones())
        .map(|i| finest_sampled(t, prefabs, n.base + i, size / 4, mat))
        .min()
        .unwrap_or(i64::MAX)
}

/// Every descendant of a retained subdivision must cover its full volume
/// with the reference material at least as finely as the collapsed block.
fn same_solid(
    tree: &[GpuNode],
    prefabs: Option<&PrefabTable>,
    index: u32,
    reference: &GpuNode,
) -> bool {
    let node = &tree[index as usize];
    if node.mask != [u32::MAX; 2] || prefabs.is_some_and(|p| p.is_link(node)) {
        return false;
    }
    if node.meta & META_HOMOG != 0 {
        let known = homog_res(node.meta);
        let wanted = homog_res(reference.meta);
        return node.base == reference.base
            && node.meta & 0x0300_0000 == reference.meta & 0x0300_0000
            && (known == RES_EXACT || (wanted != RES_EXACT && known <= wanted));
    }
    node.meta & META_LEAF == 0
        && (0..64).all(|child| same_solid(tree, prefabs, node.base + child, reference))
}

/// Compare a streamed tree `a` with a freshly built one `b`, node for node:
/// kind everywhere; colour, class, sampled resolution and material of every
/// block (a leaf's material bytes are summarised by its average colour).
///
/// `b` may hold children `a` lacks only where `padding(origin, size)` says
/// so (blocks the streamer rightly dropped because they are empty at a
/// finer resolution); `a` may never hold anything `b` lacks. Returns
/// (nodes compared, padding blocks skipped) or the first real difference.
#[allow(clippy::too_many_arguments)]
pub fn compare_trees(
    a: &[GpuNode],
    a_root: u32,
    a_prefabs: Option<&PrefabTable>,
    b: &[GpuNode],
    b_root: u32,
    b_prefabs: Option<&PrefabTable>,
    root_size: i64,
    padding: &mut dyn FnMut([i64; 3], i64) -> bool,
) -> Result<(u64, u64), String> {
    let mut stack = vec![(a_root, b_root, [0i64; 3], root_size)];
    let (mut count, mut skipped) = (0u64, 0u64);
    while let Some((ia, ib, origin, size)) = stack.pop() {
        let (na, nb) = (&a[ia as usize], &b[ib as usize]);
        count += 1;
        let at = || format!("at {origin:?} size {size}");
        // links to prefab blocks: the same block of the same prefab?
        let la = a_prefabs.filter(|t| t.is_link(na)).map(|t| na.base - t.nodes.start);
        let lb = b_prefabs.filter(|t| t.is_link(nb)).map(|t| nb.base - t.nodes.start);
        if la.is_some() || lb.is_some() {
            if la != lb || na.mask != nb.mask || na.meta != nb.meta {
                return Err(format!("prefab link differs {}: {la:?} vs {lb:?}", at()));
            }
            continue;
        }
        // `a` holds as one block of one kind what `b` has structure in,
        // and knows it at a resolution no coarser than anything `b`
        // sampled there. A coarse cell stands for whatever reaches into
        // it - a metre of lake with the bed just under it is lakebed at
        // one metre and water at 25 cm - and `a`, which has seen the
        // block from nearer, is the better informed.
        if na.meta & META_HOMOG != 0
            && nb.meta & META_HOMOG == 0
            && (na.meta ^ nb.meta) & 0x0300_0000 == 0
        {
            let ra = homog_res(na.meta);
            let known = if ra == RES_EXACT { 0 } else { 4i64.pow(ra as u32) };
            if finest_sampled(b, b_prefabs, ib, size, na.base) >= known {
                continue;
            }
        }
        // A fresh build can collapse a volume where the streamer retains
        // several levels built at earlier camera positions. Check the
        // actual material, coverage and sampling resolution all the way down.
        if na.meta & (META_LEAF | META_HOMOG) == 0
            && nb.meta & META_HOMOG != 0
            && same_solid(a, a_prefabs, ia, nb)
        {
            continue;
        }
        // an interior node's average colour summarises the subtree as it
        // was when the node was written; only its kind has to agree
        let inner = na.meta & (META_LEAF | META_HOMOG) == 0;
        let care = if inner {
            META_LEAF | META_HOMOG
        } else if na.meta & nb.meta & META_HOMOG != 0 && {
            let (ra, rb) = (homog_res(na.meta), homog_res(nb.meta));
            ra == RES_EXACT || (rb != RES_EXACT && ra <= rb)
        } {
            // Both hold the block to be one material; `a` knows it at a
            // finer resolution than `b` sampled it at (it was merged from
            // finer blocks, or its source called the region solid, when
            // the camera was nearer). The same block, and `a` the better
            // informed: kind and class have to agree.
            0xC300_0000
        } else if na.meta & META_HOMOG != 0 {
            0xFF00_0000 // kind, resolution, class; colour checked below
        } else {
            u32::MAX
        };
        let colour_off = (0..3).any(|c| {
            ((na.meta >> (c * 8)) & 0xFF).abs_diff((nb.meta >> (c * 8)) & 0xFF) > 1
        });
        if (na.meta ^ nb.meta) & care != 0 || (!inner && colour_off) {
            let kids = |t: &[GpuNode], n: &GpuNode| -> String {
                if n.meta & (META_LEAF | META_HOMOG) != 0 {
                    return format!("base {}", n.base);
                }
                let m = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
                (0..m.count_ones())
                    .map(|i| {
                        let c = &t[(n.base + i) as usize];
                        format!("{:08x}/{:x}", c.meta, c.mask[0] as u64 | ((c.mask[1] as u64) << 32))
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            return Err(format!(
                "meta differs {}: {:08x} vs {:08x}; masks {:016x} vs {:016x}; streamed [{}] fresh [{}]",
                at(), na.meta, nb.meta,
                na.mask[0] as u64 | ((na.mask[1] as u64) << 32),
                nb.mask[0] as u64 | ((nb.mask[1] as u64) << 32),
                kids(a, na), kids(b, nb)
            ));
        }
        let ma = na.mask[0] as u64 | ((na.mask[1] as u64) << 32);
        let mb = nb.mask[0] as u64 | ((nb.mask[1] as u64) << 32);
        if !inner {
            if ma != mb {
                return Err(format!("block mask differs {}: {ma:016x} vs {mb:016x}", at()));
            }
            if na.meta & META_HOMOG != 0 && na.base != nb.base {
                return Err(format!("material differs {}", at()));
            }
            continue;
        }
        if ma & !mb != 0 {
            return Err(format!("streamed tree has children the fresh one lacks {}: {ma:016x} vs {mb:016x}", at()));
        }
        let cell = size / 4;
        let (mut ra, mut rb) = (0u32, 0u32);
        for bit in 0..64i64 {
            let (in_a, in_b) = (ma >> bit & 1 == 1, mb >> bit & 1 == 1);
            let co = [
                origin[0] + (bit & 3) * cell,
                origin[1] + ((bit >> 2) & 3) * cell,
                origin[2] + ((bit >> 4) & 3) * cell,
            ];
            if in_a && in_b {
                stack.push((na.base + ra, nb.base + rb, co, cell));
            } else if in_b {
                if !padding(co, cell) {
                    return Err(format!("streamed tree lacks real content at {co:?} size {cell}"));
                }
                skipped += 1;
            }
            ra += in_a as u32;
            rb += in_b as u32;
        }
    }
    Ok((count, skipped))
}
