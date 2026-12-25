//! The busiest processes on Linux, out of `/proc/<pid>/stat` alone, compared
//! as the app compares the status script's (`sbm_parser::top_procs`).
//!
//! Not through `sysinfo`, which opens four files for each process at every
//! sample: that was most of what the agent cost the machine it watches.

use std::fs::File;
use std::io::Read;

use sbm_parser::top_procs::top_between;
use sbm_parser::types::{Memory, ProcSample, ProcTicks, TopProcess};

/// `PF_KTHREAD` of the `flags` field: a thread of the kernel's own.
const KERNEL_THREAD: u64 = 0x0020_0000;

pub struct State {
    page: u64,
    /// The first sample has nothing to take a difference from.
    prev: Option<ProcSample>,
}

impl State {
    pub fn new() -> Self {
        // SAFETY: takes a constant and touches no memory of ours.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Self { page: u64::try_from(page).ok().filter(|&p| p > 0).unwrap_or(4096), prev: None }
    }
}

pub fn sample(state: &mut State, mem: Option<&Memory>) -> Vec<TopProcess> {
    let cur = read(state.page);
    let top = state.prev.as_ref().map(|prev| top_between(prev, &cur, mem)).unwrap_or_default();
    state.prev = Some(cur);
    top
}

fn read(page: u64) -> ProcSample {
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let (total_ticks, cores) = sbm_parser::top_procs::machine_ticks(&stat);
    let mut procs = Vec::new();
    let mut buf = Vec::with_capacity(1024);
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        buf.clear();
        // Gone since the directory was read, or hidden by `hidepid`.
        let Ok(mut file) = File::open(format!("/proc/{pid}/stat")) else { continue };
        if file.read_to_end(&mut buf).is_err() {
            continue;
        }
        procs.extend(parse(pid, &String::from_utf8_lossy(&buf), page));
    }
    ProcSample { total_ticks, cores, procs }
}

/// One `/proc/<pid>/stat`. The name is between the first `(` and the last
/// `)`: it may hold either. `None` for a kernel thread.
fn parse(pid: u32, stat: &str, page: u64) -> Option<ProcTicks> {
    let (_, rest) = stat.split_once('(')?;
    let (command, rest) = rest.rsplit_once(')')?;
    // proc_pid_stat(5) numbers the fields from 1, the name being 2.
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    let field = |n: usize| fields.get(n - 3)?.parse::<u64>().ok();
    let (flags, utime, stime, rss) = (field(9)?, field(14)?, field(15)?, field(24)?);
    let command = command.trim();
    if command.is_empty() || flags & KERNEL_THREAD != 0 {
        return None;
    }
    Some(ProcTicks { pid, command: command.to_string(), ticks: utime.saturating_add(stime), rss_bytes: rss.saturating_mul(page) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_name_whatever_is_in_it() {
        let line = "812 (tmux: (1) x) S 1 812 812 0 -1 4194560 900 0 3 0 120 45 0 0 20 0 1 0 5000 8000000 700 \
                    18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0";
        let p = parse(812, line, 4096).unwrap();
        assert_eq!(p, ProcTicks { pid: 812, command: "tmux: (1) x".into(), ticks: 165, rss_bytes: 700 * 4096 });
        // A thread of the kernel's, and a line cut short.
        assert!(parse(2, &line.replace("4194560", "2129984"), 4096).is_none());
        assert!(parse(812, "812 (sh) S 1 812", 4096).is_none());
        assert!(parse(812, "", 4096).is_none());
    }

    /// Its ticks rather than its place among the busiest: the machine may have
    /// busier ones.
    #[test]
    fn a_process_that_spins_gains_ticks() {
        let mut state = State::new();
        assert!(sample(&mut state, None).is_empty(), "nothing to take a difference from");
        let mut child = std::process::Command::new("sh").args(["-c", "while :; do :; done"]).spawn().unwrap();
        let mut seen = Vec::new();
        let mut top = Vec::new();
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            top = sample(&mut state, None);
            let procs = &state.prev.as_ref().unwrap().procs;
            seen.extend(procs.iter().find(|p| p.pid == child.id()).cloned());
            if seen.last().is_some_and(|last| last.ticks > seen[0].ticks)
                && top.iter().any(|p| p.cpu_percent > 0.0)
            {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        let last = seen.last().expect("the process was read");
        assert!(last.ticks > seen[0].ticks, "{last:?}");
        assert!(last.rss_bytes > 0, "{last:?}");
        assert!(top.iter().any(|p| p.cpu_percent > 0.0), "{top:?}");
    }
}
