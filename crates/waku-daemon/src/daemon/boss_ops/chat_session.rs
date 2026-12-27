//! Boss Chat uses a stable task projection for navigation and composer settings.
//! Only request coordinators run providers.

use super::*;
use waku_protocol::boss::BossResult;

impl WakuBackend {
    pub(super) fn open_boss_chat(
        &self,
        provider: ProviderKind,
        model: Option<String>,
        mode: crate::model::RuntimeMode,
    ) -> anyhow::Result<BossResult> {
        self.boss.with_operation_lock(|| {
            self.recover_archived_active_boss_chat()?;
            let (identity, boss_session_id) = self.boss.identity_and_session();
            let mut project = Project::from_path(self.boss.owned_workspace()?);
            project.id = identity.id;
            project.name = "Boss".into();
            enum Step {
                /// The row already names the boss project and its local
                /// workspace — nothing to persist, so the reply ships
                /// the list projection and the client keeps the detail
                /// it holds or hydrates it through the ordinary path.
                Ready(AgentSession),
                /// The row's project or workspace drifted; repair it so
                /// a stored detail blob cannot resurrect the stale
                /// values on the next hydrate.
                Repair(Uuid),
                /// No boss chat yet — create it.
                Create,
            }
            let step = {
                let mut state = self.task_state.lock();
                if let Some(existing) = state
                    .projects
                    .iter_mut()
                    .find(|entry| entry.id == project.id)
                {
                    *existing = project.clone();
                } else {
                    state.projects.push(project.clone());
                }
                match boss_session_id.and_then(|id| {
                    state
                        .sessions
                        .iter()
                        .find(|session| session.id == id)
                        .map(|session| (id, session))
                }) {
                    Some((_, session))
                        if session.project_id == project.id
                            && session.workspace == SessionWorkspace::default() =>
                    {
                        Step::Ready(session.list_projection())
                    }
                    Some((id, _)) => Step::Repair(id),
                    None => Step::Create,
                }
            };
            match step {
                Step::Ready(session) => Ok(BossResult::Session {
                    session: Box::new(session),
                    project: Box::new(project),
                }),
                Step::Repair(id) => {
                    // Drift is the rare path — hydrate on the store's
                    // own connection off the state lock, then merge
                    // and persist under it.
                    let mut session = {
                        let state = self.task_state.lock();
                        state
                            .sessions
                            .iter()
                            .find(|session| session.id == id)
                            .cloned()
                    };
                    if let Some(session) = session.as_mut() {
                        self.task_store.hydrate(session)?;
                    }
                    let mut state = self.task_state.lock();
                    let Some(existing) = state.sessions.iter_mut().find(|session| session.id == id)
                    else {
                        // The row vanished mid-open — create the chat.
                        drop(state);
                        return self.create_boss_chat_session(
                            project,
                            identity.name,
                            provider,
                            model,
                            mode,
                        );
                    };
                    if let Some(session) = session
                        && !existing.detail_loaded
                        && session.detail_loaded
                    {
                        crate::persistence::apply_session_detail(existing, session);
                    }
                    existing.project_id = project.id;
                    existing.workspace = SessionWorkspace::default();
                    let session = existing.list_projection();
                    state.mark_session_dirty(id);
                    self.task_store.save(&mut state)?;
                    Ok(BossResult::Session {
                        session: Box::new(session),
                        project: Box::new(project),
                    })
                }
                Step::Create => {
                    self.create_boss_chat_session(project, identity.name, provider, model, mode)
                }
            }
        })
    }

