//! The test scene's simulation, and its hand-over to the renderer: the
//! one place the two sides meet. (`voxel-sim` steps bodies and publishes
//! where they are; `voxel-engine` draws bodies it is given.)

use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use std::sync::Arc;
use voxel_engine::bodies::BodyInstance;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::VoxelSource;
use voxel_sim::app::Sim;
use voxel_sim::data::{BodyLibrary, PhysicsDefs};
use voxel_sim::ecs::prelude::World;
use voxel_sim::physics::PhysStats;
use voxel_sim::runner::{SimHandle, Snapshot};

/// Where the scene's physical definitions are read from (the working
/// directory's; the copy compiled in, if there is none).
const DEFS: &str = "assets/physics.ron";

/// A simulation of the scene `source` gives, and the bodies it has.
pub fn build(source: Arc<dyn VoxelSource + Send + Sync>, registry: &MaterialRegistry) -> Result<(Sim, BodyLibrary)> {
    let defs = PhysicsDefs::load(std::path::Path::new(DEFS))?;
    let sim = defs.into_sim(registry, source);
    let library = sim.world.resource::<BodyLibrary>().clone();
    Ok((sim, library))
}

/// The library's models, as the renderer takes them.
pub fn models(library: &BodyLibrary) -> Vec<([u32; 3], &[u8])> {
    library.models.iter().map(|m| (m.dims, &m.mats[..])).collect()
}

/// What to draw of a step, seen from `cam` (metres): each body `alpha`
/// of the way from its last pose to this one.
pub fn instances(snap: &Snapshot, alpha: f32, library: &BodyLibrary, cam: Vec3, out: &mut Vec<BodyInstance>) {
    out.clear();
    for b in &snap.bodies {
        let Some(model) = library.models.get(b.model as usize) else { continue };
        let pose = b.at(alpha);
        let rel = (pose.pos - cam.as_dvec3()).as_vec3();
        // (too far to be a pixel: not drawn)
        if rel.length() > 4000.0 * model.radius {
            continue;
        }
        out.push(BodyInstance {
            pos: rel.to_array(),
            model: b.model as f32,
            rot: pose.rot.to_array(),
            com: model.com.to_array(),
            slot: (b.id as usize % voxel_engine::bodies::MAX_BODIES) as f32,
        });
    }
}

/// `n` bodies of every kind there is, let fall in a loose column over
/// `at` (metres).
pub fn drop_heap(world: &mut World, n: u32, at: DVec3) {
    let library = world.resource::<BodyLibrary>().clone();
    let mut names: Vec<&String> = library.by_name.keys().collect();
    names.sort();
    if names.is_empty() {
        return;
    }
    for i in 0..n {
        // a spiral outward and upward, each turned its own way
        let (ring, turn) = ((i as f64 * 0.37).sqrt(), i as f64 * 2.399963);
        let pos = at + DVec3::new(ring * turn.cos() * 0.9, 0.9 * (i / 5) as f64, ring * turn.sin() * 0.9);
        let rot = Quat::from_euler(glam::EulerRot::XYZ, i as f32 * 0.7, i as f32 * 1.3, i as f32 * 0.4);
        if let Some(body) = library.body(names[i as usize % names.len()], pos, rot) {
            world.spawn(body);
        }
    }
}

/// The simulation running beside the viewer.
pub struct SceneSim {
    pub handle: SimHandle,
    pub library: BodyLibrary,
    thrown: std::cell::Cell<usize>,
}

impl SceneSim {
    pub fn start(source: Arc<dyn VoxelSource + Send + Sync>, registry: &MaterialRegistry) -> Result<Self> {
        let (sim, library) = build(source, registry)?;
        log::info!(
            "simulation: {} kinds of body ({}), stepped {:.0} times a second on its own thread",
            library.models.len(),
            {
                let mut n: Vec<&str> = library.by_name.keys().map(|s| s.as_str()).collect();
                n.sort();
                n.join(", ")
            },
            1.0 / sim.dt()
        );
        Ok(Self { handle: SimHandle::spawn(sim), library, thrown: std::cell::Cell::new(0) })
    }

    /// This frame's bodies, and what the last step did.
    pub fn frame(&self, cam: Vec3, out: &mut Vec<BodyInstance>) -> PhysStats {
        let snap = self.handle.snapshot();
        instances(&snap, snap.alpha(std::time::Instant::now()), &self.library, cam, out);
        snap.stats
    }

    /// Throw a body - the next kind each time - from `from` along `dir`.
    pub fn throw(&self, from: Vec3, dir: Vec3) -> String {
        let mut names: Vec<String> = self.library.by_name.keys().cloned().collect();
        names.sort();
        let Some(name) = names.get(self.thrown.get() % names.len().max(1)).cloned() else { return String::new() };
        self.thrown.set(self.thrown.get() + 1);
        let (lib, kind) = (self.library.clone(), name.clone());
        let (at, vel) = ((from + dir * 1.5).as_dvec3(), dir * 9.0);
        let spin = Vec3::new(1.1, 0.4, -0.8);
        self.handle.send(move |world: &mut World| {
            if let Some(body) = lib.body(&kind, at, Quat::IDENTITY) {
                world.spawn(body.with_velocity(vel, spin));
            }
        });
        name
    }

    pub fn heap(&self, n: u32, at: Vec3) {
        let at = at.as_dvec3();
        self.handle.send(move |world: &mut World| drop_heap(world, n, at));
    }

    /// Take every body out of the world.
    pub fn clear(&self) {
        self.handle.send(|world: &mut World| {
            let all: Vec<_> = world.query::<(voxel_sim::ecs::entity::Entity, &voxel_sim::physics::RigidBody)>().iter(world).map(|(e, _)| e).collect();
            for e in all {
                world.despawn(e);
            }
        });
    }
}
