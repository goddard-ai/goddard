//! Keep short stalls visible between the minute-spaced full stats samples.
//! No process walks, shell commands, task locks or disk logging on a healthy tick.
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::System;
use waku_protocol::{RequestPoolSample, RequestTimingSample};

#[cfg(target_os = "macos")]
mod macos;

const INTERVAL: Duration = Duration::from_secs(2);
const HISTORY: usize = 6;
const LOG_CAP: u64 = 8 * 1024 * 1024;
const WAIT_MS: u64 = 1_000;
const SLOW_MS: u64 = 5_000;

pub(super) fn start(path: PathBuf, boot: String) {
    if let Err(error) = std::thread::Builder::new()
        .name("waku-slowdowns".into())
        .spawn(move || {
            let mut system = System::new();
            let mut recorder = Recorder::default();
            system.refresh_cpu_usage();
            loop {
                std::thread::sleep(INTERVAL);
                let machine = Machine::sample(&mut system, path.parent().unwrap_or(Path::new(".")));
                if recorder.observe(machine, crate::server::request_pool_snapshot()) {
                    let incident = Incident {
                        boot: &boot,
                        samples: &recorder.history,
                    };
                    if let Err(error) = super::append_json_line(&path, &incident, LOG_CAP) {
                        eprintln!("could not record daemon slowdown: {error}");
                    }
                }
            }
        })
    {
        eprintln!("could not start daemon slowdown sampler: {error}");
    }
}

#[derive(Serialize)]
struct Incident<'a> {
    boot: &'a str,
    samples: &'a VecDeque<Sample>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    at_ms: u64,
    machine: Machine,
    pools: BTreeMap<String, Activity>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Activity {
    workers: u32,
    oldest_waiting_ms: u64,
    queued: BTreeMap<String, u32>,
    new_rejections: u64,
    active: Vec<RequestTimingSample>,
    completed: Vec<RequestTimingSample>,
}

#[derive(Default)]
struct PoolState {
    // Workers can finish out of submission order. A high-water mark would
    // miss an old slow job that finally finished behind newer fast jobs.
    recent: HashSet<u64>,
    slow_running: HashSet<u64>,
    waiting: bool,
    rejected: u64,
}

#[derive(Default)]
struct Recorder {
    pools: BTreeMap<String, PoolState>,
    history: VecDeque<Sample>,
    pending: bool,
    cooldown: usize,
    subprocess_stalls: u64,
}

