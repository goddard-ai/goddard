use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use parking_lot::Mutex;

use super::{AppSettings, AppState, write_app_file};

pub(super) struct AppFileSnapshot {
    pub(super) settings: Option<AppSettings>,
    pub(super) state: Option<AppState>,
}

type Completion = Receiver<io::Result<()>>;

struct AppFileSave {
    snapshot: AppFileSnapshot,
    completion: Option<Sender<io::Result<()>>>,
}

/// Owns the order of desktop file writes, including explicit checkpoints.
/// Only queued routine snapshots can be replaced. A checkpoint always
/// completes after earlier writes and before any later write starts.
pub(super) struct AppFileWriter {
    pending: Arc<Mutex<VecDeque<AppFileSave>>>,
    wake: Sender<()>,
}

impl AppFileWriter {
    pub(super) fn new(settings_path: PathBuf, state_path: PathBuf) -> io::Result<Self> {
        let pending = Arc::new(Mutex::new(VecDeque::<AppFileSave>::new()));
        let worker_pending = pending.clone();
        let (wake, work) = bounded(1);
        std::thread::Builder::new()
            .name("desktop-state-writer".into())
            .spawn(move || {
                let mut settings_fingerprint = 0;
                let mut state_fingerprint = 0;
                while work.recv().is_ok() {
                    loop {
                        let save = worker_pending.lock().pop_front();
                        let Some(save) = save else { break };
                        let AppFileSnapshot { settings, state } = save.snapshot;
                        let result = (|| {
                            if let Some(settings) = settings {
                                write_app_file(
                                    &settings,
                                    &settings_path,
                                    &mut settings_fingerprint,
                                )?;
                            }
                            if let Some(state) = state {
                                write_app_file(&state, &state_path, &mut state_fingerprint)?;
                            }
                            Ok(())
                        })();
                        if let Some(completion) = save.completion {
                            let _ = completion.send(result);
                        } else if let Err(error) = result {
                            eprintln!("could not checkpoint desktop state: {error}");
                        }
                    }
                }
            })?;
        Ok(Self { pending, wake })
    }

    pub(super) fn submit(
        &self,
        snapshot: AppFileSnapshot,
        wait: bool,
    ) -> io::Result<Option<Completion>> {
        let (completion, receiver) = if wait {
            let (sender, receiver) = bounded(1);
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };
        {
            let mut pending = self.pending.lock();
            // Every routine request is a full snapshot for this window.
            if !wait && pending.back().is_some_and(|save| save.completion.is_none()) {
                pending.pop_back();
            }
            pending.push_back(AppFileSave {
                snapshot,
                completion,
            });
        }
        match self.wake.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => Ok(receiver),
            Err(TrySendError::Disconnected(())) => {
                Err(io::Error::other("desktop state writer stopped"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{PersistedState, read_app_state_file};

    #[test]
    fn durable_app_checkpoint_follows_pending_stream_saves() {
        let directory =
            std::env::temp_dir().join(format!("waku-app-writer-{}", uuid::Uuid::new_v4()));
        let state_path = directory.join("state.json");
        let writer = AppFileWriter::new(directory.join("app.json"), state_path.clone()).unwrap();
        let mut state = PersistedState::empty().app_state();

        let deferred_selection = uuid::Uuid::new_v4();
        state.selected_session = Some(deferred_selection);
        writer
            .submit(
                AppFileSnapshot {
                    settings: None,
                    state: Some(state.clone()),
                },
                false,
            )
            .unwrap();

        let checkpoint_selection = uuid::Uuid::new_v4();
        state.selected_session = Some(checkpoint_selection);
        writer
            .submit(
                AppFileSnapshot {
                    settings: None,
                    state: Some(state),
                },
                true,
            )
            .unwrap()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(
            read_app_state_file(&state_path).unwrap().selected_session,
            Some(checkpoint_selection)
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
