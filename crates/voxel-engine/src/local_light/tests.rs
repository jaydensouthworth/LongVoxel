use super::{edit::LightUpdate, *};

#[test]
fn bounds_cull_distant_lights_and_keep_centimetres_after_rebasing() {
    let make = |x| PointLight {
        position: [x, 0., 0.],
        color: [1., 0.5, 0.],
        intensity: 6.,
        radius_m: 2.,
    };
    let tree = LightTree::build(&[make(-204800.03125), make(204800.03125)]).unwrap();
    let mut buffer = vec![0; 3 * size_of::<GpuLightNode>()];
    tree.write([204800., 0., 0.], &mut buffer);
    let nodes: &[GpuLightNode] = bytemuck::cast_slice(&buffer);
    assert_eq!(nodes[0].b[3].to_bits(), 3);
    assert!(nodes.iter().any(|n| n.a[0] == 0.03125 && n.b[1] == 3.));
    assert!(tree.reaches([204799., -1., -1.], [204801., 1., 1.]));
    assert!(!tree.reaches([-100.; 3], [100.; 3]));
}

// Walk packed GPU nodes using the shader's skip indices. Compare the
// radiance and spheres reaching each receiver independent of summation order.
fn hits(tree: &LightTree, origin: [f64; 3], point: [f64; 3]) -> Vec<[u32; 7]> {
    let mut bytes = vec![0; tree.len() * size_of::<GpuLightNode>()];
    tree.write(origin, &mut bytes);
    let mut entries = Vec::new();
    let mut i = 0;
    let p: [f32; 3] = std::array::from_fn(|k| (point[k] - origin[k]) as f32);
    while i < tree.len() {
        let size = size_of::<GpuLightNode>();
        let n = bytemuck::pod_read_unaligned::<GpuLightNode>(&bytes[i * size..(i + 1) * size]);
        i += 1;
        if n.a[3] == 0. {
            if (0..3).any(|k| p[k] < n.a[k] || p[k] > n.b[k]) {
                let end = n.b[3].to_bits() as usize;
                assert!(end >= i && end <= tree.len());
                i = end;
            }
        } else if (0..3).map(|k| (p[k] - n.a[k]).powi(2)).sum::<f32>() < n.a[3].powi(2) {
            entries
                .push([n.a[0], n.a[1], n.a[2], n.a[3], n.b[0], n.b[1], n.b[2]].map(f32::to_bits));
        }
    }
    entries.sort();
    entries
}

#[test]
fn localized_updates_match_fresh_cpu_and_shader_traversals() -> Result<()> {
    let origin = [200_000.125, 3., -200_000.25];
    let light = |i: usize| PointLight {
        position: [
            origin[0] + (i % 8) as f64 * 0.5,
            origin[1],
            origin[2] + (i / 8) as f64 * 3.,
        ],
        radius_m: 2.25,
        color: [0.5, 0.25, 1.],
        intensity: (i % 7 + 1) as f32,
    };
    let mut rows: Vec<_> = (0..40).map(light).collect();
    let mut tree = LightTree::build(&rows)?;
    let far = [-200_000.0625, 3., 700_000.125];
    let mut receivers: Vec<_> = rows.iter().map(|l| l.position).collect();
    receivers.extend([
        far,
        [far[0] + 90., far[1], far[2]],
        [0.; 3],
        [origin[0] + 20., origin[1], origin[2]],
    ]);
    let update = |tree: &mut LightTree, rows: &[PointLight], bulk: bool| -> Result<()> {
        let change = tree.prepare(rows)?;
        assert_eq!(matches!(change, LightUpdate::Rebuild(_)), bulk);
        let count = change.node_count();
        tree.apply(change);
        let reference = LightTree::build(rows)?;
        assert_eq!(tree.authored, rows);
        assert_eq!(count, reference.len());
        assert_eq!(tree.len(), count);
        for &p in &receivers {
            let origin = if p[0] < 0. { far } else { origin };
            assert_eq!(hits(tree, origin, p), hits(&reference, origin, p));
            let hi = p.map(|x| x + 0.125);
            assert_eq!(tree.reaches(p, hi), reference.reaches(p, hi));
        }
        for (at, node) in tree.nodes.iter().enumerate() {
            if let Node::Branch { span, .. } = node {
                let left = tree.nodes[at + 1];
                let right = tree.nodes[at + 1 + left.span()];
                let joined = Node::parent(left, right);
                assert_eq!(node.bounds(), joined.bounds());
                assert_eq!(*span as usize, joined.span());
            }
        }
        Ok(())
    };
    rows.insert(0, light(17));
    update(&mut tree, &rows, false)?;
    rows.remove(18); // equivalent duplicates can occupy different leaves
    update(&mut tree, &rows, false)?;
    rows[7].position = far;
    update(&mut tree, &rows, false)?;
    rows[7].radius_m = 128.;
    update(&mut tree, &rows, false)?;
    rows[7].color = [0.; 3];
    update(&mut tree, &rows, false)?;
    rows[7].color = [1., 0., 0.];
    rows[7].intensity = 32.;
    update(&mut tree, &rows, false)?;
    rows[7].intensity = 0.;
    update(&mut tree, &rows, false)?;
    rows[7] = light(9);
    update(&mut tree, &rows, false)?;
    rows.swap(2, 20);
    update(&mut tree, &rows, true)?;
    // A renderer can decline a prepared change at its storage-buffer limit.
    let mut larger = rows.clone();
    larger.push(light(0));
    let pending = tree.prepare(&larger)?;
    assert_eq!(pending.node_count(), tree.len() + 2);
    drop(pending);
    assert_eq!(tree.authored, rows);
    let mut bad = rows.clone();
    bad[8].color[1] = f32::NAN;
    assert!(tree.prepare(&bad).is_err());
    update(&mut tree, &rows, false)?;
    while !rows.is_empty() {
        rows.remove(rows.len() / 2);
        update(&mut tree, &rows, false)?;
    }
    rows.push(light(2));
    update(&mut tree, &rows, false)
}

