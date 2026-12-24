//! Project-scoped saved drafts and their composer picker.

use super::composer::ComposerCard;
use gpui::{Anchor, KeyBinding, actions, anchored, deferred};

use super::*;
use crate::persistence::{ComposerDraft, ComposerDraftKey, SavedDraft};

/// Cap on kept undo records — each holds a full draft payload.
const DRAFT_UNDO_CAP: usize = 16;

actions!(waku_draft_picker, [DeleteSavedDraft, UndoDraftDeletion]);

pub fn init(cx: &mut App) {
    let picker = Some("DraftPicker > TextInput");
    cx.bind_keys([
        // ⌘Z outside a field (or inside one whose own undo history is spent)
        // resolves to the same `Undo` action text fields dispatch — the
        // workspace handler below claims it to restore a used draft.
        KeyBinding::new("secondary-z", Undo, Some("Workspace")),
        KeyBinding::new("up", SelectPreviousEntry, Some("DraftReady > TextInput")),
        KeyBinding::new("up", SelectPreviousEntry, picker),
        KeyBinding::new("down", SelectNextEntry, picker),
        KeyBinding::new("enter", ConfirmEntry, picker),
        KeyBinding::new("backspace", DeleteSavedDraft, picker),
        KeyBinding::new("delete", DeleteSavedDraft, picker),
        KeyBinding::new(
            "secondary-z",
            UndoDraftDeletion,
            Some("DraftDeletionPending > TextInput"),
        ),
        KeyBinding::new("escape", DismissMenu, picker),
    ]);
}

pub(super) enum DraftUndo {
    Use(DraftUseUndo),
    Delete { saved: SavedDraft, index: usize },
}

/// What one draft-landing operation staged, kept so ⌘Z can hand it all
/// back: the payload applied to the composer's slot, the saved draft entry
/// when one was consumed or parked, and what the slot held before.
pub(super) struct DraftUseUndo {
    kind: DraftUndoKind,
    /// What `key`'s slot holds right after the operation — the draft a Use
    /// staged, the text a Create parked, or the prompt a restore loaded.
    /// ⌘Z acts only while the slot still holds exactly this.
    applied: ComposerDraft,
    /// The list entry a Use consumed or a Create parked. A recent-prompt
    /// restore owns no saved draft row, so it carries none.
    saved: Option<SavedDraft>,
    index: usize,
    key: ComposerDraftKey,
    previous: Option<ComposerDraft>,
}

enum DraftUndoKind {
    Pick,
    PickSideChat(Uuid),
    Create,
    /// "Restore recent prompt" staged its pick into the slot — nothing
    /// returns to a list; ⌘Z just hands the previous payload back.
    RestorePrompt,
}

impl DraftUseUndo {
    /// The record a recent-prompt restore leaves: no list row, just the
    /// applied payload and what the slot held before it.
    pub(super) fn prompt_restore(
        key: ComposerDraftKey,
        applied: ComposerDraft,
        previous: Option<ComposerDraft>,
    ) -> Self {
        Self {
            kind: DraftUndoKind::RestorePrompt,
            applied,
            saved: None,
            index: 0,
            key,
            previous,
        }
    }
}

impl Waku {
    // ── Create ─────────────────────────────────────────────────────────────

