use super::*;

use crate::persistence::ComposerDraftAnnotation;

const COMPOSER_DRAFT_SAVE_DELAY: Duration = Duration::from_millis(250);

impl From<&ComposerAttachment> for crate::persistence::ComposerDraftAttachment {
    fn from(attachment: &ComposerAttachment) -> Self {
        Self {
            path: attachment.path.clone(),
            mention: attachment.mention.clone(),
            name: attachment.name.to_string(),
            is_dir: attachment.is_dir,
            is_image: attachment.is_image,
            blob_reference: attachment.blob_reference.clone(),
            pasted_text_preview: attachment.pasted_text_preview.clone(),
            session_id: attachment.session_id,
        }
    }
}

impl From<crate::persistence::ComposerDraftAttachment> for ComposerAttachment {
    fn from(attachment: crate::persistence::ComposerDraftAttachment) -> Self {
        Self {
            path: attachment.path,
            client_preview_image: None,
            crop: None,
            mention: attachment.mention,
            name: SharedString::from(attachment.name),
            is_dir: attachment.is_dir,
            is_image: attachment.is_image,
            blob_reference: attachment.blob_reference,
            pasted_text_preview: attachment.pasted_text_preview,
            session_id: attachment.session_id,
        }
    }
}

impl From<ComposerAttachment> for MessageAttachment {
    fn from(attachment: ComposerAttachment) -> Self {
        Self {
            path: attachment.path,
            mention: attachment.mention,
            name: attachment.name.to_string(),
            is_dir: attachment.is_dir,
            is_image: attachment.is_image,
            blob_reference: attachment.blob_reference,
            pasted_text_preview: attachment.pasted_text_preview,
            session_id: attachment.session_id,
        }
    }
}

impl From<MessageAttachment> for ComposerAttachment {
    fn from(attachment: MessageAttachment) -> Self {
        Self {
            path: attachment.path,
            client_preview_image: None,
            crop: None,
            mention: attachment.mention,
            name: SharedString::from(attachment.name),
            is_dir: attachment.is_dir,
            is_image: attachment.is_image,
            blob_reference: attachment.blob_reference,
            pasted_text_preview: attachment.pasted_text_preview,
            session_id: attachment.session_id,
        }
    }
}