#[test]
fn consecutive_additions_keep_a_bounded_traversal_depth() -> Result<()> {
    let mut tree = LightTree::default();
    let mut lights = Vec::new();
    for i in 0..2048 {
        lights.push(PointLight {
            position: [i as f64, 0., 0.],
            color: [1.; 3],
            intensity: 1.,
            radius_m: 3.,
        });
        tree.apply(tree.prepare(&lights)?);
    }
    let mut ends = Vec::new();
    let mut depth = 0;
    for (i, node) in tree.nodes.iter().enumerate() {
        while ends.last() == Some(&i) {
            ends.pop();
        }
        if let Node::Branch { span, .. } = node {
            ends.push(i + *span as usize);
            depth = depth.max(ends.len());
        }
    }
    assert!(depth <= 24, "tree depth {depth}");
    Ok(())
}

#[test]
fn slots_missing_edits_match_a_fresh_upload_after_rebasing_and_resizing() -> Result<()> {
    let light = |i: usize| PointLight {
        position: [i as f64, 15., -400_000. + i as f64],
        color: [0.8, 0.2, 0.5],
        intensity: 5.,
        radius_m: 8.,
    };
    let mut lights: Vec<_> = (0..300).map(light).collect();
    let mut tree = LightTree::build(&lights)?;
    let mut pending: [LightWrites; 2] = Default::default();
    let mut slots = [(); 2].map(|_| vec![0; 1000 * size_of::<GpuLightNode>()]);
    let mut origins = [[0.; 3]; 2];
    for dst in &mut slots {
        tree.write(origins[0], dst);
    }
    for i in 0..520 {
        // Multiple changes (including a rebuild) can arrive before a slot is available.
        let at = (i * 719) % lights.len();
        match i % 8 {
            0 => lights.insert(at, light(i + 1000)),
            1 => lights[at].position[1] += 400_000.,
            2 => lights[at].intensity += 2.,
            3 => {
                lights.remove(at);
            }
            4 => lights[at].radius_m *= 1.25,
            5 => lights[at].color = [0.; 3],
            6 if i % 32 == 6 => lights.swap(at, 2),
            _ => lights[at].color = [0.1, 1., 0.],
        }
        let writes = tree.apply(tree.prepare(&lights)?);
        for updates in &mut pending {
            updates.merge(&writes);
        }
        let slot = i % 2;
        if slot == 0 && i < 350 {
            continue;
        }
        if i % 197 == 0 {
            origins[slot][0] += 100_000.;
            pending[slot].mark_suffix(0);
        }
        pending[slot].upload(&tree, origins[slot], &mut slots[slot]);
        let mut expected = vec![0; tree.len() * size_of::<GpuLightNode>()];
        tree.write(origins[slot], &mut expected);
        assert_eq!(
            &slots[slot][..expected.len()],
            expected,
            "frame {i}, slot {slot}"
        );
        assert!(pending[slot].is_empty());
    }
    Ok(())
}