    /// "Create draft": park the live composer's payload as a saved draft and
    /// empty the composer.
    pub(super) fn create_saved_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.composer_draft_key() else {
            self.show_toast(tr!("drafts.no_composer"));
            cx.notify();
            return;
        };
        let draft = self.current_composer_draft(Some(key), cx);
        if draft.is_empty() {
            self.show_toast(tr!("drafts.nothing_to_save"));
            cx.notify();
            return;
        }
        let Some(project_id) = self.composer_draft_project() else {
            self.show_toast(tr!("drafts.no_composer"));
            cx.notify();
            return;
        };
        let saved = SavedDraft {
            id: Uuid::new_v4(),
            target: key.into(),
            project_id,
            draft: draft.clone(),
            created_at: unix_time(),
            hidden: false,
        };
        self.draft_picker = None;
        self.state.saved_drafts.insert(0, saved.clone());
        // Persist the parked copy before clearing the live composer. If this
        // write fails, leave the full payload in place for recovery.
        if !self.save() {
            self.state.saved_drafts.retain(|draft| draft.id != saved.id);
            cx.notify();
            return;
        }
        self.push_draft_use_undo(DraftUseUndo {
            kind: DraftUndoKind::Create,
            applied: draft.clone(),
            saved: Some(saved),
            index: 0,
            key,
            previous: Some(draft),
        });
        // Clear the slot before the composer so the debounced autosave can't
        // file the payload back under the composer key on its next pass.
        self.composer_drafts.remove(key);
        self.apply_composer_draft(Some(key), ComposerDraft::default(), cx);
        self.schedule_composer_draft_save(cx);
        self.show_success_toast(tr!("drafts.saved_toast"));
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The project the composer's draft slot belongs to — the store the
    /// badge counts and `create_saved_draft` files under — falling back
    /// to the sidebar's selected project the same way it always has.
    fn composer_draft_project(&self) -> Option<Uuid> {
        self.composer_draft_key()
            .and_then(|key| match key {
                ComposerDraftKey::NewSession(project_id) => Some(project_id),
                // A deliverable page covers its boss chat, so the selected
                // session's project is the slot's own.
                ComposerDraftKey::Deliverable(_) => {
                    self.selected_session().map(|session| session.project_id)
                }
                ComposerDraftKey::Session(session_id) => self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(|session| session.project_id),
            })
            .or(self.state.selected_project)
    }

    /// Whether drafts filed under `project_id` belong to the shared "No
    /// project" store every projectless task draws from. A draft whose
    /// project is already gone counts too: an ordinary project's parked
    /// drafts die with their row through `remove_project_drafts`, so an
    /// orphan can only come from a projectless or temporary row.
    fn no_project_draft_store(&self, project_id: Uuid) -> bool {
        self.state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .is_none_or(Project::is_projectless)
    }

    pub(super) fn push_draft_use_undo(&mut self, undo: DraftUseUndo) {
        self.push_draft_undo(DraftUndo::Use(undo));
    }

    fn push_draft_undo(&mut self, undo: DraftUndo) {
        self.draft_undos.push(undo);
        if self.draft_undos.len() > DRAFT_UNDO_CAP {
            self.draft_undos.remove(0);
        }
    }

    /// Keep ⌘Z records pointing at a moved payload: a draft carry
    /// relocates the slot the content lives in, so records staged under
    /// `source` follow it to `destination`.
    pub(super) fn retarget_draft_use_undos(
        &mut self,
        source: ComposerDraftKey,
        destination: ComposerDraftKey,
    ) {
        for undo in self.draft_undos.iter_mut() {
            if let DraftUndo::Use(undo) = undo
                && undo.key == source
            {
                undo.key = destination;
            }
        }
    }

    /// A removed project takes its parked drafts with it, including any
    /// ⌘Z-undoable Use records that could still hand one back.
    pub(super) fn remove_project_drafts(&mut self, project_id: Uuid) {
        self.draft_picker = None;
        self.state
            .saved_drafts
            .retain(|draft| draft.project_id != project_id);
        self.draft_undos.retain(|undo| {
            let saved = match undo {
                DraftUndo::Use(undo) => undo.saved.as_ref(),
                DraftUndo::Delete { saved, .. } => Some(saved),
            };
            saved.is_none_or(|saved| saved.project_id != project_id)
        });
    }

