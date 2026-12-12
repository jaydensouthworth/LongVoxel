//! Tests that change rig definitions as text need the shared layer
//! inline. Keep the shipped scene and rig as the only source of truth.
pub fn with_rig() -> String {
    let source = include_str!("../../../../assets/scenes/walker/walker.scene.ron");
    let layer = include_str!("../../../../assets/scenes/walker/worker.defs.ron");
    let (_, content) = layer.split_once("defs: {").unwrap();
    let (defs, _) = content.rsplit_once("},").unwrap();
    source
        .replace(r#"layers: [File("worker.defs.ron")],"#, "")
        .replacen("defs: {", &format!("defs: {{{defs}"), 1)
}
