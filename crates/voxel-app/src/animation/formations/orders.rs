//! Input reaches the ECS at tick boundaries. Searches run on one extra
//! worker per active battlefield, never per company or unit. Back pressure
//! stops route production rather than a camera frame or simulation tick.
use anyhow::{Context, Result};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread::JoinHandle,
    time::Instant,
};
use voxel_scene::{
    crowd::{Crowd, Destination, MarchPlan, OrderReport, Orders, PathSearch},
    Id,
};

pub(crate) enum Command {
    Units(Vec<Id>, bool),
    Company(Option<Id>, bool),
    Halt,
    Move(Destination),
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Status {
    pub companies: std::sync::Arc<[voxel_scene::crowd::Company]>,
    pub selected: usize,
    pub arrivals: voxel_scene::crowd::Arrivals,
    pub pending: usize,
    pub last: OrderReport,
    pub total: usize,
    pub halted: usize,
    pub busy: bool,
    pub id: u64,
}

// Even an army-wide change should start promptly. Keep batches small
// enough to service other orders, then drain up to 4,096 results per
// 60 Hz tick. Also stop between batches if connectors are expensive.
const CHUNK: usize = 128;
const BUDGET: usize = 32;
const APPLY_LIMIT: std::time::Duration = std::time::Duration::from_micros(2500);
const MAX_PLANS: usize = 4;

struct Flight {
    serial: u64,
    selection: u64,
    count: usize,
    cancelled: Arc<AtomicBool>,
    started: Instant,
    report: OrderReport,
}

struct Work {
    serial: u64,
    cancelled: Arc<AtomicBool>,
    plan: MarchPlan,
}

enum Delivery {
    Batch(u64, Orders),
    Cancelled(u64, usize),
}
struct Planner {
    sender: SyncSender<Work>,
    finished: Receiver<Delivery>,
    thread: JoinHandle<()>,
}

impl Planner {
    fn new() -> Result<Self> {
        let (sender, work) = sync_channel::<Work>(MAX_PLANS);
        let (done, finished) = sync_channel(BUDGET);
        let thread = std::thread::Builder::new()
            .name("unit-routes".into())
            .spawn(move || {
                voxel_engine::stream::background_priority();
                // Keep the live pathfinder separate from the world's
                // generation and planning pools. Pressure on a short
                // queue should never hold up the movement thread.
                let lanes =
                    (std::thread::available_parallelism().map_or(1, usize::from) / 4).clamp(1, 4);
                let pool = (lanes > 1)
                    .then(|| {
                        rayon::ThreadPoolBuilder::new()
                            .num_threads(lanes)
                            .thread_name(|i| format!("unit-lane-{i}"))
                            .start_handler(|_| voxel_engine::stream::background_priority())
                            .build()
                            .ok()
                    })
                    .flatten();
                let mut scratch = (0..lanes)
                    .map(|_| PathSearch::default())
                    .collect::<Vec<_>>();
                let mut active = std::collections::VecDeque::new();
                loop {
                    // Give the newest player input an immediate turn, then
                    // alternate with earlier companies until all have routes.
                    let first = if active.is_empty() {
                        let Ok(job) = work.recv() else { break };
                        Some(job)
                    } else {
                        None
                    };
                    for Work {
                        serial,
                        cancelled,
                        plan,
                    } in first.into_iter().chain(work.try_iter())
                    {
                        if cancelled.load(Ordering::Relaxed) {
                            if done
                                .send(Delivery::Cancelled(serial, plan.count()))
                                .is_err()
                            {
                                return;
                            }
                        } else {
                            active.push_front((serial, cancelled, plan.planner()));
                        }
                    }
                    let Some((serial, cancelled, mut plan)) = active.pop_front() else {
                        continue;
                    };
                    if cancelled.load(Ordering::Relaxed) {
                        if done
                            .send(Delivery::Cancelled(serial, plan.remaining()))
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    let orders = match &pool {
                        Some(pool) if plan.remaining() >= 32 => {
                            pool.install(|| plan.next_batch_with(CHUNK, &mut scratch))
                        }
                        _ => plan.next_batch(CHUNK),
                    }
                    .expect("a queued plan has at least one request");
                    if done.send(Delivery::Batch(serial, orders)).is_err() {
                        break;
                    }
                    if plan.remaining() != 0 {
                        active.push_back((serial, cancelled, plan));
                    }
                }
            })?;
        Ok(Self {
            sender,
            finished,
            thread,
        })
    }
    fn close(self) {
        // Unblock both a back-pressured producer and an idle reader.
        drop(self.sender);
        drop(self.finished);
        let _ = self.thread.join();
    }
}

#[derive(Default)]
pub(super) struct Director {
    planner: Option<Planner>,
    running: Vec<Flight>,
    selection: u64,
    connector: PathSearch,
    pub status: Status,
}

impl Director {
    pub fn tick(
        &mut self,
        crowd: &mut Crowd,
        commands: impl Iterator<Item = Command>,
    ) -> Result<()> {
        let s = &mut self.status;
        let mut changed = false;
        for command in commands {
            if matches!(
                command,
                Command::Units(_, false) | Command::Company(_, false)
            ) {
                // A replaced selection may overlap only some of the old one.
                // Shift-add always retains every previously selected unit.
                self.selection = self.selection.wrapping_add(1);
            }
            if matches!(command, Command::Units(..) | Command::Company(..)) {
                // A report belongs to the selection that received it.
                s.halted = 0;
                s.last = OrderReport::default();
                s.total = 0;
                s.busy = false;
            }
            // Only fast-cancel requests fully covered by the *accepted*
            // new order. Per-unit counters still arbitrate delivered batches
            // and partial overlaps after a change of selection.
            let cancel_covered = |jobs: &[Flight], all| {
                for job in jobs {
                    if all || job.selection == self.selection {
                        job.cancelled.store(true, Ordering::Relaxed);
                    }
                }
            };
            match command {
                Command::Units(ids, add) => {
                    s.selected = crowd.mark_units(&ids, add);
                    changed = true;
                }
                Command::Company(id, add) => {
                    s.selected = crowd.mark_formation(id, add);
                    changed = true;
                }
                Command::Halt => {
                    s.halted = crowd.halt_selected();
                    cancel_covered(&self.running, s.halted == crowd.len());
                    s.id = s.id.wrapping_add(1);
                    s.busy = false;
                    s.last = OrderReport::default();
                    s.total = 0;
                    log::info!("orders: halted {} walkers", s.halted);
                }
                Command::Move(goal) => {
                    if s.selected == 0 {
                        continue;
                    }
                    if self.running.len() >= MAX_PLANS {
                        s.busy = true;
                        continue;
                    }
                    if self.planner.is_none() {
                        self.planner = Some(Planner::new()?);
                    }
                    let started = Instant::now();
                    let plan = crowd.plan_selected(goal)?;
                    cancel_covered(&self.running, plan.count() == crowd.len());
                    let cancelled = Arc::new(AtomicBool::new(false));
                    s.id = s.id.wrapping_add(1);
                    s.halted = 0;
                    s.busy = false;
                    s.total = plan.count();
                    s.pending += s.total;
                    s.last = OrderReport::default();
                    self.planner
                        .as_ref()
                        .unwrap()
                        .sender
                        .try_send(Work {
                            serial: s.id,
                            plan,
                            cancelled: cancelled.clone(),
                        })
                        .map_err(|_| anyhow::anyhow!("route planner unavailable"))?;
                    self.running.push(Flight {
                        serial: s.id,
                        selection: self.selection,
                        count: s.total,
                        cancelled,
                        started,
                        report: OrderReport::default(),
                    });
                    log::info!("orders: #{} {goal:?} for {} walkers", s.id, s.total);
                }
            }
        }
        if changed {
            s.companies = crowd.companies().into();
            log::info!("orders: {} selected", s.selected);
        }
        if !self.running.is_empty() {
            let planner = self.planner.as_ref().unwrap();
            let begin = Instant::now();
            for i in 0..BUDGET {
                if i > 0 && begin.elapsed() >= APPLY_LIMIT {
                    break;
                }
                let d = match planner.finished.try_recv() {
                    Ok(d) => d,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => anyhow::bail!("route planner stopped"),
                };
                let (serial, report) = match d {
                    Delivery::Batch(id, orders) => {
                        (id, crowd.apply_orders(orders, &mut self.connector))
                    }
                    Delivery::Cancelled(id, n) => (
                        id,
                        OrderReport {
                            superseded: n,
                            ..Default::default()
                        },
                    ),
                };
                s.pending -= report.total();
                let index = self
                    .running
                    .iter()
                    .position(|f| f.serial == serial)
                    .context("unexpected unit route delivery")?;
                let f = &mut self.running[index];
                if f.report.total() == 0 {
                    log::info!(
                        "orders: #{serial} first {} in {:.1} ms",
                        report.total(),
                        f.started.elapsed().as_secs_f64() * 1000.
                    );
                }
                f.report += report;
                if serial == s.id && s.total != 0 {
                    s.last = f.report;
                }
                if f.report.total() == f.count {
                    log::info!(
                        "orders: #{serial} complete in {:.1} ms {:?}",
                        f.started.elapsed().as_secs_f64() * 1000.,
                        f.report
                    );
                    self.running.swap_remove(index);
                }
            }
        }
        Ok(())
    }
}
impl Drop for Director {
    fn drop(&mut self) {
        if let Some(p) = self.planner.take() {
            p.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use std::{path::Path, time::Duration};
    use voxel_scene::{crowd::Unit, Overrides, Registry, Scene};

    fn muster() -> Result<Crowd> {
        Scene::read(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/scenes/muster/muster.scene.ron"),
            &Registry::core(),
            &Overrides::default(),
        )?
        .crowd()
    }

    fn finish(d: &mut Director, c: &mut Crowd) -> Result<()> {
        let start = Instant::now();
        while !d.running.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(10));
            d.tick(c, std::iter::empty())?;
            std::thread::yield_now();
        }
        assert_eq!(d.status.pending, 0);
        Ok(())
    }