    pub(super) fn undo_draft_use_action(
        &mut self,
        _: &Undo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let undo = match self.draft_undos.pop() {
            Some(DraftUndo::Use(undo)) => undo,
            Some(DraftUndo::Delete { saved, index }) => {
                let id = saved.id;
                let insert_at = index.min(self.state.saved_drafts.len());
                self.state.saved_drafts.insert(insert_at, saved);
                if self.save() {
                    self.refresh_draft_picker(Some(id));
                } else {
                    let saved = self.state.saved_drafts.remove(insert_at);
                    self.push_draft_undo(DraftUndo::Delete { saved, index });
                }
                cx.notify();
                return;
            }
            None => return,
        };
        self.draft_picker = None;
        if matches!(undo.kind, DraftUndoKind::RestorePrompt) {
            // The prompt stays in the history — nothing re-enters a list.
            // Hand the slot back only while it still holds exactly what the
            // restore put there; text typed since is the user's, not ours
            // to move.
            if self.composer_drafts.get(undo.key) == Some(&undo.applied) {
                match undo.previous {
                    Some(previous) => {
                        self.composer_drafts.set(undo.key, previous);
                    }
                    None => {
                        self.composer_drafts.remove(undo.key);
                    }
                }
                if self.composer_draft_key() == Some(undo.key) {
                    self.restore_selected_composer_draft(cx);
                }
                self.schedule_composer_draft_save(cx);
            }
            cx.notify();
            return;
        }
        if matches!(undo.kind, DraftUndoKind::Create) {
            let Some(saved) = undo.saved else { return };
            // Restore only if the composer slot is still empty; later typing
            // belongs to the user and must not be overwritten by Undo.
            if self
                .composer_drafts
                .get(undo.key)
                .is_none_or(ComposerDraft::is_empty)
            {
                self.state.saved_drafts.retain(|draft| draft.id != saved.id);
                self.composer_drafts.set(undo.key, saved.draft.clone());
                if self.composer_draft_key() == Some(undo.key) {
                    self.apply_composer_draft(Some(undo.key), saved.draft, cx);
                    let focus = self.composer_focus(cx);
                    window.focus(&focus, cx);
                }
            }
            self.schedule_composer_draft_save(cx);
            self.save();
            cx.notify();
            return;
        }
        let index = undo.index.min(self.state.saved_drafts.len());
        let applied = undo.applied;
        if let Some(saved) = undo.saved {
            self.state.saved_drafts.insert(index, saved);
        }
        if let DraftUndoKind::PickSideChat(id) = undo.kind {
            // Side chat fields live outside the main draft store. Never clear
            // the main composer just because both point at the same task.
            if let Some(chat) = self.side_chat_composers.get_mut(&id) {
                let (text, atoms) = composer::composer_draft_content(
                    chat.composer.read(cx).content(cx),
                    &chat.atoms,
                );
                if text == applied.text
                    && atoms == applied.inline_atoms
                    && chat
                        .attachments
                        .iter()
                        .map(crate::persistence::ComposerDraftAttachment::from)
                        .eq(applied.attachments)
                {
                    chat.atoms.clear();
                    chat.attachments.clear();
                    chat.composer.update(cx, |field, cx| field.clear(cx));
                    self.sync_side_chat_atoms(id, cx);
                }
            }
            self.save();
            cx.notify();
            return;
        }
        // Hand the slot back only while it still holds exactly what Use put
        // there — text the user has typed since is theirs, not ours to move.
        if self.composer_drafts.get(undo.key) == Some(&applied) {
            match undo.previous {
                Some(previous) => {
                    self.composer_drafts.set(undo.key, previous);
                }
                None => {
                    self.composer_drafts.remove(undo.key);
                }
            }
            if self.composer_draft_key() == Some(undo.key) {
                self.restore_selected_composer_draft(cx);
            }
        }
        self.schedule_composer_draft_save(cx);
        self.save();
        cx.notify();
    }