impl Recorder {
    fn observe(&mut self, machine: Machine, pools: BTreeMap<String, RequestPoolSample>) -> bool {
        let stalls = machine.subprocesses.slow_waits + machine.subprocesses.slow_holds;
        self.pending |= stalls > self.subprocess_stalls;
        self.subprocess_stalls = stalls;
        let mut activity = BTreeMap::new();
        for (name, pool) in pools {
            let previous = self.pools.entry(name.clone()).or_default();
            let mut completed = pool.recent_slow;
            let recent = completed.iter().map(|job| job.sequence).collect();
            completed.retain(|job| !previous.recent.contains(&job.sequence));
            previous.recent = recent;
            let new_rejections = pool.rejected.saturating_sub(previous.rejected);
            previous.rejected = pool.rejected;
            let waiting = pool.oldest_waiting_ms >= WAIT_MS;
            // Long polls and remote conversations can legitimately hold a worker.
            // Queue delays and rejections still matter in these pools.
            let expected_wait = matches!(name.as_str(), "long-control" | "notification-poll");
            let slow = |job: &RequestTimingSample| {
                let wait = job.admission_ms.saturating_add(job.queue_ms);
                wait >= WAIT_MS || (!expected_wait && wait.saturating_add(job.worker_ms) >= SLOW_MS)
            };
            let running: HashSet<_> = pool
                .active
                .iter()
                .filter(|job| slow(job))
                .map(|job| job.sequence)
                .collect();
            self.pending |= new_rejections > 0
                || (waiting && !previous.waiting)
                || !running.is_subset(&previous.slow_running)
                || completed.iter().any(slow);
            previous.slow_running = running;
            previous.waiting = waiting;

            if pool.queued > 0
                || new_rejections > 0
                || !pool.active.is_empty()
                || !completed.is_empty()
            {
                activity.insert(
                    name,
                    Activity {
                        workers: pool.workers,
                        oldest_waiting_ms: pool.oldest_waiting_ms,
                        queued: pool
                            .commands
                            .into_iter()
                            .filter_map(|(name, command)| {
                                (command.queued > 0).then_some((name, command.queued))
                            })
                            .collect(),
                        new_rejections,
                        active: pool.active,
                        completed,
                    },
                );
            }
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(Sample {
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            machine,
            pools: activity,
        });
        // Coalesce bursts, but always flush before a pending incident ages out.
        self.cooldown = self.cooldown.saturating_sub(1);
        if self.pending && self.cooldown == 0 {
            self.pending = false;
            self.cooldown = HISTORY - 1;
            return true;
        }
        false
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Machine {
    cpu_percent: f32,
    logical_cpus: usize,
    load_one_minute: f64,
    memory_bytes: u64,
    available_bytes: u64,
    swap_used_bytes: u64,
    subprocesses: crate::subprocess::Activity,
    data_dir_stat_us: Option<u64>,
    #[cfg(target_os = "macos")]
    memory_pressure_level: Option<i32>,
    #[cfg(target_os = "macos")]
    disk: Option<macos::DiskCounters>,
}

impl Machine {
    fn sample(system: &mut System, data_dir: &Path) -> Self {
        system.refresh_cpu_usage();
        system.refresh_memory();
        let started = Instant::now();
        // Measure a real metadata lookup on the volume holding the database.
        // This includes cache hits and is not a synthetic disk benchmark.
        let data_dir_stat_us = data_dir
            .metadata()
            .ok()
            .map(|_| started.elapsed().as_micros() as u64);
        Self {
            cpu_percent: system.global_cpu_usage(),
            logical_cpus: system.cpus().len(),
            load_one_minute: System::load_average().one,
            memory_bytes: system.total_memory(),
            available_bytes: system.available_memory(),
            swap_used_bytes: system.used_swap(),
            subprocesses: crate::subprocess::activity(),
            data_dir_stat_us,
            #[cfg(target_os = "macos")]
            memory_pressure_level: macos::pressure(),
            #[cfg(target_os = "macos")]
            disk: macos::disk_counters(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(sequence: u64, worker_ms: u64) -> RequestTimingSample {
        RequestTimingSample {
            sequence,
            operation: "refreshSessionHistory".into(),
            at_ms: 100,
            admission_ms: 0,
            queue_ms: 0,
            worker_ms,
            phase: None,
            phase_ms: None,
            completed_phases_ms: BTreeMap::new(),
            outcome: None,
        }
    }

    fn tick(recorder: &mut Recorder, name: &str, pool: &RequestPoolSample) -> bool {
        recorder.observe(
            Machine::default(),
            BTreeMap::from([(name.to_owned(), pool.clone())]),
        )
    }

    #[test]
    fn slowdowns_preserve_context_and_coalesce_rejections_without_replaying_stale_events() {
        let mut recorder = Recorder::default();
        let mut pool = RequestPoolSample::default();
        pool.active.push(job(1, 4999));
        assert!(!tick(&mut recorder, "provider-history", &pool));
        pool.active[0].worker_ms = 5000;
        assert!(tick(&mut recorder, "provider-history", &pool));
        assert_eq!(
            recorder.history[0].pools["provider-history"].active[0].worker_ms,
            4999
        );
        pool.rejected = 1;
        for _ in 1..HISTORY - 1 {
            assert!(!tick(&mut recorder, "provider-history", &pool));
        }
        assert!(tick(&mut recorder, "provider-history", &pool));
        assert!(
            recorder
                .history
                .iter()
                .any(|sample| sample.pools["provider-history"].new_rejections == 1)
        );
        for _ in 0..20 {
            assert!(!tick(&mut recorder, "provider-history", &pool));
        }
        assert_eq!(recorder.history.len(), HISTORY);
    }

    #[test]
    fn background_subprocess_stalls_trigger_even_without_a_pooled_request() {
        let mut recorder = Recorder::default();
        let sample = || {
            let mut machine = Machine::default();
            machine.subprocesses.slow_holds = 1;
            machine
        };
        assert!(recorder.observe(sample(), BTreeMap::new()));
        for _ in 0..HISTORY {
            assert!(!recorder.observe(sample(), BTreeMap::new()));
        }
    }

    #[test]
    fn a_long_poll_is_normal_but_admission_and_queue_delays_are_not() {
        let mut recorder = Recorder::default();
        let mut pool = RequestPoolSample::default();
        pool.active.push(job(3, 60_000));
        assert!(!tick(&mut recorder, "notification-poll", &pool));
        pool.active[0].admission_ms = 700;
        pool.active[0].queue_ms = 300;
        assert!(tick(&mut recorder, "notification-poll", &pool));
    }

    #[test]
    fn a_slow_completion_between_ticks_is_captured_once_even_out_of_order() {
        let mut recorder = Recorder::default();
        let mut pool = RequestPoolSample::default();
        pool.recent_slow.push(job(2, 350));
        assert!(!tick(&mut recorder, "turn-checkpoint", &pool));
        pool.recent_slow.push(job(1, 18000));
        assert!(tick(&mut recorder, "turn-checkpoint", &pool));
        for _ in 0..10 {
            assert!(!tick(&mut recorder, "turn-checkpoint", &pool));
        }
    }
}
