//! How long each thing the app polls takes, in microseconds per call.
//!
//!   cargo run --release -p utilify-core --example bench_poll
use std::time::Instant;
use utilify_core::sensors::{CPU_AVERAGE_ID, SensorReader};

/// CPU time this process has used so far (user + system), in seconds.
fn cpu() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `u` is a live rusage.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    s(u.ru_utime) + s(u.ru_stime)
}

fn time(name: &str, n: u32, mut f: impl FnMut()) {
    f();
    let (t, c) = (Instant::now(), cpu());
    for _ in 0..n {
        f();
    }
    println!(
        "{name:<34} {:>9.1} us wall {:>9.1} us cpu",
        t.elapsed().as_secs_f64() * 1e6 / n as f64,
        (cpu() - c) * 1e6 / n as f64
    );
}

fn main() {
    time("net::read_interfaces", 200, || {
        let _ = utilify_core::net::read_interfaces();
    });
    time("disk::read_root", 20, || {
        let _ = utilify_core::disk::read_root();
    });
    time("power::try_read", 20, || {
        let _ = utilify_core::power::try_read();
    });
    if let Ok(smc) = utilify_smc::Smc::open() {
        time("fans::read (all fans)", 50, || {
            let _ = utilify_core::fans::read(&smc);
        });
    }
    let mut reader = SensorReader::new();
    let only = [CPU_AVERAGE_ID.to_string()];
    time("sensors read_only(cpu average)", 20, || {
        let _ = reader.read_only(&only);
    });
    time("sensors read (all)", 10, || {
        let _ = reader.read();
    });
    time("awake::idle_time", 50, || {
        let _ = utilify_core::awake::idle_time();
    });
}
