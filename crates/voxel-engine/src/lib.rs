pub mod atmosphere;
pub mod bodies;
pub mod cache;
pub mod corner;
pub mod crowd;
pub mod edit;
pub mod effects;
pub mod gas;
pub mod grid;
pub mod ghost;
pub mod screen;
pub mod sheet;
pub mod gpu;
pub mod gpu_world;
pub mod headless;
pub mod local_light;
pub mod material;
pub mod mesh;
pub mod overlay;
pub mod particles;
pub mod place;
pub mod ray;
pub mod renderer;
pub mod source;
pub mod stream;
pub mod types;
pub mod window;
pub mod world;

/// Embedded SPIR-V binaries compiled by build.rs.
pub mod shaders {
    pub const OVERLAY_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay.vert.spv"));
    pub const OVERLAY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay.frag.spv"));
    pub const TRACE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/trace.comp.spv"));
    pub const BEAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/beam.comp.spv"));
    pub const CLOUD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cloud.comp.spv"));
    pub const DEPTHPYR: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/depthpyr.comp.spv"));
    pub const SCHEDULE: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/schedule.comp.spv"));
    pub const HOLES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/holes.comp.spv"));
    pub const HOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hold.comp.spv"));
    pub const TRACE_STATS: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/trace_stats.comp.spv"));
    pub const TRACE_SWAY: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/trace_sway.comp.spv"));
    pub const MIRROR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mirror.comp.spv"));
    pub const SHEET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sheet.comp.spv"));
    pub const MIRROR_LIST: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/mirrorlist.comp.spv"));
    pub const LIGHT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/light.comp.spv"));
    pub const RESOLVE_BODIES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/resolve_bodies.comp.spv"));
    pub const SHADE_BODIES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shade_bodies.comp.spv"));
    pub const SHADE_MESHES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shade_meshes.comp.spv"));
    pub const SHADE_QUERY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shade_query.comp.spv"));
    pub const BODY_QUERY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/body_query.frag.spv"));
    pub const MESH_QUERY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_query.frag.spv"));
    pub const MESH_EARLY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_early.frag.spv"));
    pub const MESH_QUERY_EARLY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_query_early.frag.spv"));
    pub const MESH_REFIT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_refit.comp.spv"));
    pub const SHADE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shade.comp.spv"));
    pub const GAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gas.comp.spv"));
    pub const GRID_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grid.vert.spv"));
    pub const GHOST_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ghost.frag.spv"));
    pub const DETAIL_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/detail.frag.spv"));
    pub const GRID_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grid.frag.spv"));
    pub const GAS_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gas.vert.spv"));
    pub const GAS_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gas.frag.spv"));
    pub const RESOLVE: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/resolve.comp.spv"));
    pub const BODY_LIGHT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bodylight.comp.spv"));
    pub const CROWD_KEYS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_keys.vert.spv"));
    pub const CROWD_KEY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_key.frag.spv"));
    pub const CROWD_COMPACT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_compact.vert.spv"));
    pub const CROWD_RECEIVERS:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd_receivers.comp.spv"));
    pub const CROWD_Z: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_z.comp.spv"));
    pub const CROWD_TRIM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_trim.comp.spv"));
    pub const CROWD_DEPTH: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_depth.comp.spv"));
    pub const CROWD_JOINTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_joints.comp.spv"));
    pub const CROWD_CORNERS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_corners.comp.spv"));
    pub const CROWD_SAMPLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_sample.comp.spv"));
    pub const CROWD_LIGHT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_light.comp.spv"));
    pub const CROWD_WINDOW: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_window.vert.spv"));
    pub const CROWD_CLUSTER_FRAG:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd_cluster.frag.spv"));
    pub const CROWD_MASK:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd_mask.mesh.spv"));
    pub const CROWD_MASK_FRAG:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd_mask.frag.spv"));
    pub const CROWD_GATHER:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd_gather.vert.spv"));
    pub const CROWD_CLUSTER:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/crowd.mesh.spv"));
    pub const CROWD_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd.vert.spv"));
    pub const CROWD_CAST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_cast.vert.spv"));
    pub const CROWD_REFINED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_receive.vert.spv"));
    pub const CROWD_RECEIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_receive.frag.spv"));
    pub const CROWD_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd.frag.spv"));
    pub const CROWD_OPAQUE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_opaque.frag.spv"));
    pub const CROWD_OPAQUE_RECEIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_opaque_receive.frag.spv"));
    pub const CROWD_RESOLVE_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_resolve.vert.spv"));
    pub const CROWD_RESOLVE_CACHED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_cached.frag.spv"));
    pub const CROWD_RESOLVE_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_resolve.frag.spv"));
    pub const CROWD_FAR_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_far.vert.spv"));
    pub const CROWD_FAR_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_far.frag.spv"));
    pub const CROWD_FAR_COVERAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_far_coverage.frag.spv"));
    pub const CROWD_UNDER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_under.frag.spv"));
    pub const CROWD_LIVE_UNDER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_live_under.frag.spv"));
    pub const CROWD_LIVE_GROUND: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_live_ground.frag.spv"));
    pub const CROWD_GROUND_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_ground.vert.spv"));
    pub const CROWD_GROUND_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crowd_ground.frag.spv"));
    pub const MESH_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh.vert.spv"));
    pub const MESH_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh.frag.spv"));
    pub const MESH_GROUND_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_ground.vert.spv"));
    pub const MESH_GROUND_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mesh_ground.frag.spv"));
    pub const BODY_VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/body.vert.spv"));
    pub const BODY_VERT_COARSE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/body_coarse.vert.spv"));
    pub const BODY_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/body.frag.spv"));
    pub const BODY_MESH_FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/body_mesh.frag.spv"));
    pub const PARTICLE_VERT: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/particle.vert.spv"));
    pub const PARTICLE_FRAG: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/particle.frag.spv"));
    pub const LANDING: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/landing.comp.spv"));
    pub const PSIM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/psim.comp.spv"));
}

/// Edge length of one voxel in meters (6.25 cm).
pub const VOXEL_SIZE_M: f32 = 0.0625;
