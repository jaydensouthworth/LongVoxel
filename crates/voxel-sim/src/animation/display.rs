//! Pose independent rigs while the caller emits the preceding poses.
//!
//! A display thread must not join a descheduled worker. All inputs are
//! owned by one immutable frame. Helpers work ahead of the caller, which
//! evaluates any missing result locally and never uses an older frame.
use std::sync::{Arc, OnceLock, atomic::{AtomicUsize, Ordering::Relaxed}};

struct Packet<Q, R> {
    inputs: Vec<(usize, Q)>,
    solved: Vec<OnceLock<R>>,
    next: AtomicUsize,
}

impl<Q, R> Default for Packet<Q, R> {
    fn default() -> Self {
        Self { inputs: Vec::new(), solved: Vec::new(), next: AtomicUsize::new(0) }
    }
}

/// Bounded scratch for parallel display poses. A second packet allows a
/// helper to finish a late job without borrowing this frame's scene.
pub struct PoseQueue<Q, R> {
    frames: [Arc<Packet<Q, R>>; 2],
}

impl<Q, R> Default for PoseQueue<Q, R> {
    fn default() -> Self {
        Self { frames: Default::default() }
    }
}

impl<Q: Send + Sync + 'static, R: Send + Sync + 'static> PoseQueue<Q, R> {
    /// Emit in stable input order, including actors which reuse a resting
    /// pose (`request` returns `None`). Only `solve` runs off-thread. It must
    /// be pure: an in-flight result may also be evaluated on the caller.
    pub fn run(
        &mut self,
        len: usize,
        mut request: impl FnMut(usize) -> Option<Q>,
        solve: fn(&Q) -> R,
        mut emit: impl FnMut(usize, Option<&R>),
    ) {
        let Some(frame) = self.frames.iter_mut().find(|f| Arc::strong_count(f) == 1) else {
            // Never allocate yet another batch if the pool is unavailable.
            for i in 0..len {
                let result = request(i).as_ref().map(solve);
                emit(i, result.as_ref());
            }
            return;
        };
        // Helpers only drop references. There are no weak references.
        let packet = Arc::get_mut(frame).unwrap();
        packet.inputs.clear();
        for i in 0..len {
            if let Some(q) = request(i) {
                packet.inputs.push((i,q));
            }
        }
        let n = packet.inputs.len();
        let help = n >= 16 && rayon::current_num_threads() > 1;
        if help {
            packet.solved.resize_with(n, OnceLock::new);
            for slot in &mut packet.solved {
                slot.take();
            }
            *packet.next.get_mut() = 2;
            for _ in 0..(n/10).min(4) {
                let batch = frame.clone();
                rayon::spawn_fifo(move || loop {
                    let j = batch.next.fetch_add(1, Relaxed);
                    let Some((_,input)) = batch.inputs.get(j) else { break; };
                    let _ = batch.solved[j].set(solve(input));
                });
            }
        }
        let mut j=0;
        for i in 0..len {
            if j>=n || frame.inputs[j].0!=i {
                emit(i, None);
                continue;
            }
            if let Some(result) = help.then(|| frame.solved[j].get()).flatten() {
                emit(i, Some(result));
            } else {
                if help {
                    // An idle pool waking late can skip poses we've emitted.
                    frame.next.fetch_max(j+1, Relaxed);
                }
                let result = solve(&frame.inputs[j].1);
                emit(i, Some(&result));
            }
            j+=1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parked_pool_cannot_delay_or_contaminate_a_later_frame() {
        let mut queue=PoseQueue::<usize, usize>::default();
        let pool=rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let gate=Arc::new(std::sync::Barrier::new(2));
        let worker=gate.clone();
        pool.spawn(move||{worker.wait();worker.wait();});
        gate.wait();
        // Both threads are occupied. Both packets stay in flight until
        // we've checked every result, including the synchronous path.
        let correct=pool.install(|| {
            let mut ok=true;
            for frame in 1..8 {
                let mut count=0;
                queue.run(97, |i| (i%3!=1).then_some(frame*1000+i), |i|3*i, |i,v|{
                    ok &= count == i && v.copied()==(i%3!=1).then_some((frame*1000+i)*3);
                    count+=1;
                });
                ok &= count==97;
            }
            ok
        });
        gate.wait();
        assert!(correct);
    }

    #[test]
    fn reuse_preserves_sparse_display_order_and_freshness() {
        let mut queue=PoseQueue::default();
        for pass in 0..100usize {
            let len=(pass*71)%249;
            let mut poses=Vec::new();
            queue.run(len,|i|(i%7!=0).then_some(pass*256+i), |&i|i, |i,p|{
                assert_eq!(i,poses.len());
                poses.push(p.copied());
            });
            assert_eq!(poses,(0..len).map(|i|(i%7!=0).then_some(pass*256+i)).collect::<Vec<_>>());
        }
    }
}
