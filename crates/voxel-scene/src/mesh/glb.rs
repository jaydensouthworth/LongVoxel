//! The supported interchange format is self-contained binary glTF 2.0.
//! Validate each typed stream before using the gltf crate's view readers.
use super::{
    pose::{Channel, Clip, Local},
    Asset, Binding, MAX_BYTES,
};
use anyhow::{bail, ensure, Context, Result};
use glam::{Affine3A, Mat4, Quat, Vec3, Vec4};
use gltf::{
    accessor::{DataType as Type, Dimensions as Dim},
    animation::{util::ReadOutputs, Interpolation, Property},
    mesh::{Mode, Semantic},
    scene::Transform,
    Accessor, Document, Node, Primitive,
};
use std::collections::{BTreeMap, BTreeSet};
use voxel_engine::mesh::{Geometry, Vertex};

// Also limit expanded data. Nodes and samplers can reference a stream many times.
const MAX_VERTICES: usize = 2_000_000;
const MAX_INDICES: usize = 6_000_000;
const MAX_SAMPLES: usize = 2_000_000;

fn document(bytes: &[u8]) -> Result<(Document, Vec<u8>)> {
    ensure!(
        bytes.len() >= 12
            && bytes.len() <= MAX_BYTES
            && &bytes[..4] == b"glTF"
            && u32::from_le_bytes(bytes[8..12].try_into()?) as usize == bytes.len(),
        "invalid binary glTF header or length"
    );
    // The library validator indexes POSITION before validating its index
    // and only checks a channel's sampler. Guard those references first.
    let file = gltf::Gltf::from_slice_without_validation(bytes)?;
    let json = file.document.into_json();
    ensure!(json.asset.version == "2.0", "expected glTF 2.0");
    ensure!(json.nodes.len() <= 65536, "too many GLB nodes");
    for mesh in &json.meshes {
        for p in &mesh.primitives {
            ensure!(
                p.attributes
                    .values()
                    .all(|i| i.value() < json.accessors.len()),
                "invalid vertex attribute index"
            );
        }
    }
    for anim in &json.animations {
        for ch in &anim.channels {
            ensure!(
                ch.target.node.value() < json.nodes.len()
                    && matches!(ch.target.path, gltf::json::validation::Checked::Valid(_)),
                "invalid animation target"
            );
        }
    }
    let doc = Document::from_json(json)?;
    ensure!(
        doc.extensions_required().next().is_none(),
        "required glTF extensions are unsupported"
    );
    let mut blob = file.blob.context("GLB needs embedded geometry")?;
    ensure!(
        doc.buffers().len() == 1 && doc.images().len() == 0,
        "expected a single embedded buffer and no images"
    );
    let buffer = doc.buffers().next().context("missing GLB buffer")?;
    ensure!(
        matches!(buffer.source(), gltf::buffer::Source::Bin)
            && buffer.length() <= blob.len()
            && blob.len() - buffer.length() <= 3,
        "invalid embedded buffer or external URI"
    );
    blob.truncate(buffer.length());
    for view in doc.views() {
        ensure!(
            view.offset()
                .checked_add(view.length())
                .is_some_and(|end| end <= blob.len()),
            "buffer view {} exceeds embedded data",
            view.index()
        );
    }
    for a in doc.accessors() {
        ensure!(
            a.sparse().is_none(),
            "sparse glTF accessors are unsupported"
        );
        let view = a.view().context("missing GLB accessor view")?;
        let stride = view.stride().unwrap_or(a.size());
        let end = a
            .count()
            .checked_sub(1)
            .and_then(|i| i.checked_mul(stride))
            .and_then(|n| n.checked_add(a.offset()))
            .and_then(|n| n.checked_add(a.size()));
        ensure!(
            stride >= a.size() && end.is_some_and(|n| n <= view.length()),
            "accessor {} is empty or exceeds its buffer view",
            a.index()
        );
    }
    Ok((doc, blob))
}

fn affine(m: [[f32; 4]; 4]) -> Result<Affine3A> {
    let m = Mat4::from_cols_array_2d(&m);
    ensure!(
        m.is_finite() && m.row(3) == Vec4::W,
        "invalid affine transform"
    );
    Ok(Affine3A::from_mat4(m))
}