    /// The circular composer badge beside the access control: the visible
    /// draft count for the card's own store — its project's, or the
    /// shared one "No project" tasks draw from. Absent at zero, and
    /// while the composer holds a draft of its own.
    pub(super) fn render_drafts_count_button(
        &self,
        controls: &composer::ComposerControls,
        surface: &composer::ComposerCard,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if count == 0 {
            return None;
        }
        let theme = Theme::current(cx);
        let click = surface.clone();
        let keyboard = surface.clone();
        let focus = self.transcript_control_focus(controls.chip_id("drafts-count").to_string(), cx);
        Some(
            div()
                .id(controls.chip_id("drafts-count"))
                .track_focus(&focus)
                .tab_index(0)
                .tab_stop(true)
                .h(px(18.0))
                .flex_none()
                .when(count >= 10, |element| element.px_1())
                .when(count < 10, |element| element.w(px(18.0)))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .bg(theme.overlay_strong)
                .hover(|element| element.bg(theme.overlay))
                .active(|element| element.opacity(0.8))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .child(
                    div()
                        .text_size(sp(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(count.to_string()),
                )
                .tooltip(Tooltip::text(tr!("drafts.view_tooltip")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_draft_picker(&click, false, window, cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.open_draft_picker(&keyboard, false, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .into_any_element(),
        )
    }
}

/// Snapshot identities on open. The saved payload stays in the store until
/// confirmation, even when the highlighted row scrolls out of view.
pub(super) struct DraftPicker {
    surface: ComposerCard,
    key: ComposerDraftKey,
    hidden: bool,
    rows: Vec<(usize, Uuid)>,
    selected: usize,
    list: ListState,
    scrollbar: Rc<ScrollbarState>,
    _blur: Subscription,
}

impl Waku {
    pub(super) fn available_drafts(
        &self,
        surface: &ComposerCard,
        hidden: bool,
    ) -> impl DoubleEndedIterator<Item = (usize, &SavedDraft)> {
        let side = matches!(surface, ComposerCard::SideChat { .. });
        let project = if side {
            self.surface_project_id(surface)
        } else {
            self.composer_draft_project()
        };
        let shared = project.is_some_and(|id| self.no_project_draft_store(id));
        self.state.saved_drafts.iter().enumerate().filter(move |(_, draft)| {
            draft.hidden == hidden
                // A side chat has no file or plan annotation store.
                && (!side || draft.draft.annotations.is_empty())
                && (Some(draft.project_id) == project || (shared && self.no_project_draft_store(draft.project_id)))
        })
    }

    pub(super) fn view_composer_drafts(
        &mut self,
        hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_mounted() && !self.big_picture.is_open() {
            return;
        }
        let surface = match self.last_focused_composer_target() {
            model_picker::ModelPickerTarget::SideChat(session_id) => ComposerCard::SideChat {
                session_id,
                composer: self.side_chat_composers[&session_id].composer.clone(),
            },
            _ => ComposerCard::Main,
        };
        self.open_draft_picker(&surface, hidden, window, cx);
    }

    fn draft_slot_empty(&self, surface: &ComposerCard, key: ComposerDraftKey, cx: &App) -> bool {
        match surface {
            ComposerCard::Main => {
                self.composer.read(cx).content(cx).is_empty()
                    && self.current_composer_draft(Some(key), cx).is_empty()
                    && !self.voice_scratchpad_sendable()
            }
            ComposerCard::SideChat {
                session_id,
                composer,
            } => {
                composer.read(cx).content(cx).is_empty()
                    && !self.side_chat_has_staged_content(*session_id)
            }
        }
    }

    fn open_draft_picker(
        &mut self,
        surface: &ComposerCard,
        hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.attachment_draft_key(surface) else {
            return;
        };
        if !self.draft_slot_empty(surface, key, cx) {
            return;
        }
        let rows: Vec<_> = self
            .available_drafts(surface, hidden)
            .rev()
            .map(|(index, draft)| (index, draft.id))
            .collect();
        let Some(selected) = rows.len().checked_sub(1) else {
            return;
        };
        let focus = self.surface_composer(surface).read(cx).focus();
        window.focus(&focus, cx);
        self.draft_picker = Some(DraftPicker {
            surface: surface.clone(),
            key,
            selected,
            hidden,
            list: ListState::new(rows.len(), ListAlignment::Bottom, px(160.)),
            scrollbar: ScrollbarState::new(),
            rows,
            _blur: cx.on_blur(&focus, window, |this, _, cx| this.dismiss_draft_picker(cx)),
        });
        cx.notify();
    }

    fn dismiss_draft_picker(&mut self, cx: &mut Context<Self>) {
        self.draft_picker = None;
        cx.notify();
    }

    fn step_draft_picker(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.draft_picker else {
            return;
        };
        let next = picker.selected.saturating_add_signed(delta);
        if next >= picker.rows.len() {
            self.dismiss_draft_picker(cx);
            return;
        }
        picker.selected = next;
        picker.list.scroll_to_reveal_item(next);
        cx.notify();
    }

    fn delete_selected_draft(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = &self.draft_picker else {
            return;
        };
        let Some(&(index, id)) = picker.rows.get(picker.selected) else {
            return;
        };
        if self.attachment_draft_key(&picker.surface) != Some(picker.key)
            || !self
                .available_drafts(&picker.surface, picker.hidden)
                .any(|(i, draft)| i == index && draft.id == id)
        {
            return;
        }
        let saved = self.state.saved_drafts.remove(index);
        if self.save() {
            self.push_draft_undo(DraftUndo::Delete { saved, index });
            self.refresh_draft_picker(None);
        } else {
            self.state.saved_drafts.insert(index, saved);
        }
        cx.notify();
    }

    fn refresh_draft_picker(&mut self, selected_id: Option<Uuid>) {
        let Some(mut picker) = self.draft_picker.take() else {
            return;
        };
        picker.rows = self
            .available_drafts(&picker.surface, picker.hidden)
            .rev()
            .map(|(index, draft)| (index, draft.id))
            .collect();
        picker.selected = picker
            .rows
            .iter()
            .position(|&(_, id)| Some(id) == selected_id)
            .unwrap_or_else(|| picker.selected.min(picker.rows.len().saturating_sub(1)));
        picker.list.reset(picker.rows.len());
        if !picker.rows.is_empty() {
            picker.list.scroll_to_reveal_item(picker.selected);
        }
        self.draft_picker = Some(picker);
    }

    fn pick_draft(&mut self, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.draft_picker.take() else {
            return;
        };
        cx.notify();
        let key = picker.key;
        let Some(&(index, id)) = picker.rows.get(row.unwrap_or(picker.selected)) else {
            return;
        };
        if self.attachment_draft_key(&picker.surface) != Some(key)
            || !self.draft_slot_empty(&picker.surface, key, cx)
            || !self
                .available_drafts(&picker.surface, picker.hidden)
                .any(|(i, draft)| i == index && draft.id == id)
        {
            return;
        }
        let saved = self.state.saved_drafts.remove(index);
        let draft = saved.draft.clone();
        let input = self.surface_composer(&picker.surface);
        let kind = match picker.surface {
            ComposerCard::Main => DraftUndoKind::Pick,
            ComposerCard::SideChat { session_id, .. } => DraftUndoKind::PickSideChat(session_id),
        };
        self.push_draft_use_undo(DraftUseUndo {
            kind,
            applied: draft.clone(),
            previous: None,
            saved: Some(saved),
            index,
            key,
        });
        match picker.surface {
            ComposerCard::Main => {
                self.composer_drafts.set(key, draft.clone());
                self.apply_composer_draft(Some(key), draft, cx);
                self.schedule_composer_draft_save(cx);
            }
            ComposerCard::SideChat { session_id, .. } => {
                let (text, atoms) =
                    composer::restore_inline_atoms(&draft.text, &draft.inline_atoms);
                let chat = self.side_chat_composers.get_mut(&session_id).unwrap();
                chat.atoms = atoms;
                chat.attachments = draft
                    .attachments
                    .into_iter()
                    .map(ComposerAttachment::from)
                    .collect();
                self.sync_side_chat_atoms(session_id, cx);
                input.update(cx, |input, cx| input.set_content(text, cx));
            }
        }
        self.save();
        window.focus(&input.read(cx).focus(), cx);
    }

    pub(super) fn with_draft_picker(
        &self,
        card: Div,
        surface: &ComposerCard,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(picker) = self.draft_picker.as_ref().filter(|picker| {
            self.surface_composer(surface) == self.surface_composer(&picker.surface)
                && self.attachment_draft_key(surface) == Some(picker.key)
        }) else {
            let surface = surface.clone();
            return card.key_context("DraftReady").on_action(cx.listener(
                move |this, _: &SelectPreviousEntry, window, cx| {
                    this.open_draft_picker(&surface, false, window, cx);
                },
            ));
        };
        let Some(bounds) = self
            .surface_ui(surface)
            .and_then(|ui| ui.card_bounds_cell().get())
        else {
            return card;
        };
        let theme = Theme::current(cx);
        let anchor = point(bounds.origin.x, bounds.origin.y - px(6.));
        let height = (sp(56.).to_pixels(window.rem_size()) * picker.rows.len() as f32)
            .min(px(276.))
            .min((anchor.y - px(52.)).max(px(0.)));
        let entity = cx.entity().downgrade();
        let can_undo_deletion = matches!(self.draft_undos.last(), Some(DraftUndo::Delete { .. }));
        let navigation_hint_min_width = if can_undo_deletion {
            px(535.)
        } else {
            px(450.)
        };
        let header = div()
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(sp(12.))
            .text_color(theme.text_secondary)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(if picker.hidden {
                        tr!("command_palette.hidden_drafts")
                    } else {
                        tr!("drafts.title")
                    }),
            )
            .child(picker.rows.len().to_string())
            .child(div().flex_1())
            .when(!picker.rows.is_empty(), |header| {
                header.child("⌫").child(tr!("common.delete"))
            })
            .when(can_undo_deletion, |header| {
                header
                    .child(if cfg!(target_os = "macos") {
                        "⌘Z"
                    } else {
                        "Ctrl+Z"
                    })
                    .child(tr!("common.undo"))
            })
            .when(bounds.size.width > navigation_hint_min_width, |header| {
                header
                    .child(icon("icons/arrow-up.svg", 13., theme.text_secondary))
                    .child(icon("icons/arrow-down.svg", 13., theme.text_secondary))
                    .child(tr!("command_palette.hint_select"))
                    .child(div().ml_2().child("Enter"))
                    .child(tr!("drafts.menu.use"))
                    .child(div().ml_2().child("Esc"))
                    .child(tr!("common.close"))
            });
        let panel = div()
            .occlude()
            .w(bounds.size.width)
            .p(px(5.))
            .rounded(px(14.))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.raised)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_draft_picker(cx)))
            .child(header)
            .child(
                div()
                    .relative()
                    .h(height)
                    .child(
                        list(picker.list.clone(), move |index, _, cx| {
                            entity
                                .update(cx, |this, cx| this.draft_picker_row(index, cx))
                                .unwrap_or_else(|_| div().into_any_element())
                        })
                        .size_full(),
                    )
                    .child(scrollbar::vertical(&picker.list, &picker.scrollbar)),
            );
        let context = if can_undo_deletion {
            "DraftPicker DraftDeletionPending"
        } else {
            "DraftPicker"
        };
        card.key_context(context)
            .on_action(cx.listener(|this, _: &DeleteSavedDraft, _, cx| {
                this.delete_selected_draft(cx);
            }))
            .on_action(cx.listener(|this, _: &UndoDraftDeletion, window, cx| {
                this.undo_draft_use_action(&Undo, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &SelectPreviousEntry, _, cx| this.step_draft_picker(-1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectNextEntry, _, cx| this.step_draft_picker(1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ConfirmEntry, window, cx| this.pick_draft(None, window, cx)),
            )
            .on_action(cx.listener(|this, _: &DismissMenu, _, cx| this.dismiss_draft_picker(cx)))
            .child(
                deferred(
                    anchored()
                        .position(anchor)
                        .anchor(Anchor::BottomLeft)
                        .child(panel),
                )
                .with_priority(crate::ui::menu::MENU_PAINT_PRIORITY),
            )
    }

    fn draft_picker_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.draft_picker else {
            return div().into_any_element();
        };
        let Some(saved) = picker.rows.get(row).and_then(|&(index, id)| {
            self.state
                .saved_drafts
                .get(index)
                .filter(|saved| saved.id == id)
        }) else {
            return div().into_any_element();
        };
        let theme = Theme::current(cx);
        let selected = picker.selected == row;
        let draft = &saved.draft;
        let preview = if !draft.text.trim().is_empty() {
            let mut chars = draft.text.trim().chars();
            let mut preview: String = chars
                .by_ref()
                .take(512)
                .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
                .collect();
            if chars.next().is_some() {
                preview.push('…');
            }
            preview
        } else if draft.attachments.is_empty() {
            if draft.annotations.len() == 1 {
                tr!("annotations.count_one")
            } else {
                tr!("annotations.count_many", count = draft.annotations.len())
            }
        } else {
            super::recent_prompts::recent_prompt_label(draft)
        };
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == saved.project_id)
            .filter(|project| !project.is_projectless());
        let project_name = project
            .map(Project::display_name)
            .unwrap_or_else(|| tr!("project.no_project_name"));
        let project_icon = if self.is_remote_project(saved.project_id) {
            "icons/server.svg"
        } else {
            "icons/folder.svg"
        };
        div()
            .id(("draft-picker-row", row))
            .w_full()
            .h(sp(56.))
            .px(px(10.))
            .rounded(px(9.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(sp(2.))
            .when(selected, |row| row.bg(theme.focus_highlight()))
            .when(!selected, |row| row.hover(|s| s.bg(theme.overlay)))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(sp(14.))
                    .line_height(sp(19.))
                    .text_color(theme.text)
                    .child(preview),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(sp(12.))
                    .line_height(sp(16.))
                    .text_color(theme.text_secondary)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().flex_none().child(icon(
                                project_icon,
                                12.,
                                theme.text_secondary,
                            )))
                            .child(div().min_w_0().truncate().child(project_name)),
                    )
                    .child(div().flex_none().whitespace_nowrap().child(format_time_ago(
                        unix_time().saturating_sub(saved.created_at),
                    ))),
            )
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(
                cx.listener(move |this, _, window, cx| this.pick_draft(Some(row), window, cx)),
            )
            .into_any_element()
    }
}
