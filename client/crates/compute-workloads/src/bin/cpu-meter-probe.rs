//! Fixed CPU qualification workload. Two seconds of sleep or four busy threads.
use std::{
    env,
    hint::black_box,
    thread,
    time::{Duration, Instant},
};
fn main() -> anyhow::Result<()> {
    let seconds = Duration::from_secs(2);
    match env::args().nth(1).as_deref() {
        Some("idle") => thread::sleep(seconds),
        Some("busy") => {
            let end = Instant::now() + seconds;
            thread::scope(|s| {
                for i in 1..=4 {
                    s.spawn(move || {
                        let mut x = i as u64;
                        while Instant::now() < end {
                            for _ in 0..1000 {
                                x = black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                            }
                        }
                    });
                }
            });
        }
        Some("watchdog") => thread::sleep(Duration::from_secs(240)),
        _ => anyhow::bail!("unknown qualification mode"),
    };
    Ok(())
}
