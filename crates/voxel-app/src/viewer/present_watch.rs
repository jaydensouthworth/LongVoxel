//! Diagnostic for a present that runs long: which system call the
//! presenting thread is blocked in, and on what. `LV_WATCH_PRESENT=1`
//! starts a second thread that samples `/proc/<pid>/task/<tid>/syscall`
//! once a present has taken longer than 0.4 ms. Linux only; elsewhere
//! it reports nothing.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LATE_US: u64 = 400;

pub(super) struct Watch {
    epoch: Instant,
    /// Microseconds since `epoch` at which the present in progress
    /// began, or 0 when there is none.
    began: Arc<AtomicU64>,
    seen: Arc<Mutex<BTreeMap<String, u32>>>,
    /// The presenting thread's own account at `begin`.
    before: std::cell::Cell<Usage>,
    late: std::cell::RefCell<Vec<String>>,
}

/// CLOCK_MONOTONIC, the thread's time on a processor, its user and
/// system time and its voluntary and involuntary switches.
#[derive(Clone, Copy, Default)]
struct Usage {
    clock: f64,
    ran: f64,
    user: f64,
    system: f64,
    yielded: i64,
    preempted: i64,
}

impl Usage {
    fn now() -> Self {
        let seconds = |clock| {
            let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            unsafe { libc::clock_gettime(clock, &mut t) };
            t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9
        };
        let mut r: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut r) };
        let time = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
        Self {
            clock: seconds(libc::CLOCK_MONOTONIC),
            ran: seconds(libc::CLOCK_THREAD_CPUTIME_ID),
            user: time(r.ru_utime),
            system: time(r.ru_stime),
            yielded: r.ru_nvcsw,
            preempted: r.ru_nivcsw,
        }
    }
}

impl Watch {
    /// Call on the thread which presents.
    pub(super) fn from_env() -> Option<Self> {
        std::env::var_os("LV_WATCH_PRESENT")?;
        let task = std::fs::read_link("/proc/thread-self").ok()?;
        let path = std::path::Path::new("/proc").join(task).join("syscall");
        let epoch = Instant::now();
        let began = Arc::new(AtomicU64::new(0));
        let seen = Arc::new(Mutex::new(BTreeMap::new()));
        let (flag, tally) = (began.clone(), seen.clone());
        std::thread::Builder::new()
            .name("present-watch".into())
            .spawn(move || {
                let mut reported = 0;
                loop {
                    let start = flag.load(Ordering::Relaxed);
                    let now = epoch.elapsed().as_micros() as u64;
                    if start != 0 && start != reported && now > start + LATE_US {
                        reported = start;
                        let call = std::fs::read_to_string(&path).unwrap_or_default();
                        // The present may have returned meanwhile.
                        if flag.load(Ordering::Relaxed) == start {
                            *tally.lock().unwrap().entry(describe(&call)).or_default() += 1;
                        }
                    }
                    std::thread::sleep(Duration::from_micros(40));
                }
            })
            .ok()?;
        Some(Self { epoch, began, seen, before: Default::default(), late: Default::default() })
    }

    pub(super) fn begin(&self) {
        self.before.set(Usage::now());
        let now = (self.epoch.elapsed().as_micros() as u64).max(1);
        self.began.store(now, Ordering::Relaxed);
    }

    pub(super) fn end(&self) {
        self.began.store(0, Ordering::Relaxed);
        let (a, b) = (self.before.get(), Usage::now());
        if b.clock - a.clock > LATE_US as f64 * 1e-6 {
            self.late.borrow_mut().push(format!(
                "at {:.6} for {:.3} ms: on a processor {:.3} ms (user {:.3}, system {:.3}), gave way {} time(s), preempted {}",
                a.clock,
                (b.clock - a.clock) * 1e3,
                (b.ran - a.ran) * 1e3,
                (b.user - a.user) * 1e3,
                (b.system - a.system) * 1e3,
                b.yielded - a.yielded,
                b.preempted - a.preempted,
            ));
        }
    }

    /// One line for each late present, in order.
    pub(super) fn late(&self) -> Vec<String> {
        self.late.borrow().clone()
    }

    /// Each call a late present was found in, with its count.
    pub(super) fn report(&self) -> Vec<(String, u32)> {
        let mut all: Vec<_> = self.seen.lock().unwrap().iter().map(|(k, n)| (k.clone(), *n)).collect();
        all.sort_by(|a, b| b.1.cmp(&a.1));
        all
    }
}

fn describe(call: &str) -> String {
    let mut words = call.split_whitespace();
    let Some(number) = words.next() else {
        return "unknown".into();
    };
    let args: Vec<u64> = words
        .take(6)
        .filter_map(|w| u64::from_str_radix(w.trim_start_matches("0x"), 16).ok())
        .collect();
    let file = |fd: u64| {
        std::fs::read_link(format!("/proc/self/fd/{fd}"))
            .map_or_else(|_| "?".into(), |p| p.to_string_lossy().into_owned())
    };
    match (number, args.as_slice()) {
        ("running", _) => "running in user space".into(),
        // poll and ppoll: the first descriptor of the set. This is our
        // own address space and the thread is asleep inside the call.
        ("7" | "271", [set, count, rest @ ..]) if *set != 0 && *count > 0 => {
            let fd = unsafe { std::ptr::read_volatile(*set as *const i32) };
            let timeout = if number == "7" { rest.first().map_or(0, |t| *t as i32) } else { -2 };
            format!("poll on {} ({count} fd, timeout {timeout})", file(fd as u64))
        }
        ("16", [fd, request, ..]) => format!("ioctl {request:#x} on {}", file(*fd)),
        ("202", [_, op, ..]) => format!("futex op {}", op & 0x7f),
        ("46" | "47" | "0" | "1", [fd, ..]) => format!("syscall {number} on {}", file(*fd)),
        _ => format!("syscall {number}"),
    }
}