impl Waku {
    pub(super) fn selected_composer_draft_key(
        &self,
    ) -> Option<crate::persistence::ComposerDraftKey> {
        self.state
            .selected_session
            .and_then(|selected| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == selected)
            })
            .map(crate::persistence::ComposerDraftKey::for_session)
    }

    /// The draft slot the live composer is editing right now. While Big
    /// Picture is open the composer belongs to the overlay's armed target —
    /// a card's session or the standing new-task project — and the overlay
    /// tracks which key it loaded the current text from, because a capture
    /// must file under the outgoing key, not wherever state has moved to.
    /// A deliverable's preview page owns the slot the same way while it
    /// covers the boss chat: its draft keys to the deliverable, not the
    /// chat transcript underneath.
    pub(super) fn composer_draft_key(&self) -> Option<crate::persistence::ComposerDraftKey> {
        if self.big_picture.is_open() {
            return self.big_picture.draft_key;
        }
        if let Some((_, deliverable_id)) = self.live_deliverable_page() {
            return Some(crate::persistence::ComposerDraftKey::Deliverable(
                deliverable_id,
            ));
        }
        self.selected_composer_draft_key()
    }

    /// The session's annotations in draft form: the live transcript set,
    /// every file editor's pins, restored file annotations still waiting on
    /// their editor, and the selected session's plan pins — merged in
    /// creation order like `drain_annotations`. Plan annotations staged on
    /// another session's document stay under that session's own draft key.
    fn composer_draft_annotations(&self) -> Vec<ComposerDraftAnnotation> {
        let mut annotations = self.transcript_selection.annotations.borrow().items.clone();
        for editor in self.right_panel_file_editors.values() {
            annotations.extend(editor.annotations.borrow().items.iter().cloned());
        }
        annotations.extend(self.pending_file_annotations.values().flatten().cloned());
        if let Some(store) = self
            .state
            .selected_session
            .and_then(|id| self.plan_annotations.get(&id))
        {
            annotations.extend(store.borrow().items.iter().cloned());
        }
        annotations.sort_by_key(|annotation| annotation.id);
        annotations.iter().map(Into::into).collect()
    }

    fn rush_composer_draft_key(&self) -> Option<crate::persistence::ComposerDraftKey> {
        let id = self.big_picture.rush_session_id()?;
        let session = self
            .transcript_session()
            .filter(|session| session.id == id)?;
        Some(crate::persistence::ComposerDraftKey::for_session(session))
    }

    /// Build the live composer's draft for `key`. Annotations belong to the
    /// session on screen, so a foreign slot — a Big Picture card or the
    /// overlay's new-task draft — keeps whatever its draft already holds
    /// rather than inheriting the live set.
    pub(super) fn current_composer_draft(
        &self,
        key: Option<crate::persistence::ComposerDraftKey>,
        cx: &App,
    ) -> crate::persistence::ComposerDraft {
        let annotations =
            if let Some(key) = key.filter(|key| Some(*key) == self.rush_composer_draft_key()) {
                // The covered workspace still owns its file editors. Keep the
                // rushed task's file and plan notes in its draft while it is here.
                self.composer_drafts
                    .get(key)
                    .into_iter()
                    .flat_map(|draft| {
                        draft
                            .annotations
                            .iter()
                            .filter(|item| item.file.is_some())
                            .cloned()
                    })
                    .chain(
                        self.transcript_selection
                            .annotations
                            .borrow()
                            .items
                            .iter()
                            .map(Into::into),
                    )
                    .collect()
            } else if key == self.selected_composer_draft_key() {
                self.composer_draft_annotations()
            } else {
                key.and_then(|key| self.composer_drafts.get(key))
                    .map(|draft| draft.annotations.clone())
                    .unwrap_or_default()
            };
        let (text, inline_atoms) = super::composer::composer_draft_content(
            self.composer.read(cx).content(cx),
            &self.composer_inline_atoms,
        );
        crate::persistence::ComposerDraft {
            text,
            attachments: self
                .composer_attachments
                .iter()
                .map(crate::persistence::ComposerDraftAttachment::from)
                .collect(),
            annotations,
            inline_atoms,
        }
    }

    /// Whether the draft behind `key` belongs to an incognito session —
    /// `Session` directly, `NewSession` through the project's live draft.
    /// Incognito draft text is never stored: it would persist on the daemon
    /// past the session's lifetime.
    pub(super) fn draft_key_incognito(&self, key: crate::persistence::ComposerDraftKey) -> bool {
        match key {
            // Deliverables are daemon-published records; their drafts have
            // no incognito context to inherit.
            crate::persistence::ComposerDraftKey::Deliverable(_) => false,
            crate::persistence::ComposerDraftKey::Session(session_id) => {
                self.session_incognito(session_id)
            }
            crate::persistence::ComposerDraftKey::NewSession(project_id) => {
                // Big Picture's untargeted composer files under the pending
                // destination project — when it is flagged incognito the
                // session does not exist yet, but the text is already off
                // the record.
                (self.big_picture.is_open()
                    && self.big_picture.new_task_incognito
                    && self.big_picture.new_task_project == Some(project_id))
                    || self.state.sessions.iter().any(|session| {
                        session.project_id == project_id
                            && !session.has_started()
                            && session.incognito
                    })
            }
        }
    }

    /// Copy the visible composer into its in-memory slot. No I/O happens here;
    /// callers can use this on every real edit and on navigation boundaries.
    /// An incognito draft's text lives only in the mounted composer — leaving
    /// the session drops it rather than stashing it in the draft store.
    pub(super) fn capture_current_composer_draft(&mut self, cx: &App) -> bool {
        let Some(key) = self.composer_draft_key() else {
            return false;
        };
        if self.draft_key_incognito(key) {
            return false;
        }
        let draft = self.current_composer_draft(Some(key), cx);
        self.composer_drafts.set(key, draft)
    }

    pub(super) fn capture_and_save_current_composer_draft(&mut self, cx: &mut Context<Self>) {
        if self.capture_current_composer_draft(cx) {
            self.schedule_composer_draft_save(cx);
        }
    }

    /// A project choice in the composer changes where the current unsent task
    /// will run; it is not ordinary task navigation. Carry its draft into a
    /// blank destination instead of letting session activation clear it.
    pub(super) fn move_composer_draft_after_project_change(
        &mut self,
        source: Option<crate::persistence::ComposerDraftKey>,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = source else {
            return;
        };
        let Some(destination) = self.composer_draft_key() else {
            return;
        };
        if self.composer_drafts.move_to_empty(source, destination) {
            // Draft-use undos track the payload wherever it lands: a
            // carried draft's ⌘Z must pull its text back from the slot it
            // actually lives in now, not the one Use staged it under.
            self.retarget_draft_use_undos(source, destination);
            self.restore_selected_composer_draft(cx);
            self.schedule_composer_draft_save(cx);
        }
    }

    /// The session the composer is drafting into, when it can follow a
    /// project change: unstarted, idle, and not a side chat. One holding a
    /// materialized worktree can't move — the checkout belongs to its
    /// project's repository, so it keeps the select-or-create path.
    fn retargetable_draft(&self) -> Option<Uuid> {
        let (session_id, _) = self.workspace_subject();
        session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| {
                    session.id == session_id
                        && !session.has_started()
                        && !session.is_busy()
                        && !session.is_side_chat()
                        // An unstarted boss-owned session — a queued employee
                        // — is not a draft the composer may retarget.
                        && !self.session_is_boss_managed(session)
                        && !matches!(session.workspace, SessionWorkspace::Worktree { .. })
                })
                .map(|session| session.id)
        })
    }

    pub(super) fn select_project_from_composer(
        &mut self,
        project_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects_page.is_some() {
            // The page mounts no composer, so a pick here can only be a
            // stale event — re-point the page rather than navigate.
            self.switch_projects_page_project(project_id, window, cx);
            return;
        }
        if self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id && project.is_projectless())
        {
            // The switcher's collapsed "No project" row names a destination,
            // not the workspace its project happens to own — a pick means a
            // fresh scratch directory, same as the composer menu's item.
            self.create_projectless_session_from_composer(cx);
            return;
        }
        // A started task's pick rebinds its project outright — the provider
        // hears about the move and the transcript marks it. Big Picture's
        // chip means "destination for new tasks" even when it points at a
        // started task, so it keeps the draft semantics below.
        if !self.big_picture.is_open()
            && let Some(session_id) = self.workspace_subject().0
            && self
                .state
                .sessions
                .iter()
                .any(|session| session.id == session_id && session.has_started())
        {
            self.request_session_project_switch(session_id, project_id, cx);
            return;
        }
        let project_changed = self.workspace_subject().1 != Some(project_id);
        let source = self.composer_draft_key();
        // The composing draft follows the pick — retargeted outright, or
        // collapsed into the draft the destination already holds once the
        // text hand-off below lands.
        let draft_id = self.retargetable_draft().filter(|draft_id| {
            self.state
                .sessions
                .iter()
                .any(|session| session.id == *draft_id && session.project_id != project_id)
        });
        let collapse_draft = draft_id.filter(|draft_id| {
            self.state.sessions.iter().any(|session| {
                session.id != *draft_id
                    && session.project_id == project_id
                    && !session.has_started()
                    && !session.is_side_chat()
                    // An unstarted boss-owned session — a queued employee —
                    // is not a draft the composer's text may collapse into.
                    && !self.session_is_boss_managed(session)
            })
        });
        if let Some(draft_id) = draft_id
            && collapse_draft.is_none()
        {
            // The pick retires a temporary chat's incognito — its text
            // becomes persistable draft state under the destination.
            let retires_temporary_chat = self.is_temporary_chat_draft(draft_id);
            self.retarget_draft_session(draft_id, project_id);
            if retires_temporary_chat {
                self.schedule_composer_draft_save(cx);
            }
        }
        self.select_project(project_id, cx);
        if self.big_picture.is_open() {
            // The composer card's project picker is Big Picture's destination
            // control: the untargeted draft follows the choice.
            self.big_picture.new_task_project = Some(project_id);
            self.sync_big_picture_draft(cx);
        }
        if project_changed && let Some(destination_id) = self.retargetable_draft() {
            let workspace = self.workspace_for_project_draft(project_id);
            let runtime_mode = self.state.runtime_mode_for_project(project_id);
            if let Some(session) = self.state.session_mut(destination_id)
                && session.project_id == project_id
            {
                session.runtime_mode = runtime_mode;
            }
            if self.state.sessions.iter().any(|session| {
                session.id == destination_id
                    && session.project_id == project_id
                    && session.workspace != workspace
            }) {
                self.select_workspace_for(destination_id, workspace, cx);
            }
        }
        self.move_composer_draft_after_project_change(source, cx);
        if let Some(draft_id) = collapse_draft {
            self.remove_session_inner(draft_id, None, false, cx);
        }
    }

    pub(super) fn create_projectless_session_from_composer(&mut self, cx: &mut Context<Self>) {
        let source = self.composer_draft_key();
        // "No project" moves the composing draft like a project switch
        // does — collapsed into the projectless draft already waiting when
        // there is one, retargeted onto the provisioned workspace when
        // there is not.
        let draft_id = self.retargetable_draft();
        let collapse_draft = draft_id.filter(|draft_id| {
            self.reusable_projectless_draft()
                .is_some_and(|reusable| reusable != *draft_id)
        });
        self.create_projectless_session_inner(
            draft_id.filter(|draft_id| collapse_draft != Some(*draft_id)),
            source,
            false,
            cx,
        );
        // Reusing an existing projectless draft resolves synchronously; a
        // freshly provisioned one lands in `create_projectless_session`'s
        // completion, which retargets the overlay there instead.
        if self.big_picture.is_open()
            && let Some(project_id) = self.selected_session().map(|session| session.project_id)
            && self
                .state
                .projects
                .iter()
                .any(|project| project.id == project_id && project.is_projectless())
            && self.big_picture.new_task_project != Some(project_id)
        {
            self.big_picture.new_task_project = Some(project_id);
            self.sync_big_picture_draft(cx);
        }
        if let Some(draft_id) = collapse_draft {
            self.remove_session_inner(draft_id, None, false, cx);
        }
    }

    /// Submission consumes the active draft before a blank session gains a
    /// durable session identity, so its project-scoped text cannot reappear
    /// the next time the user opens New Task.
    pub(super) fn discard_current_composer_draft(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.composer_draft_key() else {
            return;
        };
        if self.composer_drafts.remove(key) {
            self.schedule_composer_draft_save(cx);
        }
    }

    pub(super) fn remove_composer_draft(
        &mut self,
        key: crate::persistence::ComposerDraftKey,
        cx: &mut Context<Self>,
    ) {
        if self.composer_drafts.remove(key) {
            self.schedule_composer_draft_save(cx);
        }
    }

    /// Replace the global input entity with the newly selected task's draft.
    /// The lookup is entirely in memory; attachments carry their cached file
    /// metadata so a session switch never stats their paths.
    pub(super) fn restore_selected_composer_draft(&mut self, cx: &mut Context<Self>) {
        let key = self.composer_draft_key();
        let draft = key
            .and_then(|key| self.composer_drafts.get(key))
            .cloned()
            .unwrap_or_default();
        self.apply_composer_draft(key, draft, cx);
        self.sync_composer_placeholder(cx);
    }

    /// Push a draft into the live composer — text and attachment chips alike.
    /// Annotations rejoin the live set only when `key` is the selected
    /// session's slot: a foreign draft's highlights keep living in the draft
    /// until its session comes on screen.
    pub(super) fn apply_composer_draft(
        &mut self,
        key: Option<crate::persistence::ComposerDraftKey>,
        draft: crate::persistence::ComposerDraft,
        cx: &mut Context<Self>,
    ) {
        let (text, atoms) = super::composer::restore_inline_atoms(&draft.text, &draft.inline_atoms);
        self.composer_attachments = draft
            .attachments
            .into_iter()
            .map(ComposerAttachment::from)
            .collect();
        self.composer_inline_atoms = atoms;
        // An open paste editor's marker offsets belong to the outgoing
        // content — the atoms it edited are gone.
        self.pasted_text_editor = None;
        self.sync_inline_atoms(cx);
        if key.is_some() && key == self.rush_composer_draft_key() {
            let mut annotations = self.transcript_selection.annotations.borrow_mut();
            for note in draft
                .annotations
                .into_iter()
                .filter(|note| note.file.is_none())
            {
                self.annotation_next_id = self.annotation_next_id.max(note.id.saturating_add(1));
                if !annotations.items.iter().any(|item| item.id == note.id) {
                    annotations.items.push(TranscriptAnnotation::from(note));
                }
            }
        } else if key == self.selected_composer_draft_key() {
            self.restore_draft_annotations(draft.annotations);
        }
        self.composer
            .update(cx, |input, cx| input.set_content(text, cx));
        cx.notify();
    }

    /// Load a draft's annotations as the selected session's live set. The
    /// visible transcript items park under their owning session first —
    /// `reset_visible_state` performs the same swap, so a later reset is a
    /// no-op round trip. File annotations whose editor is already on screen
    /// seed its store; the rest wait in `pending_file_annotations` for the
    /// file to open. Plan annotations return to their own session's store —
    /// restored there rather than parked, since no file editor can claim
    /// them.
    fn restore_draft_annotations(&mut self, draft_annotations: Vec<ComposerDraftAnnotation>) {
        let mut items = Vec::new();
        let mut pending: HashMap<String, Vec<TranscriptAnnotation>> = HashMap::new();
        let mut plan: HashMap<Uuid, Vec<TranscriptAnnotation>> = HashMap::new();
        for annotation in draft_annotations {
            self.annotation_next_id = self.annotation_next_id.max(annotation.id.saturating_add(1));
            let annotation = TranscriptAnnotation::from(annotation);
            match &annotation.file {
                Some(file) if file.plan_session.is_some() => {
                    plan.entry(file.plan_session.expect("matched above"))
                        .or_default()
                        .push(annotation);
                }
                Some(file) => pending
                    .entry(file.path.clone())
                    .or_default()
                    .push(annotation),
                None => items.push(annotation),
            }
        }
        {
            let mut annotations = self.transcript_selection.annotations.borrow_mut();
            if let Some(owner) =
                std::mem::replace(&mut self.annotation_session, self.state.selected_session)
            {
                self.transcript_annotations
                    .insert(owner, std::mem::take(&mut annotations.items));
            }
            annotations.items = items;
            annotations.hovered = None;
            annotations.hovered_ref = None;
            annotations.editing = None;
        }
        if let Some(id) = self.state.selected_session {
            self.transcript_annotations.remove(&id);
        }
        for (path, editor) in self.right_panel_file_editors.iter_mut() {
            if let Some(annotations) = pending.remove(path) {
                editor.annotations.borrow_mut().items = annotations;
            }
        }
        // The draft replaces the plan's live set too — the same wholesale
        // swap the transcript and file stores get, so a restore never
        // duplicates pins already staged in the store.
        for (session_id, annotations) in plan {
            let store = self.plan_annotations.entry(session_id).or_default();
            let mut store = store.borrow_mut();
            store.items = annotations;
            store.hovered = None;
            store.editing = None;
        }
        self.pending_file_annotations = pending;
    }

    /// Debounce disk traffic while keeping serialization and filesystem I/O on
    /// the background executor. Generation checks also make detached timers
    /// and out-of-order writes harmless.
    pub(super) fn schedule_composer_draft_save(&mut self, cx: &mut Context<Self>) {
        self.composer_draft_save_generation = self.composer_draft_save_generation.saturating_add(1);
        let generation = self.composer_draft_save_generation;
        cx.spawn(async move |waku, cx| {
            cx.background_executor()
                .timer(COMPOSER_DRAFT_SAVE_DELAY)
                .await;
            let Some((store, drafts)) = waku
                .update(cx, |waku, cx| {
                    if waku.composer_draft_save_generation != generation {
                        return None;
                    }
                    waku.capture_current_composer_draft(cx);
                    Some((
                        waku.composer_draft_store.clone(),
                        waku.composer_drafts.clone(),
                    ))
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { store.save(drafts, generation) })
                .await;
            if let Err(error) = result {
                eprintln!("could not save composer drafts: {error}");
            }
        })
        .detach();
    }
}
