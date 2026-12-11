//! Wavefront polygon meshes in local, Y-up coordinates. Materials are bound by name.
use anyhow::{bail, ensure, Context, Result};
use glam::{DVec2, DVec3};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use voxel_engine::{material::MaterialRegistry, place::VoxelModel};

mod raster;

#[derive(Deserialize, Default)]
pub(super) enum Fill {
    #[default]
    Surface,
    Solid(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipe {
    #[serde(rename = "format")]
    _format: u32,
    #[serde(rename = "source")]
    _source: PathBuf,
    voxel_size: f64,
    materials: BTreeMap<String, String>,
    pivot: Option<[f64; 3]>,
    #[serde(default)]
    fill: Fill,
}

struct Triangle {
    points: [DVec3; 3],
    material: u8,
}

fn material(palette: &MaterialRegistry, name: &str) -> Result<u8> {
    let id = palette
        .id(name)
        .with_context(|| format!("unknown scene material {name:?}"))?;
    ensure!(id != 0, "the empty material cannot voxelize a mesh");
    Ok(id)
}

fn index(token: &str, len: usize) -> Result<usize> {
    let v: i64 = token
        .split('/')
        .next()
        .unwrap()
        .parse()
        .context("invalid OBJ face vertex")?;
    let i = if v > 0 { v - 1 } else { len as i64 + v };
    ensure!(
        v != 0 && (0..len as i64).contains(&i),
        "face vertex {v} outside the {len} declared vertices"
    );
    Ok(i as usize)
}

fn project(p: DVec3, axis: usize) -> DVec2 {
    DVec2::new(p[(axis + 1) % 3], p[(axis + 2) % 3])
}

// Ear clipping preserves concave polygon boundaries. The OBJ specification
// defines a face to be planar. Work relative to its first point for stability.
fn triangulate(points: &[DVec3], face: &[usize]) -> Result<Vec<[usize; 3]>> {
    ensure!(face.len() >= 3, "a face needs at least three vertices");
    let base = points[face[0]];
    let xyz: Vec<_> = face.iter().map(|&i| points[i] - base).collect();
    let mut normal = DVec3::ZERO;
    for i in 0..xyz.len() {
        normal += xyz[i].cross(xyz[(i + 1) % xyz.len()]);
    }
    let radius = xyz.iter().map(|p| p.length()).fold(0.0, f64::max);
    ensure!(
        radius.is_finite() && normal.length() > radius * radius * 1.0e-12,
        "degenerate face"
    );
    normal = normal.normalize();
    ensure!(
        xyz.iter().all(|p| normal.dot(*p).abs() <= radius * 1.0e-8),
        "non-planar face; triangulate the source"
    );
    if face.len() == 3 {
        return Ok(vec![[face[0], face[1], face[2]]]);
    }
    let axis = normal.abs().max_position();
    let xy: Vec<_> = xyz.iter().map(|&p| project(p, axis)).collect();
    let orient = |a: usize, b: usize, c: usize| {
        (xy[b] - xy[a]).perp_dot(xy[c] - xy[a]) * normal[axis].signum()
    };
    let eps = radius * radius * 1.0e-12;
    let mut ring: Vec<_> = (0..face.len()).collect();
    let mut tris = Vec::with_capacity(face.len() - 2);
    while ring.len() > 3 {
        let n = ring.len();
        let mut clipped = false;
        for i in 0..n {
            let (a, b, c) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            if orient(a, b, c) <= eps {
                continue;
            }
            if ring.iter().any(|&p| {
                p != a
                    && p != b
                    && p != c
                    && orient(a, b, p) >= -eps
                    && orient(b, c, p) >= -eps
                    && orient(c, a, p) >= -eps
            }) {
                continue;
            }
            tris.push([face[a], face[b], face[c]]);
            ring.remove(i);
            clipped = true;
            break;
        }
        ensure!(clipped, "face is degenerate or self-intersecting");
    }
    ensure!(
        orient(ring[0], ring[1], ring[2]) > eps,
        "degenerate last triangle"
    );
    tris.push([face[ring[0]], face[ring[1]], face[ring[2]]]);
    Ok(tris)
}

fn mtl_names(path: &Path, names: &mut HashSet<String>) -> Result<()> {
    let lines = BufReader::new(
        File::open(path).with_context(|| format!("opening material library {}", path.display()))?,
    )
    .lines();
    for line in lines {
        let line = line?;
        let line = line.split('#').next().unwrap().trim();
        if let Some((word, args)) = line.split_once(char::is_whitespace) {
            if word == "newmtl" {
                names.insert(args.trim().to_owned());
            }
        }
    }
    Ok(())
}

// A material library may contain spaces. Prefer the complete filename when
// it exists, as both the importer and dependency scanner must agree on it.
fn add_libraries(path: &Path, args: &str, libraries: &mut Vec<PathBuf>) {
    let dir = path.parent().unwrap_or(Path::new(""));
    let single = dir.join(args.trim());
    if single.is_file() {
        libraries.push(single);
    } else {
        libraries.extend(args.split_whitespace().map(|f| dir.join(f)));
    }
}

pub(super) fn libraries(path: &Path, result: &mut Vec<PathBuf>) -> Result<()> {
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        let text = line.split('#').next().unwrap().trim();
        if let Some(("mtllib", args)) = text.split_once(char::is_whitespace) {
            add_libraries(path, args, result);
        }
    }
    Ok(())
}

pub(super) fn raw(
    path: &Path,
    palette: &MaterialRegistry,
    block: i64,
    voxel_size: f64,
    fallback: u8,
) -> Result<VoxelModel> {
    load(
        path,
        Recipe {
            _format: 1,
            _source: path.into(),
            voxel_size,
            materials: BTreeMap::new(),
            pivot: None,
            fill: Fill::Surface,
        },
        palette,
        block,
        Some(fallback),
    )
}

pub(super) fn load(
    path: &Path,
    recipe: Recipe,
    palette: &MaterialRegistry,
    block: i64,
    fallback: Option<u8>,
) -> Result<VoxelModel> {
    ensure!(
        recipe.voxel_size.is_finite() && recipe.voxel_size > 0.,
        "voxel_size must be positive and finite"
    );
    ensure!(
        recipe.pivot.is_none_or(|p| p.iter().all(|x| x.is_finite())),
        "invalid OBJ pivot"
    );
    let fill = match &recipe.fill {
        Fill::Surface => None,
        Fill::Solid(name) => Some(material(palette, name)?),
    };
    let mapping = recipe
        .materials
        .iter()
        .map(|(k, v)| Ok((k.as_str(), material(palette, v)?)))
        .collect::<Result<HashMap<_, _>>>()?;
    let mut positions = Vec::<DVec3>::new();
    let mut triangles = Vec::new();
    let mut libraries = Vec::new();
    let mut used = HashSet::new();
    let mut name = String::new();
    // OBJ files may split one geometric point at a normal or UV seam. Count closed
    // mesh edges by exact vertex position, independent of source vertex indices.
    let key = |p: DVec3| p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() });
    let mut edges = HashMap::new();
    for (line, text) in BufReader::new(File::open(path)?).lines().enumerate() {
        let text = text?;
        let text = text.split('#').next().unwrap().trim();
        let (word, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let mut row = || -> Result<()> {
            match word {
                "v" => {
                    let v = args
                        .split_whitespace()
                        .map(str::parse::<f64>)
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    ensure!(
                        (3..=4).contains(&v.len()) && v.iter().all(|v| v.is_finite()),
                        "expected finite vertex x y z [w]"
                    );
                    let w = v.get(3).copied().unwrap_or(1.);
                    ensure!(w != 0., "zero homogeneous vertex weight");
                    let p = DVec3::new(v[0], v[1], v[2]) / w;
                    ensure!(p.is_finite(), "vertex outside coordinate range");
                    positions.push(p);
                }
                "usemtl" => name = args.trim().to_owned(),
                "mtllib" => add_libraries(path, args, &mut libraries),
                "f" => {
                    let mat = mapping
                        .get(name.as_str())
                        .copied()
                        .or_else(|| {
                            fallback.map(|id| palette.id(&name).filter(|&n| n != 0).unwrap_or(id))
                        })
                        .with_context(|| format!("unmapped OBJ material {name:?}"))?;
                    used.insert(name.clone());
                    let face = args
                        .split_whitespace()
                        .map(|v| index(v, positions.len()))
                        .collect::<Result<Vec<_>>>()?;
                    for tri in triangulate(&positions, &face)? {
                        triangles.push(Triangle {
                            points: tri.map(|i| positions[i]),
                            material: mat,
                        });
                    }
                    if fill.is_some() {
                        for i in 0..face.len() {
                            let a = key(positions[face[i]]);
                            let b = key(positions[face[(i + 1) % face.len()]]);
                            ensure!(a != b, "zero length edge");
                            *edges.entry((a.min(b), a.max(b))).or_insert(0usize) += 1;
                        }
                    }
                }
                "p" | "l" | "curv" | "curv2" | "surf" => {
                    bail!("unsupported non-polygon OBJ primitive {word:?}")
                }
                _ => {}
            }
            Ok(())
        };
        row().with_context(|| format!("OBJ line {}", line + 1))?;
    }
    if !libraries.is_empty() {
        let mut declared = HashSet::new();
        for library in libraries {
            mtl_names(&library, &mut declared)?;
        }
        for name in used {
            ensure!(
                name.is_empty() || declared.contains(&name),
                "missing newmtl {name:?} in material libraries"
            );
        }
    }
    if fill.is_some() {
        ensure!(
            edges.values().all(|&n| n == 2),
            "Solid requires a closed mesh with two faces per edge; use Surface for an open mesh"
        );
    }
    raster::voxelize(triangles, recipe.voxel_size, recipe.pivot, fill, block)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        ron::from_str(r#"(format:1,source:"plane.obj",voxel_size:1.0,materials:{"wall":"stone"})"#)
            .unwrap()
    }

    #[test]
    fn oblique_open_faces_keep_thin_edges_and_reject_solid_fill() -> Result<()> {
        use voxel_engine::material::Material;
        let dir = std::env::temp_dir().join(format!("lv-oblique-mesh-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("plane.obj");
        std::fs::write(
            &path,
            "v 0 0 0\nv 8 8 0\nv 0 0 1\nusemtl wall\nf -3 -2 -1\n",
        )?;
        let mut palette = MaterialRegistry::default();
        palette.try_set(12, "stone", Material::hard([0.3; 3], 0., 0.))?;
        let mesh = load(&path, recipe(), &palette, 16, None)?;
        assert_eq!(mesh.grid().size, [8, 8, 1]);
        for i in 0..8 {
            assert_eq!(mesh.voxels()[i + 8 * i], 12, "one-voxel diagonal at {i}");
            if i > 0 {
                // The closed boxes on both sides meet the edge at their corners.
                assert_eq!(mesh.voxels()[i - 1 + 8 * i], 12);
                assert_eq!(mesh.voxels()[i + 8 * (i - 1)], 12);
            }
        }
        assert_eq!(mesh.voxels()[7], 0);
        let mut solid = recipe();
        solid.fill = Fill::Solid("stone".into());
        assert!(format!(
            "{:#}",
            load(&path, solid, &palette, 16, None).err().unwrap()
        )
        .contains("closed mesh"));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