    /// Creates the boss's chat session and records it on the boss document.
    /// `BossOperation::Open` reaches this when the document names no session
    /// or the row it names is gone. The fresh session is returned whole —
    /// it is detail-complete the moment it exists.
    fn create_boss_chat_session(
        &self,
        project: Project,
        title: String,
        provider: ProviderKind,
        model: Option<String>,
        mode: crate::model::RuntimeMode,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::BossResult;
        let mut session = AgentSession::new(project.id, provider);
        session.model = model;
        session.runtime_mode = mode;
        session.title = title;
        session.agent_rename_allowed = false;
        session.boss_managed = true;
        let id = session.id;
        {
            let mut state = self.task_state.lock();
            state.push_session(session.clone());
            if self.boss.uses_database() {
                let batch = self.task_store.save_batch(&mut state);
                let mut host = self.task_store.session_commit(&batch);
                if let Err(error) = self.boss.set_session_id_with(id, &mut host) {
                    state.sessions.retain(|session| session.id != id);
                    state.unmark_sessions_dirty(&std::collections::HashSet::from([id]));
                    return Err(error);
                }
                state.unmark_sessions_dirty(&batch.dirty_ids);
            } else {
                self.task_store.save(&mut state)?;
                self.boss.set_session_id(id)?;
            }
        }
        if self.boss.uses_database() {
            self.boss.notify_session_commit();
        }
        self.wake_summon_queue();
        Ok(BossResult::Session {
            session: Box::new(session),
            project: Box::new(project),
        })
    }
}

impl WakuBackend {
    pub(in crate::daemon) fn ensure_coordinator_available(&self, id: Uuid) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.boss.is_boss(id),
            "Boss Chat cannot run a provider or issue commands"
        );
        let state = self.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| anyhow::anyhow!("coordinator session unavailable"))?;
        anyhow::ensure!(
            session.archived_at.is_none(),
            "coordinator session archived"
        );
        Ok(())
    }

    pub(in crate::daemon) fn clear_boss_chat(&self) -> anyhow::Result<BossResult> {
        self.boss.clear_chat()?;
        Ok(BossResult::State {
            state: self.boss.document(),
        })
    }

    pub(in crate::daemon) fn message_landed(&self, session_id: Uuid, message_id: Uuid) -> bool {
        self.try_message_landed(session_id, message_id)
            .unwrap_or_else(|error| {
                eprintln!("Could not check notification receipt: {error:#}");
                true
            })
    }

    pub(in crate::daemon) fn try_message_landed(
        &self,
        session_id: Uuid,
        message_id: Uuid,
    ) -> anyhow::Result<bool> {
        if self.boss.is_boss(session_id)
            && (self.boss.chat_prompt_status(message_id).is_some()
                || self.boss.chat_stream_contains(message_id)
                || self.boss.chat_event_has_no_appearance(message_id))
        {
            return Ok(true);
        }
        let mut state = self.task_state.lock();
        let Some(session) = state.session_mut(session_id) else {
            return Ok(false);
        };
        self.task_store.hydrate(session)?;
        Ok(session.queued_messages.iter().any(|m| m.id == message_id)
            || session.messages.iter().any(|m| m.id == message_id))
    }
    pub(in crate::daemon) fn recover_archived_active_boss_chat(&self) -> anyhow::Result<()> {
        let (identity, active) = self.boss.identity_and_session();
        let Some(active) = active else {
            return Ok(());
        };
        let mut state = self.task_state.lock();
        let Some(session) = state.session_mut(active) else {
            return Ok(());
        };
        if session.archived_at.is_none() {
            return Ok(());
        }
        self.task_store.hydrate(session)?;
        anyhow::ensure!(
            session.boss_managed && session.project_id == identity.id && session.planning.is_none(),
            "active Boss pointer does not name a Boss chat"
        );
        let archived_at = session.archived_at;
        let updated_at = session.updated_at;
        session.archived_at = None;
        session.updated_at = session.updated_at.max(crate::model::unix_time());
        state.mark_session_dirty(active);
        if let Err(error) = self.task_store.save(&mut state) {
            if let Some(session) = state.session_mut(active) {
                session.archived_at = archived_at;
                session.updated_at = updated_at;
            }
            state.mark_session_dirty(active);
            return Err(error.into());
        }
        eprintln!("recovered archived active Boss chat {active}");
        Ok(())
    }
}
