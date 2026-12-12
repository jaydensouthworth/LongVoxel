//! A game owns its fleets, orders and technology. The runtime owns the
//! clock, authored compatibility check, terrain pages and file generations.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, time::Duration};
use voxel_scene::{
    game::{Checkpoint, GameClock, GameLoop, GameState, State, TimePolicy},
    Overrides, RawValue, Registry, Scene,
};

struct Fixture(PathBuf);
impl Fixture {
    fn new(test: &str) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("lv-campaign-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let f = Self(dir);
        f.map(5)?;
        Ok(f)
    }
    fn map(&self, depth: u32) -> Result<()> {
        fs::write(
            self.0.join("sector.ron"),
            r#"(format:1, name:"sector", role:Scene,
            defs:{"world":{"frame":(voxel_m:0.0625,depth:DEPTH,block:16)},
              "material":{"metal":(id:1, look:Hard(albedo:(0.2,0.4,0.3)))},
              "layer":{"field":(is:Generator(kind:"core:flat",with:(surface:"metal")))}},
            entities:[(id:"camera", parts:{"Spawn":(),"View":()})])"#
                .replace("DEPTH", &depth.to_string()),
        )?;
        Ok(())
    }
    fn scene(&self) -> Result<Scene> {
        Scene::read(
            &self.0.join("sector.ron"),
            &Registry::core(),
            &Overrides::default(),
        )
    }
    fn slot(&self) -> PathBuf {
        self.0.join("campaign.slot")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
enum Order {
    Dispatch { fleet: u64, to: [i64; 3] },
    Research(u32),
}

#[derive(Serialize, Deserialize)]
struct Original {
    fleets: Vec<u64>,
}
impl GameState for Original {
    type Command = Order;
    const ID: &'static str = "test:sector";
    const VERSION: u32 = 1;
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Campaign {
    fleets: Vec<u64>,
    technology: u32,
}
impl GameState for Campaign {
    type Command = Order;
    const ID: &'static str = Original::ID;
    const VERSION: u32 = 2;

    fn migrate(version: u32, raw: &RawValue) -> Result<Self> {
        ensure!(version == 1, "invalid campaign version");
        let old: Original = ron::from_str(raw.get_ron())?;
        Ok(Self {
            fleets: old.fleets,
            technology: 1,
        })
    }
    fn validate(&self, clock: &GameClock<Order>) -> Result<()> {
        ensure!(self.technology > 0, "invalid technology");
        for (_, order) in clock.pending() {
            if let Order::Dispatch { fleet, .. } = order {
                ensure!(self.fleets.contains(fleet), "order names a missing fleet");
            }
        }
        Ok(())
    }
}

const DEST: [i64; 3] = [32_000_010, 50, -32_000_010];
const ORDERS: [Order; 2] = [
    Order::Dispatch {
        fleet: 17,
        to: DEST,
    },
    Order::Research(31),
];

#[test]
fn paused_campaign_preserves_orders_fractional_time_and_lazy_terrain_across_two_restores(
) -> Result<()> {
    let world = Fixture::new("timeline")?;
    let mut scene = world.scene()?;
    let policy = TimePolicy::default();
    let mut game = GameLoop::start_saveable(&mut scene, policy)?;
    for order in ORDERS {
        game.command_at(2, order)?;
    }
    game.set_time_scale(2.)?;
    game.advance(Duration::from_millis(15), |_, _, _| Ok(()))?;
    game.set_paused(true)?;
    assert_eq!(game.tick(), 1);
    game.scene().voxels()?.edit(|l| l.set(DEST, 1));
    let checkpoint = game.checkpoint(Campaign {
        fleets: vec![17],
        technology: 8,
    })?;
    game.scene().voxels()?.edit(|l| l.set(DEST, 0));
    game.stop()?;
    assert_eq!(scene.voxels()?.voxel(DEST), 0);
    let slot = world.slot();
    std::thread::spawn(move || checkpoint.write(&slot))
        .join()
        .unwrap()?;
    let file = Checkpoint::<Campaign>::load(&world.slot())?;
    assert!(!file.recovered);
    assert_eq!(file.value.scene(), "sector");
    assert_eq!(file.value.clock().tick(), 1);
    assert_eq!(file.value.clock().time_scale(), 2.);
    assert_eq!(
        file.value
            .clock()
            .pending()
            .map(|(_, c)| *c)
            .collect::<Vec<_>>(),
        ORDERS
    );
    let (mut game, mut state) = file.value.resume(&mut scene, policy)?;
    assert_eq!(game.time_scale(), 2.);
    assert_eq!(game.state(), State::Paused);
    assert_eq!(state.technology, 8);
    let voxels = game.scene().voxels()?;
    assert_eq!(voxels.read(|l| l.residency().page_loads), 0);
    assert_eq!(voxels.voxel(DEST), 1);
    game.scene().edit_storage_status()?;
    game.set_paused(false)?;
    let frame = game.advance(Duration::from_millis(2), |_, tick, cmds| {
        assert_eq!(tick.number, 2);
        assert_eq!(cmds, ORDERS);
        state.technology += 1;
        Ok(())
    })?;
    assert_eq!(frame.steps, 1);
    let saved = game.checkpoint(state)?;
    saved.write(&world.slot())?;
    game.stop()?;
    let (game, state) = Checkpoint::<Campaign>::load(&world.slot())?
        .value
        .resume(&mut scene, policy)?;
    assert_eq!(game.tick(), 2);
    assert_eq!(game.time_scale(), 2.);
    assert_eq!(state.technology, 9);
    assert_eq!(game.scene().voxels()?.voxel(DEST), 1);
    assert!(game.clock()?.pending().next().is_none());
    game.stop()?;
    assert_eq!(scene.voxels()?.voxel(DEST), 0);
    Ok(())
}

#[test]
fn long_journeys_spill_to_private_pages_and_keep_earlier_snapshots_alive() -> Result<()> {
    let world = Fixture::new("journey")?;
    let mut scene = world.scene()?;
    let policy = TimePolicy::default();
    let state = || Campaign {
        fleets: vec![],
        technology: 1,
    };
    let other = [-DEST[0], DEST[1], -DEST[2]];
    let mut ordinary = GameLoop::<Order>::start(&mut scene, policy)?;
    assert!(ordinary.spill_terrain().is_err());
    assert!(ordinary.checkpoint(state()).is_err());
    ordinary.stop()?;
    let mut game = GameLoop::start_saveable(&mut scene, policy)?;
    let voxels = game.scene().voxels()?;
    voxels.edit(|l| l.set(DEST, 1));
    game.spill_terrain()?;
    let cold = voxels.read(|l| l.residency());
    assert_eq!(cold.writable_chunks, 0);
    assert_eq!(cold.page_loads, 0);
    assert!(cold.file_bytes > 0);
    let first = game.checkpoint(state())?;
    voxels.edit(|l| l.set(other, 1));
    game.spill_terrain()?;
    let both = game.checkpoint(state())?;
    voxels.edit(|l| l.set(DEST, 0));
    game.spill_terrain()?;
    let last = game.checkpoint(state())?;
    drop(voxels);
    game.stop()?;

    for (snapshot, expected) in [(first, [1, 0]), (both, [1, 1]), (last, [0, 1])] {
        snapshot.write(&world.slot())?;
        let restored = Checkpoint::<Campaign>::load(&world.slot())?;
        let (game, _) = restored.value.resume(&mut scene, policy)?;
        let layer = game.scene().voxels()?;
        assert_eq!([layer.voxel(DEST), layer.voxel(other)], expected);
        game.scene().edit_storage_status()?;
        game.stop()?;
    }
    Ok(())
}

#[test]
fn migrate_validate_and_recover_distinct_generations_without_overwriting_newer_saves() -> Result<()>
{
    let world = Fixture::new("versions")?;
    let mut scene = world.scene()?;
    let policy = TimePolicy::default();
    let game = GameLoop::<Order>::start_saveable(&mut scene, policy)?;
    let original = game.checkpoint(Original { fleets: vec![42] })?;
    original.write(&world.slot())?;
    let upgraded = Checkpoint::<Campaign>::load(&world.slot())?;
    assert_eq!(
        *upgraded.value.state(),
        Campaign {
            fleets: vec![42],
            technology: 1
        }
    );
    assert!(game
        .checkpoint(Campaign {
            fleets: vec![],
            technology: 0
        })
        .is_err());
    let latest = game.checkpoint(Campaign {
        fleets: vec![17],
        technology: 2,
    })?;
    latest.write(&world.slot())?;
    latest.write(&world.slot())?;
    let valid = fs::read(world.slot())?;
    assert!(original.write(&world.slot()).is_err());
    assert!(Checkpoint::<Original>::load(&world.slot()).is_err());
    assert_eq!(fs::read(world.slot())?, valid);
    let mut corrupt = valid;
    corrupt[12] ^= 0x80;
    fs::write(world.slot(), corrupt)?;
    let prior = Checkpoint::<Campaign>::load(&world.slot())?;
    assert!(prior.recovered);
    assert_eq!(prior.value.state().fleets, vec![42]);
    latest.write(&world.slot())?;
    assert!(!Checkpoint::<Campaign>::load(&world.slot())?.recovered);
    Ok(())
}

#[test]
fn foreign_game_wrong_scene_bad_order_and_failed_resume_leave_authoring_intact() -> Result<()> {
    #[derive(Serialize, Deserialize)]
    struct Other(Campaign);
    impl GameState for Other {
        type Command = Order;
        const ID: &'static str = "test:other";
        const VERSION: u32 = 1;
    }
    let world = Fixture::new("reject")?;
    let mut scene = world.scene()?;
    let policy = TimePolicy::default();
    let mut game = GameLoop::start_saveable(&mut scene, policy)?;
    let state = || Campaign {
        fleets: vec![42],
        technology: 1,
    };
    game.checkpoint(state())?.write(&world.slot())?;
    let bytes = fs::read(world.slot())?;
    assert!(game
        .checkpoint(Other(state()))?
        .write(&world.slot())
        .is_err());
    assert_eq!(fs::read(world.slot())?, bytes);
    game.command(ORDERS[0])?;
    assert!(game.checkpoint(state()).is_err());
    game.stop()?;
    let load = || Ok::<_, anyhow::Error>(Checkpoint::<Campaign>::load(&world.slot())?.value);
    assert!(load()?
        .resume(
            &mut scene,
            TimePolicy {
                fallback_hz: 30,
                ..policy
            }
        )
        .is_err());
    assert!(!scene.playing());
    world.map(6)?;
    let mut changed = world.scene()?;
    assert!(load()?.resume(&mut changed, policy).is_err());
    assert!(!changed.playing());
    let transient = GameLoop::<Order>::start(&mut scene, policy)?;
    assert!(transient.checkpoint(state()).is_err());
    Ok(())
}
#[test]
fn simulation_plugin_can_take_its_owned_checkpoint_before_the_next_fixed_tick() -> Result<()> {
    use voxel_sim::physics::RigidCheckpoint;
    #[derive(Serialize, Deserialize)]
    struct Host {
        score: u32,
        physics: Option<RigidCheckpoint>,
    }
    impl GameState for Host {
        type Command = Order;
        const ID: &'static str = "test:simulated";
        const VERSION: u32 = 1;
    }
    let f = Fixture::new("simulated")?;
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenes/walk-course/walk-course.scene.ron");
    let mut scene = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let policy = TimePolicy::default();
    let mut game = GameLoop::<Order>::start_saveable(&mut scene, policy)?;
    game.advance(Duration::from_millis(40), |_, _, _| Ok(()))?;
    let tick = game.tick();
    let (tx, rx) = std::sync::mpsc::channel();
    game.scene().act(move |world| {
        let _ = tx.send(RigidCheckpoint::capture(world));
    })?;
    let state = Host {
        score: 8,
        physics: Some(rx.recv()??),
    };
    game.checkpoint(state)?.write(&f.slot())?;
    let reference = game
        .advance(Duration::from_millis(16), |_, _, _| Ok(()))?
        .snapshot
        .unwrap();
    game.stop()?;
    let load = || Ok::<_, anyhow::Error>(Checkpoint::<Host>::load(&f.slot())?.value);
    assert!(load()?.resume(&mut scene, policy).is_err());
    assert!(load()?
        .resume_with(&mut scene, policy, |_, _, _| Ok(()))
        .is_err());
    assert!(!scene.playing());
    let (mut game, host) = load()?.resume_with(&mut scene, policy, |_, run, state| {
        state.physics.take().unwrap().restore(&mut run.sim.world)
    })?;
    assert_eq!(host.score, 8);
    assert!(host.physics.is_none());
    assert_eq!(game.tick(), tick);
    let resumed = game
        .advance(Duration::from_millis(16), |_, _, _| Ok(()))?
        .snapshot
        .unwrap();
    assert_eq!(reference.step, resumed.step);
    assert!(!reference.bodies.is_empty());
    for (a, b) in reference.bodies.iter().zip(&resumed.bodies) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.cur.pos, b.cur.pos);
        assert_eq!(a.cur.rot, b.cur.rot);
    }
    Ok(())
}
