use super::*;
use std::io::Cursor;
use voxel_engine::material::Material;

fn leaf(id: &[u8; 4], content: &[u8]) -> Vec<u8> {
    [
        id.as_slice(),
        &(content.len() as u32).to_le_bytes(),
        &[0; 4],
        content,
    ]
    .concat()
}

fn file(declared: Option<u32>, grids: &[([u32; 3], &[[u8; 4]])]) -> Vec<u8> {
    let mut children = Vec::new();
    if let Some(n) = declared {
        children.extend(leaf(b"PACK", &n.to_le_bytes()));
    }
    for (dims, records) in grids {
        children.extend(leaf(
            b"SIZE",
            &dims
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        ));
        let content = [
            (records.len() as u32).to_le_bytes().as_slice(),
            records.concat().as_slice(),
        ]
        .concat();
        children.extend(leaf(b"XYZI", &content));
    }
    // Editor metadata is independent of local model extraction.
    children.extend(leaf(b"nSHP", b"scene graph metadata"));
    [
        b"VOX ".as_slice(),
        &150u32.to_le_bytes(),
        b"MAIN",
        &[0; 4],
        &(children.len() as u32).to_le_bytes(),
        &children,
    ]
    .concat()
}

fn recipe(model: Option<u32>) -> Recipe {
    Recipe {
        _format: 1,
        _source: "sample.vox".into(),
        model,
        palette: [(9, "ink".into())].into(),
        pivot: None,
    }
}

fn load(bytes: &[u8], recipe: Recipe) -> Result<VoxelModel> {
    let mut mats = MaterialRegistry::new();
    mats.set(71, "ink", Material::hard([0.; 3], 0., 0.));
    read_vox(Cursor::new(bytes), &recipe, &mats, 16, None)
}

fn error(bytes: &[u8], recipe: Recipe) -> String {
    format!("{:#}", load(bytes, recipe).err().expect("invalid input"))
}

#[test]
fn selects_local_grid_in_file_order_with_and_without_pack() {
    let grids: &[([u32; 3], &[[u8; 4]])] =
        &[([2, 1, 1], &[[1, 0, 0, 10]]), ([1, 2, 3], &[[0, 1, 2, 9]])];
    for declared in [Some(2), None] {
        let bytes = file(declared, grids);
        assert!(error(&bytes, recipe(None)).contains("select a zero-based model"));
        assert!(error(&bytes, recipe(Some(0))).contains("unmapped palette index 10"));
        assert!(error(&bytes, recipe(Some(2))).contains("outside the 2 grids"));
        let model = load(&bytes, recipe(Some(1))).unwrap();
        assert_eq!(model.grid().size, [1, 3, 2]);
        assert_eq!(model.grid().pivot, [0.5, 0., 1.]);
        assert_eq!(model.voxels(), &[0, 0, 71, 0, 0, 0]);
    }
    assert!(
        error(&file(Some(3), grids), recipe(Some(1))).contains("PACK declares 3 models, found 2")
    );
}

#[test]
fn rejects_bad_coordinates_duplicates_materials_and_structure() {
    for (dims, voxels, want) in [
        ([1, 2, 3], vec![[0, 0, 3, 9]], "outside size"),
        (
            [1, 2, 3],
            vec![[0, 0, 0, 9], [0, 0, 0, 9]],
            "duplicate occupied voxel",
        ),
        ([0, 2, 3], vec![], "invalid VOX dimensions"),
        ([1, 2, 3], vec![[0, 0, 0, 0]], "unmapped palette index 0"),
    ] {
        assert!(error(&file(None, &[(dims, &voxels)]), recipe(None)).contains(want));
    }
    let mut bytes = file(None, &[([2, 1, 1], &[[1, 0, 0, 9]])]);
    let mut missing = recipe(None);
    missing.palette.insert(9, "unknown".into());
    assert!(error(&bytes, missing).contains("unknown scene material"));
    bytes.pop();
    assert!(error(&bytes, recipe(None)).contains("MAIN"));
    bytes[4..8].copy_from_slice(&501u32.to_le_bytes());
    assert!(error(&bytes, recipe(None)).contains("unsupported VOX version 501"));
}
