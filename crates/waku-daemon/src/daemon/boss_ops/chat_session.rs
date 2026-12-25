//! Chat session open and clear. Retired runtime teardown follows the locked state change.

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

    pub(super) fn clear_boss_chat_and_retire_sessions(&self) -> anyhow::Result<BossResult> {
        let (result, retired) = self.boss.with_operation_lock(|| self.clear_boss_chat())?;
        // Retired runtime teardown parks on the event-pump gate,
        // so it runs after the operation lock dropped — same
        // posture the reconciler takes for rotated chats.
        for id in retired {
            if let Err(error) = self.remove_session(id) {
                eprintln!("Boss chat clear could not remove session {id}: {error:#}");
            }
        }
        Ok(result)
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