    #[test]
    fn stop_cancels_unrouted_batches_and_a_replacement_does_not_lose_its_turn() -> Result<()> {
        let mut crowd = muster()?;
        let mut director = Director::default();
        let order = |v| Command::Move(Destination::Translate(v));
        director.tick(
            &mut crowd,
            [Command::Company(None, false), order(DVec3::Z * 80.)].into_iter(),
        )?;
        let first = director.running[0].cancelled.clone();
        director.tick(
            &mut crowd,
            [Command::Halt, order(DVec3::X * 4.)].into_iter(),
        )?;
        assert!(first.load(Ordering::Relaxed));
        finish(&mut director, &mut crowd)?;
        assert_eq!(director.status.last.accepted, crowd.len());
        for (_, u) in crowd.world().read::<Unit>().iter() {
            assert_eq!(u.goal(), u.position() + DVec3::X * 4.);
        }
        Ok(())
    }

    #[test]
    fn overlapping_selections_leave_others_in_motion() -> Result<()> {
        let mut crowd = muster()?;
        let id = crowd.companies()[0].id;
        let mut d = Director::default();
        let offset = DVec3::Z * 31.;
        d.tick(
            &mut crowd,
            [
                Command::Company(None, false),
                Command::Move(Destination::Translate(offset)),
                Command::Company(Some(id), false),
                Command::Halt,
            ]
            .into_iter(),
        )?;
        assert!(!d.running[0].cancelled.load(Ordering::Relaxed));
        finish(&mut d, &mut crowd)?;
        assert_eq!(d.status.halted, 2048);
        assert_eq!(d.status.selected, 2048);
        assert_eq!(d.status.total, 0);
        assert_eq!(d.status.last, OrderReport::default());
        for (_, u) in crowd.world().read::<Unit>().iter() {
            assert_eq!(
                u.goal(),
                if u.selected() {
                    u.position()
                } else {
                    u.position() + offset
                }
            );
        }
        Ok(())
    }
}
