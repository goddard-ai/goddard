//! Reproducible synthetic contention probe; never opens application data.
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use waku_boss::BossService;
use waku_protocol::model::{
    ActivityItem, ActivityKind, AgentSession, MessageRole, ProviderKind, TranscriptBlock,
};
use waku_protocol::transcript::TranscriptWindowTarget;
use waku_store::persistence::{PersistedState, StateStore};

fn main() -> anyhow::Result<()> {
    let rounds: usize = std::env::args()
        .nth(1)
        .map(|arg| arg.parse())
        .transpose()?
        .unwrap_or(100);
    anyhow::ensure!(
        (1..=10_000).contains(&rounds),
        "rounds must be between 1 and 10000"
    );
    let history: Option<usize> = std::env::args().nth(2).map(|arg| arg.parse()).transpose()?;
    if let Some(history) = history {
        anyhow::ensure!(
            (2..=100_000).contains(&history),
            "initial transcript entries must be between 2 and 100000"
        );
    }
    let root = std::env::temp_dir().join(format!(
        "goddard-persistence-probe-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&root)?;
    let result = (|| -> anyhow::Result<()> {
        if let Some(history) = history {
            return transcript_probe(&root, rounds, history);
        }
        let path = root.join("app.db");
        let initializer = StateStore::daemon(path.clone());
        let mut template = PersistedState::fresh(root.clone());
        initializer.save(&mut template)?;
        let project = template.projects[0].clone();
        let boss = Arc::new(BossService::open_database(root.join("boss"), path.clone())?);
        let barrier = Arc::new(Barrier::new(3));
        let started = Instant::now();
        let mut workers = Vec::new();
        for lane in 0..3 {
            let path = path.clone();
            let project = project.clone();
            let boss = boss.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || -> anyhow::Result<()> {
                let store = StateStore::daemon(path);
                let mut state = PersistedState::empty();
                state.projects.push(project.clone());
                let mut session = AgentSession::new(project.id, ProviderKind::Codex);
                session.boss_managed = lane == 1;
                session.begin_turn("synthetic persistence workload");
                let id = session.id;
                state.push_session(session);
                barrier.wait();
                for _ in 0..rounds {
                    match lane {
                        0 => {
                            state
                                .session_mut(id)
                                .unwrap()
                                .push_message(MessageRole::Assistant, "synthetic response chunk");
                            store.save(&mut state)?;
                        }
                        1 => {
                            state
                                .session_mut(id)
                                .unwrap()
                                .push_message(MessageRole::Assistant, "synthetic shared change");
                            let batch = store.save_batch(&mut state);
                            boss.set_session_id_with(id, &mut store.session_commit(&batch))?;
                            state.unmark_sessions_dirty(&batch.dirty_ids);
                        }
                        _ => boss.set_session_id(uuid::Uuid::new_v4())?,
                    }
                }
                Ok(())
            }));
        }
        let mut failure = None;
        for worker in workers {
            let result = worker
                .join()
                .map_err(|_| anyhow::anyhow!("persistence worker panicked"))
                .and_then(|result| result);
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "workload": "three concurrent workers: transcript, shared session/Boss, standalone Boss",
                "rounds_per_worker": rounds,
                "elapsed_ms": started.elapsed().as_secs_f64()*1000.0,
                "metrics": waku_base::persistence_metrics::snapshot(),
            }))?
        );
        Ok(())
    })();
    std::fs::remove_dir_all(&root)?;
    result
}

fn transcript_probe(root: &std::path::Path, rounds: usize, history: usize) -> anyhow::Result<()> {
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.to_owned());
    let id = state.sessions[0].id;
    let session = state.session_mut(id).expect("synthetic task");
    let turn = session.begin_turn("synthetic long transcript");
    for entry in 1..history {
        if entry % 10 == 0 {
            let mut activity = ActivityItem::new(
                Some(format!("synthetic-{entry}")),
                ActivityKind::Command,
                "synthetic command".to_owned(),
                None,
                true,
            );
            activity.output = Some("synthetic tool output\n".repeat(128));
            session.transcript_blocks.push(TranscriptBlock {
                after_message: session.messages.len(),
                turn_id: Some(turn),
                activities: vec![activity],
            });
        } else {
            session.push_message(MessageRole::Assistant, "synthetic response chunk");
        }
    }
    let mut competing = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
    competing.begin_turn("synthetic concurrent save");
    competing.push_message(MessageRole::Assistant, "synthetic concurrent response");
    state.push_session(competing.clone());
    store.save(&mut state)?;

    let mut append = Vec::with_capacity(rounds);
    let mut edit = Vec::with_capacity(rounds);
    let mut clean_window = Vec::with_capacity(rounds);
    let mut dirty_window = Vec::with_capacity(rounds);
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| -> anyhow::Result<()> {
        let competitor = scope.spawn(|| -> anyhow::Result<()> {
            barrier.wait();
            for _ in 0..rounds {
                competing.messages.last_mut().unwrap().content.push('.');
                store.write_landing_receipt_batch(store.landing_receipt_batch(&competing))?;
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        });
        barrier.wait();
        let read = || {
            store.read_transcript_window(id, &TranscriptWindowTarget::Latest, 48, 32 * 1024, None)
        };
        for _ in 0..rounds {
            let started = Instant::now();
            state
                .session_mut(id)
                .unwrap()
                .push_message(MessageRole::Assistant, "synthetic streaming reply");
            store.save(&mut state)?;
            append.push(started.elapsed());

            let started = Instant::now();
            edit_tail(&mut state, id);
            store.save(&mut state)?;
            edit.push(started.elapsed());

            let started = Instant::now();
            anyhow::ensure!(read()?.is_some(), "missing synthetic transcript");
            clean_window.push(started.elapsed());

            let started = Instant::now();
            edit_tail(&mut state, id);
            let batch = store.transcript_read_batch(&mut state, id).unwrap();
            state.unmark_sessions_dirty(&batch.dirty_ids);
            store.write_batch(&batch)?;
            anyhow::ensure!(read()?.is_some(), "missing synthetic transcript");
            dirty_window.push(started.elapsed());
        }
        competitor
            .join()
            .map_err(|_| anyhow::anyhow!("competing writer panicked"))??;
        Ok(())
    })?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "initial_entries": history,
            "rounds": rounds,
            "append": latency(append),
            "edit_tail": latency(edit),
            "clean_window": latency(clean_window),
            "dirty_window": latency(dirty_window),
            "metrics": waku_base::persistence_metrics::snapshot(),
        }))?
    );
    Ok(())
}

fn edit_tail(state: &mut PersistedState, id: uuid::Uuid) {
    let message = state.session_mut(id).unwrap().messages.last_mut().unwrap();
    message.streaming = true;
    message.content.push('.');
}

fn latency(mut samples: Vec<Duration>) -> serde_json::Value {
    samples.sort_unstable();
    let at =
        |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1].as_micros() as u64;
    serde_json::json!({"p50_us": at(50), "p95_us": at(95)})
}