fn local(node: Node<'_>) -> Result<Local> {
    match node.transform() {
        Transform::Matrix { matrix } => Ok(Local::Matrix(affine(matrix)?)),
        Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => {
            let (translation, scale) = (Vec3::from(translation), Vec3::from(scale));
            let rotation = Quat::from_array(rotation);
            ensure!(
                translation.is_finite() && scale.is_finite() && rotation.is_normalized(),
                "invalid transform for node {}",
                node.index()
            );
            Ok(Local::Trs {
                translation,
                scale,
                rotation: rotation.normalize(),
            })
        }
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Asset> {
    let (doc, blob) = document(bytes)?;
    let scene = doc
        .default_scene()
        .or_else(|| doc.scenes().next())
        .context("no GLB scene")?;
    let mut asset = Asset {
        geometry: Geometry::default(),
        rest: doc.nodes().map(local).collect::<Result<_>>()?,
        node_names: doc
            .nodes()
            .map(|node| node.name().map(Box::<str>::from))
            .collect(),
        order: Vec::new(),
        bindings: Vec::new(),
        clips: BTreeMap::new(),
    };
    let mut active = vec![false; asset.rest.len()];
    let mut pending: Vec<_> = scene.nodes().map(|n| (n, None)).collect();
    while let Some((node, parent)) = pending.pop() {
        let i = node.index();
        ensure!(!active[i], "cycle or shared child at node {i}");
        active[i] = true;
        asset.order.push((i, parent));
        pending.extend(node.children().map(|n| (n, Some(i))));
        if let Some(mesh) = node.mesh() {
            let first = asset.bindings.len();
            let is_skin = node.skin().is_some();
            bind_node(&node, &blob, &mut asset.bindings)?;
            let last = asset.bindings.len();
            for p in mesh.primitives() {
                let index = p.index();
                append(p, &blob, &mut asset.geometry, first..last, is_skin)
                    .with_context(|| format!("mesh {} primitive {index}", mesh.index()))?;
            }
        }
    }
    ensure!(
        asset.bindings.iter().all(|b| active[b.node]),
        "joint outside the selected scene"
    );
    asset.geometry.joints = asset.bindings.len();
    asset.geometry.validate()?;
    for v in &asset.geometry.vertices {
        for (&j, &w) in v.joints.iter().zip(&v.weights) {
            if w > 0. {
                let b = &mut asset.bindings[j as usize];
                b.low = b.low.min(v.position.into());
                b.high = b.high.max(v.position.into());
            }
        }
    }
    animations(&doc, &blob, &mut asset)?;
    Ok(asset)
}

fn bind_node(node: &Node<'_>, blob: &[u8], out: &mut Vec<Binding>) -> Result<()> {
    let binding = |node, inverse_bind| Binding {
        node,
        inverse_bind,
        low: Vec3::splat(f32::INFINITY),
        high: Vec3::splat(f32::NEG_INFINITY),
    };
    if let Some(skin) = node.skin() {
        let count = skin.joints().len();
        ensure!(count > 0 && out.len() + count <= 65536, "invalid skin size");
        let mut matrices = if let Some(a) = skin.inverse_bind_matrices() {
            require(&a, Dim::Mat4, &[Type::F32], false)?;
            ensure!(a.count() >= count, "missing inverse bind matrices");
            Some(
                skin.reader(|_| Some(blob))
                    .read_inverse_bind_matrices()
                    .context("invalid inverse bind matrices")?,
            )
        } else {
            None
        };
        let mut seen = BTreeSet::new();
        for joint in skin.joints() {
            ensure!(seen.insert(joint.index()), "duplicate skin joint");
            let m = match &mut matrices {
                Some(ms) => affine(ms.next().context("missing inverse bind matrix")?)?,
                None => Affine3A::IDENTITY,
            };
            out.push(binding(joint.index(), m));
        }
    } else {
        ensure!(out.len() < 65536, "too many mesh transforms");
        out.push(binding(node.index(), Affine3A::IDENTITY));
    }
    Ok(())
}

fn require(a: &Accessor<'_>, dim: Dim, types: &[Type], normalized_int: bool) -> Result<()> {
    ensure!(
        a.dimensions() == dim
            && types.contains(&a.data_type())
            && a.normalized() == (normalized_int && a.data_type() != Type::F32),
        "invalid type or normalization for accessor {}",
        a.index()
    );
    Ok(())
}

fn append(
    p: Primitive<'_>,
    blob: &[u8],
    geometry: &mut Geometry,
    bindings: std::ops::Range<usize>,
    skin: bool,
) -> Result<()> {
    ensure!(
        p.mode() == Mode::Triangles && p.morph_targets().next().is_none(),
        "expected triangles without morph targets"
    );
    let mat = p.material();
    let base = mat.pbr_metallic_roughness();
    ensure!(
        mat.alpha_mode() == gltf::material::AlphaMode::Opaque
            && base.base_color_texture().is_none(),
        "expected an opaque material with a base colour"
    );
    let tint = Vec4::from(base.base_color_factor()).truncate();
    let pos = p
        .get(&Semantic::Positions)
        .context("missing vertex positions")?;
    require(&pos, Dim::Vec3, &[Type::F32], false)?;
    let count = pos.count();
    ensure!(
        geometry.vertices.len() + count <= MAX_VERTICES,
        "mesh vertex budget exceeded"
    );
    let reader = p.reader(|_| Some(blob));
    let positions = reader
        .read_positions()
        .context("invalid vertex positions")?;
    let mut colours = if let Some(c) = p.get(&Semantic::Colors(0)) {
        ensure!(
            matches!(c.dimensions(), Dim::Vec3 | Dim::Vec4) && c.count() == count,
            "invalid vertex colour count or dimensions"
        );
        require(&c, c.dimensions(), &[Type::F32, Type::U8, Type::U16], true)?;
        Some(
            reader
                .read_colors(0)
                .context("invalid vertex colours")?
                .into_rgba_f32(),
        )
    } else {
        None
    };
    for (kind, _) in p.attributes() {
        if let Semantic::Joints(n) | Semantic::Weights(n) = kind {
            ensure!(
                skin && n == 0,
                "expected one joint and weight set for a skinned node"
            );
        }
    }
    let mut skin_data = if skin {
        let j = p.get(&Semantic::Joints(0)).context("missing skin joints")?;
        let w = p
            .get(&Semantic::Weights(0))
            .context("missing skin weights")?;
        require(&j, Dim::Vec4, &[Type::U8, Type::U16], false)?;
        require(&w, Dim::Vec4, &[Type::F32, Type::U8, Type::U16], true)?;
        ensure!(
            j.count() == count && w.count() == count,
            "invalid skin attribute count"
        );
        Some((
            reader
                .read_joints(0)
                .context("invalid joint data")?
                .into_u16(),
            reader
                .read_weights(0)
                .context("invalid skin weights")?
                .into_f32(),
        ))
    } else {
        None
    };
    let offset = geometry.vertices.len() as u32;
    geometry.vertices.reserve(count);
    for position in positions {
        let colour = match &mut colours {
            Some(stream) => Vec4::from(stream.next().context("missing vertex colour")?).truncate(),
            None => Vec3::ONE,
        };
        let (mut joints, mut weights) = match &mut skin_data {
            Some((js, ws)) => (
                js.next().context("missing vertex joints")?,
                ws.next().context("missing vertex weights")?,
            ),
            None => ([0; 4], [1., 0., 0., 0.]),
        };
        let total = weights.iter().sum::<f32>();
        ensure!(
            total.is_finite() && total > 0. && weights.iter().all(|&x| x >= 0.),
            "invalid skin weights"
        );
        for i in 0..4 {
            let j = bindings.start + joints[i] as usize;
            ensure!(j < bindings.end, "vertex references invalid joint");
            joints[i] = j as u16;
            weights[i] /= total;
        }
        geometry.vertices.push(Vertex {
            position,
            albedo: (colour * tint).to_array(),
            joints,
            weights,
        });
    }
    ensure!(
        geometry.vertices.len() == offset as usize + count,
        "truncated mesh vertices"
    );
    let indices = p.indices();
    let n = indices.as_ref().map_or(count, |a| a.count());
    ensure!(
        n.is_multiple_of(3) && geometry.indices.len() + n <= MAX_INDICES,
        "invalid or excessive triangle count"
    );
    if let Some(indices) = indices {
        require(
            &indices,
            Dim::Scalar,
            &[Type::U8, Type::U16, Type::U32],
            false,
        )?;
        let stream = reader
            .read_indices()
            .context("invalid index data")?
            .into_u32();
        geometry.indices.reserve(n);
        for i in stream {
            ensure!((i as usize) < count, "triangle index outside primitive");
            geometry.indices.push(offset + i);
        }
    } else {
        geometry.indices.extend(offset..offset + count as u32);
    }
    Ok(())
}

fn animations(doc: &Document, blob: &[u8], asset: &mut Asset) -> Result<()> {
    let mut budget = MAX_SAMPLES;
    for animation in doc.animations() {
        let name = animation
            .name()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("clip{}", animation.index()));
        let mut clip = Clip {
            seconds: 0.,
            channels: vec![],
            events: Default::default(),
        };
        let mut seen = BTreeSet::new();
        for ch in animation.channels() {
            let node = ch.target().node().index();
            let property = ch.target().property();
            let interpolation = ch.sampler().interpolation();
            let input = ch.sampler().input();
            let output = ch.sampler().output();
            ensure!(
                matches!(asset.rest[node], Local::Trs { .. }),
                "clip {name:?} targets a matrix node"
            );
            ensure!(
                seen.insert((node, property as u32)),
                "duplicate target in clip {name:?}"
            );
            budget = budget
                .checked_sub(output.count())
                .context("animation sample budget exceeded")?;
            require(&input, Dim::Scalar, &[Type::F32], false)?;
            match property {
                Property::Translation | Property::Scale => {
                    require(&output, Dim::Vec3, &[Type::F32], false)?
                }
                Property::Rotation => require(
                    &output,
                    Dim::Vec4,
                    &[Type::I8, Type::U8, Type::U16, Type::I16, Type::F32],
                    true,
                )?,
                Property::MorphTargetWeights => bail!("morph target animation is unsupported"),
            }
            let cubic = interpolation == Interpolation::CubicSpline;
            let width = if cubic { 3 } else { 1 };
            ensure!(
                input.count() * width == output.count() && (!cubic || input.count() >= 2),
                "invalid keyframe count in clip {name:?}"
            );
            let reader = ch.reader(|_| Some(blob));
            let times: Vec<_> = reader
                .read_inputs()
                .context("missing clip times")?
                .collect();
            ensure!(
                times.len() == input.count()
                    && times.iter().all(|t| t.is_finite() && *t >= 0.)
                    && times.windows(2).all(|w| w[0] < w[1]),
                "invalid times in clip {name:?}"
            );
            let mut values: Vec<Vec4> =
                match reader.read_outputs().context("missing clip samples")? {
                    ReadOutputs::Translations(t) => t.map(|v| Vec3::from(v).extend(0.)).collect(),
                    ReadOutputs::Scales(s) => s.map(|v| Vec3::from(v).extend(0.)).collect(),
                    ReadOutputs::Rotations(r) => r.into_f32().map(Vec4::from).collect(),
                    ReadOutputs::MorphTargetWeights(_) => {
                        bail!("morph target animation is unsupported")
                    }
                };
            ensure!(
                values.len() == output.count() && values.iter().all(|v| v.is_finite()),
                "invalid clip sample"
            );
            if property == Property::Rotation {
                for value in values.iter_mut().skip(usize::from(cubic)).step_by(width) {
                    *value = value.try_normalize().context("zero clip quaternion")?;
                }
            }
            clip.seconds = clip
                .seconds
                .max(f64::from(*times.last().context("empty clip")?));
            clip.channels.push(Channel {
                node,
                property,
                interpolation,
                times,
                values,
            });
        }
        ensure!(!clip.channels.is_empty(), "empty clip {name:?}");
        // Root extraction can seek to just the chosen node and its
        // ancestors. Preserve file order within a node.
        clip.channels.sort_by_key(|channel| channel.node);
        ensure!(
            asset.clips.insert(name.clone(), clip).is_none(),
            "duplicate clip {name:?}"
        );
    }
    Ok(())
}
