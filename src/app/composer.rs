use super::annotations::{
    annotation_bubble_content, annotation_display_content, annotation_prompt_prefix,
};
use super::model_picker::{
    FavoriteModelDrag, FavoriteModelDragView, ModelPickerPanel, ModelPickerTarget,
    PickerGranularity, PickerRow, PickerRowSpec, PickerSection, PolicyRowId, favorite_chord_index,
    model_picker_empty_state, model_picker_panel, model_picker_row_body, model_picker_row_shell,
    model_picker_state, model_picker_subtitle, open_settings_page_from_picker,
    picker_lists_provider, picker_provider_rail_item, picker_row_section, picker_rows,
    picker_section_rail_item, picker_selected_row_index, policy_row_parts,
    supports_reasoning_default_reset,
};
use super::*;
use crate::ui::ActivationExt;
use crate::ui::style::{Card, DesktopStyle};
use waku_client::friends::{TransferDirection, TransferInfo, TransferStatus};

use anyhow::Context as _;
use base64::Engine as _;
use gpui::{AnyView, KeyBinding};

use crate::input::Clear;
use crate::persistence::ComposerDraftKey;

mod paste_classification;

/// Group on the session column's hitbox: the composer card reads it through
/// `group_drag_over` so it lights up wherever over the column an OS file drag
/// is held, and the column itself accepts the drop for the same staging.
pub(super) const SESSION_DROP_GROUP: &str = "session-file-drop";

/// A collapsed text paste past this size stops being an inline atom and is
/// stored as a durable `.txt` blob instead — a real file attachment the agent
/// opens itself, rather than a block of bytes folded into every draft sync.
const PASTED_TEXT_FILE_BYTES: usize = 64 * 1024;
const PASTED_TEXT_FILE_NAME: &str = "paste.txt";
const WIREFRAME_FEEDBACK_LABEL: &str = "Wireframe feedback";

pub(super) fn configure_paste_submit(
    input: &mut ComposerInput,
    state: &PersistedState,
    cx: &mut Context<ComposerInput>,
) {
    let parser = state
        .composer_paste_submit_enabled
        .then(|| paste_submit_parser(&state.composer_paste_submit_word));
    input.set_paste_submit_parser(parser, cx);
}

fn paste_submit_parser(words: &str) -> impl for<'a> Fn(&'a str) -> Option<&'a str> + use<> {
    let mut markers: Vec<String> = words
        .split(',')
        .map(str::trim)
        .filter_map(|word| {
            let mut chars = word.chars();
            let first = chars.next()?;
            let sentence_case = format!("{}{}", first.to_uppercase(), chars.as_str());
            let with_period = format!("{sentence_case}.");
            Some([word.to_owned(), sentence_case, with_period])
        })
        .flatten()
        .collect();
    // A phrase wins over an alias that matches only its last word.
    markers.sort_unstable_by_key(|marker| std::cmp::Reverse(marker.len()));
    move |text| {
        let text = text.trim_end();
        markers
            .iter()
            .filter_map(|marker| text.strip_suffix(marker.as_str()))
            .find(|prefix| prefix.is_empty() || prefix.ends_with(char::is_whitespace))
            .map(str::trim_end)
    }
}

const DOUBLE_CHECK_PROMPT: &str = "Double check the parent task's current position. Read its relevant transcript and identify the strongest reasonable challenge to its assumptions, reasoning, or conclusion. Be cordial but firm, specific, and fair. If the human holds a strong belief, acknowledge its importance and apologize briefly if the challenge may feel uncomfortable; then explore the disagreement thoughtfully and respectfully without dismissing the belief. Distinguish evidence from interpretation, concede sound points, and explain what would change your mind. If the parent agent can be messaged, send it one focused challenge and consider its reply. Otherwise, present the challenge here. Do not edit files or take other actions beyond reading and this discussion. If there is no clear position yet, ask the human what they want checked.";

/// Key context the pasted-text editor card declares, so Escape reaches it
/// as an action whether the field or the card's own controls hold focus.
pub(super) const PASTED_TEXT_CONTEXT: &str = "PastedText";

/// The open pasted-text editor: which atom's text the floating field
/// carries, and the focus to hand back when it closes.
#[derive(Clone, Debug)]
pub(super) struct PastedTextEditor {
    /// The atom's marker byte offset — reseated by [`Waku::remap_inline_atoms`]
    /// while the editor is open.
    pub marker: usize,
    pub previous_focus: Option<FocusHandle>,
}

/// Bind the editor card's own keys — the same role the annotation card's
/// binding fills: without it, Escape under the card would fall through to
/// the root context's `CancelTurn` and kill a running turn.
pub fn init(cx: &mut App) {
    crate::ui::project_picker::init(cx);
    cx.bind_keys([KeyBinding::new(
        "escape",
        DismissMenu,
        Some(PASTED_TEXT_CONTEXT),
    )]);
}

/// How much of a paste its chip's hover preview shows.
const PASTED_TEXT_PREVIEW_CHARS: usize = 200;

/// One inline atom folded into the composer — the payload its
/// [`INLINE_ATOM_MARKER`] sentinel stands for. `marker` is the marker's
/// byte offset in the field's content, reseated by [`remap_marker_seats`]
/// after every [`ComposerSplice`]; deleting the marker deletes the atom.
/// Atoms stay ordered by marker offset — the order they appear in the text.
#[derive(Clone, Debug)]
pub(super) struct ComposerInlineAtom {
    pub marker: usize,
    pub kind: ComposerAtomKind,
    /// Renewed when the payload changes; offsets alone cannot identify a paste.
    pub revision: Uuid,
    pub paste_category: Option<String>,
}

/// What an atom's marker stands for — and what it splices to on submit.
#[derive(Clone, Debug)]
pub(super) enum ComposerAtomKind {
    /// A collapsed paste: the raw text, spliced back verbatim.
    PastedText(String),
    /// A session reference: spliced to the `[session ...]` token.
    SessionRef {
        session_id: Uuid,
        title: SharedString,
    },
    /// A non-session reference — a project, boss persona, deliverable,
    /// memory bucket or document, or automation — spliced to its
    /// `[kind "name" (key: target)]` token.
    Ref(ComposerRef),
}

/// A non-session reference atom's payload: `kind` tags the token and picks
/// the chip glyph, `name` is the chip label, and `target` the handle the
/// token names — a project's absolute path, a persona, deliverable, or
/// automation's id, a memory bucket's id, a boss file's `memory/` path.
#[derive(Clone, Debug)]
pub(super) struct ComposerRef {
    pub kind: waku_protocol::model::AtomRefKind,
    pub name: SharedString,
    pub target: SharedString,
    /// The row's trailing detail — a path tail or purpose — never part of
    /// the token.
    pub detail: SharedString,
}

impl ComposerInlineAtom {
    /// What the marker substitutes to in the painted text — mention-style.
    pub(super) fn label(&self) -> String {
        match &self.kind {
            ComposerAtomKind::PastedText(text) => {
                let lines = text.lines().count();
                let category = self.paste_category.as_deref().unwrap_or("Pasted text");
                if lines > 1 {
                    format!("{category} ({lines} lines)")
                } else {
                    category.to_owned()
                }
            }
            ComposerAtomKind::SessionRef { title, .. } => session_atom_label(title),
            ComposerAtomKind::Ref(reference) => session_atom_label(&reference.name),
        }
    }

    /// What the marker splices to in the provider-facing prompt.
    pub(super) fn payload(&self) -> String {
        match &self.kind {
            ComposerAtomKind::PastedText(text) => text.trim().to_owned(),
            ComposerAtomKind::SessionRef { session_id, title } => session_token(*session_id, title),
            ComposerAtomKind::Ref(reference) => ref_token(reference),
        }
    }

    /// The session this atom references, when it is one.
    pub(super) fn session_id(&self) -> Option<Uuid> {
        match &self.kind {
            ComposerAtomKind::SessionRef { session_id, .. } => Some(*session_id),
            ComposerAtomKind::PastedText(_) | ComposerAtomKind::Ref(_) => None,
        }
    }

    /// The icon the atom's chip opens with — the same glyph the matching
    /// attachment chip carries.
    pub(super) fn icon(&self) -> &'static str {
        match &self.kind {
            ComposerAtomKind::PastedText(_) => crate::input::ATOM_PASTED_ICON,
            ComposerAtomKind::SessionRef { .. } => crate::input::ATOM_SESSION_ICON,
            ComposerAtomKind::Ref(reference) => crate::input::atom_ref_icon(reference.kind),
        }
    }

    fn clipboard_atom(&self) -> waku_ui::clipboard::ClipboardAtom {
        use waku_ui::clipboard::ClipboardAtom;
        match &self.kind {
            ComposerAtomKind::PastedText(text) => ClipboardAtom::PastedText {
                text: text.clone(),
                category: self.paste_category.clone(),
            },
            ComposerAtomKind::SessionRef { session_id, title } => ClipboardAtom::SessionRef {
                session_id: *session_id,
                title: title.to_string(),
            },
            ComposerAtomKind::Ref(reference) => ClipboardAtom::Reference {
                kind: reference.kind,
                name: reference.name.to_string(),
                target: reference.target.to_string(),
            },
        }
    }

    fn from_clipboard(marker: usize, atom: &waku_ui::clipboard::ClipboardAtom) -> Self {
        use waku_ui::clipboard::ClipboardAtom;
        let (kind, paste_category) = match atom {
            ClipboardAtom::PastedText { text, category } => {
                (ComposerAtomKind::PastedText(text.clone()), category.clone())
            }
            ClipboardAtom::SessionRef { session_id, title } => (
                ComposerAtomKind::SessionRef {
                    session_id: *session_id,
                    title: title.clone().into(),
                },
                None,
            ),
            ClipboardAtom::Reference { kind, name, target } => (
                ComposerAtomKind::Ref(ComposerRef {
                    kind: *kind,
                    name: name.clone().into(),
                    target: target.clone().into(),
                    detail: SharedString::default(),
                }),
                None,
            ),
        };
        Self {
            marker,
            kind,
            paste_category,
            revision: Uuid::new_v4(),
        }
    }

    /// The wire form the sent message carries: the chip label, the payload
    /// an edit splices back, and the task a session chip opens.
    pub(super) fn message_atom(&self) -> waku_protocol::model::MessageAtom {
        waku_protocol::model::MessageAtom {
            label: self.label(),
            payload: self.payload(),
            session_id: self.session_id(),
        }
    }
}

/// The label an inline session atom paints in the field — the title,
/// trimmed for the chip; the leading chat-bubble icon carries the "this is
/// a session" affordance the `session:` prefix used to spell out.
pub(super) fn session_atom_label(title: &str) -> String {
    const MAX_LABEL_CHARS: usize = 48;
    let title = title.trim();
    if title.chars().count() > MAX_LABEL_CHARS {
        format!(
            "{}…",
            title.chars().take(MAX_LABEL_CHARS).collect::<String>()
        )
    } else {
        title.to_owned()
    }
}

const COMPUTER_USE_PREVIEW_WIDTH: f32 = 304.0;
const COMPUTER_USE_PREVIEW_HEIGHT: f32 = 172.0;
const COMPUTER_USE_PREVIEW_RADIUS: f32 = 15.0;
const COMPUTER_USE_PREVIEW_INNER_RADIUS: f32 = COMPUTER_USE_PREVIEW_RADIUS - 1.0;

struct ComputerUsePreviewDrag {
    cursor_offset: Cell<gpui::Point<Pixels>>,
}

/// A session row dragged out of the sidebar — a task, the boss chat, an
/// employee, or a planning session. Dropping it anywhere the composer is
/// reachable stages a session-reference atom — `title` rides along so the
/// drag preview and the atom never re-lookup the session.
#[derive(Clone)]
pub(super) struct SidebarSessionDrag {
    pub(super) session_id: Uuid,
    pub(super) title: SharedString,
}

/// A Recent deliverables row dragged out of the sidebar. Dropping it on a
/// composer stages a deliverable-reference atom — `key` names the daemon
/// that published the row so the drop can refuse a surface whose
/// `deliverable_id` token would resolve against the wrong boss.
#[derive(Clone)]
pub(super) struct SidebarDeliverableDrag {
    pub(super) key: waku_client::DaemonKey,
    pub(super) deliverable_id: Uuid,
    pub(super) name: SharedString,
    pub(super) detail: SharedString,
}

/// The view GPUI drags under the cursor for a [`SidebarSessionDrag`] or
/// [`SidebarDeliverableDrag`]: the same chip the drop stages, minus its
/// remove affordance.
pub(super) struct SidebarDragChipView {
    pub(super) title: SharedString,
    pub(super) icon: &'static str,
}

impl gpui::Render for SidebarDragChipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        div()
            .h(px(24.0))
            .pl(px(6.0))
            .pr(px(10.0))
            .rounded(px(8.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.composer)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(sp(12.5))
            .text_color(theme.text_secondary)
            .child(icon(self.icon, 11.0, theme.text_tertiary))
            .child(self.title.clone())
    }
}

/// The hover card behind every "Pasted text" chip: the paste's leading
/// characters wrapped over the raised surface.
struct PastedTextPreview {
    preview: SharedString,
}

impl Render for PastedTextPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        div().pt(px(4.0)).pl(px(2.0)).child(
            div()
                .max_w(px(340.0))
                .px(px(7.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border_strong)
                .bg(theme.raised)
                .shadow_md()
                .text_size(sp(12.0))
                .line_height(sp(16.0))
                .text_color(theme.text_secondary)
                .child(self.preview.clone()),
        )
    }
}

/// The provider-facing token a session reference contributes to the prompt:
/// the task id `goddard-agent prompt` addresses, with the title for
/// legibility.
pub(super) fn session_token(session_id: Uuid, name: &str) -> String {
    format!("[session \"{name}\" (task_id: {session_id})]")
}

/// The provider-facing token a reference atom contributes to the prompt:
/// the kind's tag and operand key with the display name for legibility —
/// `[project "Goddard" (path: /abs/repo)]`, `[persona "Rhea"
/// (persona_id: …)]`. The boss's tools consume the operand directly.
pub(super) fn ref_token(reference: &ComposerRef) -> String {
    format!(
        "[{} \"{}\" ({}: {})]",
        reference.kind.tag(),
        reference.name,
        reference.kind.operand_key(),
        reference.target,
    )
}

pub(super) fn session_attachment_token(attachment: &MessageAttachment) -> Option<String> {
    attachment
        .session_id
        .map(|session_id| session_token(session_id, &attachment.name))
}

fn clamp_computer_use_preview_position(
    position: gpui::Point<Pixels>,
    size: gpui::Size<Pixels>,
    window: &Window,
) -> gpui::Point<Pixels> {
    let inset = window.client_inset().unwrap_or_default() + px(8.0);
    let viewport = window.viewport_size();
    point(
        position
            .x
            .clamp(inset, (viewport.width - size.width - inset).max(inset)),
        position
            .y
            .clamp(inset, (viewport.height - size.height - inset).max(inset)),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ComposerSubmitAction {
    Send,
    Preparing,
    Stop,
    /// The session's last turn ended unsettled and the composer is empty —
    /// or a quarantined transfer session is waiting for its hand-off — so
    /// the submit affordance continues that work with no prompt required.
    Continue,
}

/// Which composer a card wraps — and how its chip row behaves. The
/// session column's field is fully interactive; a side chat's panel copy
/// renders the same card bound to the chat's own session and input —
/// full typing, autocomplete, atoms, and drops, minus the main-only
/// chrome (Big Picture chip and the pasted-text editor). Its
/// model pickers also stay live until the chat starts: there is no
/// provider conversation to preserve yet, so provider, model, effort,
/// and preset stay pickable until the first prompt locks the posture the
/// chat launches with.
#[derive(Clone)]
pub(super) enum ComposerCard {
    Main,
    SideChat {
        session_id: Uuid,
        composer: Entity<ComposerInput>,
    },
}

/// What one card's chip row describes: the session whose posture the
/// chips report, whether their menus answer (`false` leaves them
/// disabled but visible), and the element-id prefix that keeps a panel
/// copy's ids off the session column's.
pub(super) struct ComposerControls<'a> {
    pub session: Option<&'a AgentSession>,
    pub interactive: bool,
    /// The model family of pickers — provider/model, traits, agent
    /// preset — answers while true: the main card always, a side chat
    /// only until its first prompt locks the posture it launched with.
    /// Environment and incognito stay on `interactive`: they describe
    /// the workspace the chat inherited, not its model.
    pub model_pickers: bool,
    /// The session a model menu's picks land on: `None` is the composer
    /// session, a side chat's own session otherwise.
    pub model_edit_session: Option<Uuid>,
    /// The composer input a model menu hands focus back to when it
    /// closes — the card's own field, so a panel copy restores its side
    /// chat rather than the session column's.
    pub focus_restore: FocusHandle,
    pub id_prefix: &'static str,
}

impl ComposerControls<'_> {
    pub(super) fn chip_id(&self, id: &str) -> SharedString {
        format!("{}{id}", self.id_prefix).into()
    }

    /// A model menu's handle id: the shared composer menu, or a per-side-
    /// chat id so each panel's open/close drives its own session's
    /// [`ModelPickerTarget`].
    fn model_menu_id(&self, base: &str) -> SharedString {
        match self.model_edit_session {
            Some(session_id) => format!("side-chat-{session_id}-{base}").into(),
            None => base.into(),
        }
    }

    /// The [`ModelPickerTarget`] this card's model menus write to while
    /// open — a side chat's own session, or the composer session.
    fn model_pick_target(&self) -> ModelPickerTarget {
        self.model_edit_session
            .map(ModelPickerTarget::SideChat)
            .unwrap_or(ModelPickerTarget::Composer)
    }
}

/// Which session and project the composer workspace controls act on.
/// Outside Big Picture that's the selection; inside it, the armed card, or —
/// while nothing is armed — the standing new-task destination project and
/// its unstarted draft session when one exists.
pub(super) fn workspace_subject_for(
    big_picture_open: bool,
    target_session: Option<Uuid>,
    selected_session: Option<Uuid>,
    selected_project: Option<Uuid>,
    new_task_project: Option<Uuid>,
    sessions: &[AgentSession],
    is_boss_managed: impl Fn(&AgentSession) -> bool,
) -> (Option<Uuid>, Option<Uuid>) {
    if !big_picture_open {
        return (selected_session, selected_project);
    }
    if let Some(session_id) = target_session {
        let project_id = sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.project_id);
        return (Some(session_id), project_id);
    }
    let project_id = new_task_project;
    let session_id = sessions
        .iter()
        .find(|session| {
            Some(session.project_id) == project_id
                && !session.has_started()
                && !session.is_side_chat()
                // An unstarted boss-owned session — a queued employee — is
                // not a draft the standing destination may compose into.
                && !is_boss_managed(session)
        })
        .map(|session| session.id);
    (session_id, project_id)
}

/// Whether an idle session's last turn ended unsettled: explicit Stop, an app
/// quit mid-turn, and orphaned-runtime recovery settle the turn as
/// `Interrupted`, while a provider error or a runtime dying with its daemon
/// settles it as `Failed` — either way the work stopped mid-turn and is
/// resumable, so both qualify. A draft in the composer still wins —
/// see [`composer_submit_action`].
pub(super) fn session_awaits_continue(session: &AgentSession) -> bool {
    !session.status.is_busy()
        && session
            .turns
            .last()
            .is_some_and(|turn| matches!(turn.status, TurnStatus::Interrupted | TurnStatus::Failed))
}

/// A stopped turn the provider never confirmed is still holding its prompt:
/// Continue resends that prompt rather than nudging a provider session that
/// has no context for it. The returned ids name the dead turn and its user
/// message — the caller unwinds the turn so the retry takes its transcript
/// slot and re-keys the message's sent annotations onto the resend.
pub(super) fn undelivered_turn_resend(
    session: &AgentSession,
) -> Option<(Uuid, Uuid, ComposerSubmission)> {
    let turn = session.turns.last()?;
    if turn.provider_turn_started {
        return None;
    }
    let message = session
        .messages
        .iter()
        .find(|message| message.turn_id == Some(turn.id) && message.role == MessageRole::User)?;
    Some((
        turn.id,
        message.id,
        ComposerSubmission {
            boss_reply: None,
            configuration: None,
            prompt: message.content.clone(),
            display_content: message.display_content.clone(),
            human_content: None,
            attachments: message.attachments.clone(),
            // The stored message's atom spans survive the resend — an edit
            // of it still splices payloads back.
            message_atoms: message.atoms.clone(),
            atoms: Vec::new(),
            annotations: Vec::new(),
            queued_id: None,
            from_durable_queue: false,
            hidden: message.hidden,
        },
    ))
}

/// Hidden continuation requests the queue card can label for the user.
pub(super) fn queued_message_is_continue(message: &QueuedMessage) -> bool {
    message.hidden
        && (message.content.trim() == CONTINUE_PROMPT
            || (!message.is_agent_owned()
                && message.content == waku_protocol::counsel::COUNSEL_REVIEW_PROMPT))
}

/// What the no-draft submit affordance can do for a stopped turn: send the
/// nudge, show it already parked behind a gate, or stay quiet because a
/// queued follow-up resumes the session on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ContinueState {
    Ready,
    Armed,
    Covered,
}

pub(super) fn continue_state(
    session: &AgentSession,
    requested: Option<&HashSet<Uuid>>,
) -> ContinueState {
    let stopped = Waku::latest_turn_was_user_stopped(session);
    if session.queued_messages.iter().any(|message| {
        queued_message_is_continue(message)
            && (!stopped || requested.is_some_and(|ids| ids.contains(&message.id)))
    }) {
        ContinueState::Armed
    } else if !stopped
        && session
            .queued_messages
            .iter()
            .any(|message| !message.hidden)
    {
        ContinueState::Covered
    } else {
        ContinueState::Ready
    }
}

pub(super) fn composer_submit_action(
    session: Option<&AgentSession>,
    preparing: bool,
    has_draft: bool,
) -> ComposerSubmitAction {
    if preparing {
        ComposerSubmitAction::Preparing
    } else if session.is_some_and(|session| session.status.is_busy()) {
        ComposerSubmitAction::Stop
    } else if session.is_some_and(|session| !session.detail_loaded) {
        ComposerSubmitAction::Preparing
    } else if !has_draft && session.is_some_and(session_awaits_continue) {
        ComposerSubmitAction::Continue
    } else {
        ComposerSubmitAction::Send
    }
}

impl Waku {
    // ── Permission ─────────────────────────────────────────────────────────

    pub(super) fn render_permission(&self, cx: &mut Context<Self>) -> Option<Div> {
        let session_id = self.attention_session_id()?;
        let runtime = self.attention_runtime()?;
        if let Some(input) = runtime.pending_user_input.clone() {
            return Some(div().px(px(20.0)).pb(px(8.0)).child(self.render_user_input(
                session_id,
                input,
                self.user_input_answer.clone(),
                None,
                cx,
            )));
        }
        if let Some(permission) = runtime.pending_computer_approval.as_ref() {
            return Some(
                div()
                    .px(px(20.0))
                    .pb(px(8.0))
                    .child(self.render_computer_permission(session_id, permission, None, cx)),
            );
        }
        let permission = runtime.pending_permission.as_ref()?;
        Some(
            div()
                .px(px(20.0))
                .pb(px(8.0))
                .child(self.permission_request_card(session_id, permission, None, cx)),
        )
    }

    /// Who a supervisor-surfaced request belongs to — the employee's name
    /// and job — rendered as a line above the card's own title so the
    /// supervisor can tell which of its employees is asking.
    pub(super) fn employee_attribution(
        &self,
        name: &str,
        job_title: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .mb(px(8.0))
            .child(icon("icons/bot.svg", 12.0, theme.text_tertiary))
            .child(
                div()
                    .flex_none()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(SharedString::from(name.to_owned())),
            )
            .children((!job_title.is_empty()).then(|| {
                div()
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .truncate()
                    .child(SharedString::from(job_title.to_owned()))
            }))
    }

    /// The permission option buttons and title/detail block shared by the
    /// selected session's composer-lane card and a supervisor's inline
    /// employee card. Every action carries the owning session and request
    /// id so an answer always lands on the original request.
    pub(super) fn permission_request_card(
        &self,
        session_id: Uuid,
        permission: &PendingPermission,
        attribution: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let request_id = permission.request_id.clone();
        // Escape answers the request with the first deny option — a real
        // response, not a hide, so the waiting turn settles instead of
        // hanging on a card that is no longer visible.
        let deny_option = permission
            .options
            .iter()
            .find(|option| !option.allow)
            .map(|option| option.id.clone());
        let mut buttons = div().flex().items_center().gap(px(8.0)).mt(px(10.0));
        for option in &permission.options {
            let request_id = request_id.clone();
            let option_id = option.id.clone();
            let allow = option.allow;
            let focus = self.transcript_control_focus(
                format!(
                    "permission-{session_id}-{}-{}",
                    permission.request_id, option.id
                ),
                cx,
            );
            buttons = buttons.child(
                div()
                    .id(SharedString::from(format!(
                        "permission-{session_id}-{}-{}",
                        permission.request_id, option.id
                    )))
                    .debug_selector(|| {
                        format!(
                            "permission-option-{session_id}-{}-{}",
                            permission.request_id, option.id
                        )
                    })
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(13.0))
                    .rounded(px(9.0))
                    .border(hairline())
                    .border_color(if allow {
                        theme.inverse
                    } else {
                        theme.border_strong
                    })
                    .flex()
                    .items_center()
                    .cursor_default()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(allow, |element| {
                        element
                            .bg(theme.inverse)
                            .text_color(theme.on_inverse)
                            .hover(|element| element.opacity(0.9))
                    })
                    .when(!allow, |element| {
                        element
                            .text_color(theme.text_secondary)
                            .hover(|element| element.bg(theme.overlay).text_color(theme.text))
                    })
                    .active(|element| element.opacity(0.8))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(SharedString::from(
                        option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| option.label.clone()),
                    ))
                    .on_activation(cx, move |this, _, cx| {
                        this.respond_permission(
                            session_id,
                            request_id.clone(),
                            option_id.clone(),
                            cx,
                        );
                    }),
            );
        }
        let deny_request_id = request_id.clone();
        div()
            .w_full()
            .max_w(px(CONTENT_MAX_WIDTH))
            .mx_auto()
            .p(px(12.0))
            .rounded(px(15.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.raised)
            .shadow_md()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && let Some(option_id) = deny_option.clone()
                {
                    this.respond_permission(session_id, deny_request_id.clone(), option_id, cx);
                    cx.stop_propagation();
                }
            }))
            .children(attribution)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon("icons/alert.svg", 13.0, theme.warning))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from(
                                permission
                                    .title_i18n
                                    .as_ref()
                                    .map(waku_client::WireTranslation::render)
                                    .unwrap_or_else(|| permission.title.clone()),
                            )),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "permission-detail-{session_id}-{}",
                        permission.request_id
                    )))
                    .mt(px(8.0))
                    .max_h(px(92.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.inset)
                    .font_family(crate::fonts::current(cx).code)
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .text_color(theme.text_secondary)
                    .whitespace_normal()
                    .child(SharedString::from(
                        permission
                            .detail_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| permission.detail.clone()),
                    )),
            )
            .child(buttons)
    }

    pub(super) fn render_user_input(
        &self,
        session_id: Uuid,
        pending: PendingUserInput,
        answer_input: Entity<TextInput>,
        attribution: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let Some(question) = pending.current_question().cloned() else {
            return div().id("user-input-empty");
        };
        let selected = pending
            .selections
            .get(&question.id)
            .cloned()
            .unwrap_or_default();
        let has_custom = pending
            .custom_answers
            .get(&question.id)
            .is_some_and(|answer| !answer.trim().is_empty());
        let can_continue = has_custom || !selected.is_empty();
        let is_last = pending.question_index + 1 == pending.questions.len();
        let request_id = pending.request_id.clone();
        let question_index = pending.question_index;
        let mut options = div().mt(px(9.0)).flex().flex_col().gap(px(4.0));
        for (index, option) in question.options.iter().enumerate() {
            let is_selected = selected.iter().any(|answer| answer == &option.label);
            let click_label = option.label.clone();
            let key_label = option.label.clone();
            let key_request_id = request_id.clone();
            let click_request_id = request_id.clone();
            let focus = self.transcript_control_focus(
                format!("user-input-{session_id}-{request_id}-{question_index}-option-{index}"),
                cx,
            );
            options = options.child(
                div()
                    .id(SharedString::from(format!(
                        "user-input-{session_id}-{request_id}-{question_index}-option-{index}"
                    )))
                    .debug_selector(|| {
                        format!(
                            "user-input-option-{session_id}-{request_id}-{question_index}-{index}"
                        )
                    })
                    .track_focus(&focus)
                    .tab_index(0)
                    .tab_stop(true)
                    .min_h(px(36.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(10.0))
                    .border(hairline())
                    .border_color(if is_selected {
                        theme.accent.opacity(0.34)
                    } else {
                        theme.border.opacity(0.0)
                    })
                    .bg(if is_selected {
                        theme.accent.opacity(0.08)
                    } else {
                        theme.overlay
                    })
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_default()
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .when(!is_selected, |row| {
                        row.hover(|style| style.border_color(theme.border).bg(theme.overlay_strong))
                    })
                    .active(|style| style.opacity(0.85))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(SharedString::from(option.label.clone())),
                            )
                            .children(option.description.as_ref().map(|description| {
                                div()
                                    .mt(px(1.0))
                                    .text_size(sp(12.5))
                                    .line_height(sp(15.0))
                                    .text_color(theme.text_secondary)
                                    .whitespace_normal()
                                    .child(SharedString::from(description.clone()))
                            })),
                    )
                    .when(is_selected, |row| {
                        row.child(icon("icons/check.svg", 12.0, theme.accent))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_user_input_option(
                            session_id,
                            click_request_id.clone(),
                            click_label.clone(),
                            cx,
                        );
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.select_user_input_option(
                                session_id,
                                key_request_id.clone(),
                                key_label.clone(),
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    })),
            );
        }

        let next_focus = self.transcript_control_focus(
            format!("user-input-{session_id}-{request_id}-{question_index}-continue"),
            cx,
        );
        // Daemon-owned `agent ask` requests always take the actions — the
        // daemon resolves them itself, so the provider's capability is
        // irrelevant. Provider-owned requests need the transport's support.
        let supports_actions = request_id.starts_with(waku_protocol::AGENT_ASK_REQUEST_PREFIX)
            || self
                .runtimes
                .get(&session_id)
                .is_some_and(|runtime| runtime.driver.supports_user_input_actions());
        let dismiss = supports_actions.then(|| {
            let focus = self.transcript_control_focus(
                format!("user-input-{session_id}-{request_id}-{question_index}-dismiss"),
                cx,
            );
            let click_request_id = request_id.clone();
            let key_request_id = request_id.clone();
            div()
                .id(SharedString::from(format!(
                    "user-input-{session_id}-{request_id}-{question_index}-dismiss"
                )))
                .track_focus(&focus)
                .tab_index(0)
                .tab_stop(true)
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .cursor_default()
                .text_size(sp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.overlay).text_color(theme.text_secondary))
                .active(|style| style.opacity(0.8))
                .child(tr!("user_input.dismiss"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dismiss_user_input(session_id, click_request_id.clone(), cx)
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.dismiss_user_input(session_id, key_request_id.clone(), cx);
                        cx.stop_propagation();
                    }
                }))
        });
        let clarify = supports_actions.then(|| {
            let focus = self.transcript_control_focus(
                format!("user-input-{session_id}-{request_id}-{question_index}-clarify"),
                cx,
            );
            div()
                .id(SharedString::from(format!(
                    "user-input-{session_id}-{request_id}-{question_index}-clarify"
                )))
                .track_focus(&focus)
                .tab_index(0)
                .tab_stop(has_custom)
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .border(hairline())
                .border_color(if has_custom {
                    theme.border_strong
                } else {
                    theme.border
                })
                .flex()
                .items_center()
                .cursor_default()
                .text_size(sp(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if has_custom {
                    theme.text
                } else {
                    theme.text_ghost
                })
                .when(has_custom, |button| {
                    let click_request_id = request_id.clone();
                    let key_request_id = request_id.clone();
                    button
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .hover(|style| style.bg(theme.overlay))
                        .active(|style| style.opacity(0.8))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clarify_user_input(session_id, click_request_id.clone(), cx)
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.clarify_user_input(session_id, key_request_id.clone(), cx);
                                cx.stop_propagation();
                            }
                        }))
                })
                .child(tr!("user_input.clarify"))
        });
        let back = (question_index > 0).then(|| {
            let focus = self.transcript_control_focus(
                format!("user-input-{session_id}-{request_id}-{question_index}-back"),
                cx,
            );
            let click_request_id = request_id.clone();
            let key_request_id = request_id.clone();
            div()
                .id(SharedString::from(format!(
                    "user-input-{session_id}-{request_id}-{question_index}-back"
                )))
                .track_focus(&focus)
                .tab_index(0)
                .tab_stop(true)
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .cursor_default()
                .text_size(sp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.overlay).text_color(theme.text_secondary))
                .active(|style| style.opacity(0.8))
                .child(tr!("user_input.back"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.previous_user_input(session_id, click_request_id.clone(), cx)
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.previous_user_input(session_id, key_request_id.clone(), cx);
                        cx.stop_propagation();
                    }
                }))
        });
        let continue_button = div()
            .id(SharedString::from(format!(
                "user-input-{session_id}-{request_id}-{question_index}-continue"
            )))
            .debug_selector(|| {
                format!("user-input-continue-{session_id}-{request_id}-{question_index}")
            })
            .track_focus(&next_focus)
            .tab_index(0)
            .tab_stop(can_continue)
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .cursor_default()
            .text_size(sp(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(if can_continue {
                theme.inverse
            } else {
                theme.overlay
            })
            .text_color(if can_continue {
                theme.on_inverse
            } else {
                theme.text_ghost
            })
            .when(can_continue, |button| {
                let click_request_id = request_id.clone();
                let key_request_id = request_id.clone();
                button
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|style| style.opacity(0.9))
                    .active(|style| style.opacity(0.8))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.advance_user_input(session_id, click_request_id.clone(), cx)
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.advance_user_input(session_id, key_request_id.clone(), cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .child(if is_last {
                tr!("user_input.submit")
            } else {
                tr!("user_input.next")
            });

        let progress = (pending.questions.len() > 1).then(|| {
            div()
                .h(px(18.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(theme.overlay)
                .flex()
                .items_center()
                .text_size(sp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(tr!(
                    "user_input.progress",
                    current = question_index + 1,
                    total = pending.questions.len()
                ))
        });

        div()
            .id(SharedString::from(format!(
                "user-input-{session_id}-{request_id}"
            )))
            .w_full()
            .max_w(px(CONTENT_MAX_WIDTH))
            .mx_auto()
            .px(px(14.0))
            .pt(px(12.0))
            .pb(px(10.0))
            .rounded(px(16.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.composer)
            .tab_index(0)
            .tab_group()
            .tab_stop(false)
            .children(attribution)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(SharedString::from(question.header.clone())),
                    )
                    .children(progress),
            )
            .child(
                div()
                    .mt(px(5.0))
                    .text_size(sp(13.0))
                    .line_height(sp(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .whitespace_normal()
                    .child(SharedString::from(question.question.clone())),
            )
            .children((!question.options.is_empty()).then_some(options))
            .child(
                div()
                    .mt(px(if question.options.is_empty() {
                        9.0
                    } else {
                        4.0
                    }))
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(10.0))
                    .border(hairline())
                    .border_color(if has_custom {
                        theme.accent.opacity(0.34)
                    } else {
                        theme.border.opacity(0.0)
                    })
                    .bg(if has_custom {
                        theme.accent.opacity(0.06)
                    } else {
                        theme.overlay
                    })
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(sp(12.5))
                    .line_height(sp(16.0))
                    .child(icon(
                        "icons/pencil.svg",
                        11.0,
                        if has_custom {
                            theme.accent
                        } else {
                            theme.text_ghost
                        },
                    ))
                    .child(answer_input),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .children(back)
                    .children(dismiss)
                    .child(div().flex_1())
                    .children(clarify)
                    .child(continue_button),
            )
    }

    pub(super) fn render_computer_permission(
        &self,
        session_id: Uuid,
        permission: &PendingComputerApproval,
        attribution: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let target = &permission.target;
        let mut buttons = div().mt(px(12.0)).flex().items_center().gap(px(8.0));
        let mut options = vec![
            ("task", tr!("computer_use.allow_for_task"), true),
            ("deny", tr!("common.deny"), false),
        ];
        if target.persistable() {
            options.insert(1, ("always", tr!("computer_use.always_allow_app"), false));
        }
        for (decision, label, primary) in options {
            let focus = self.transcript_control_focus(
                format!(
                    "computer-permission-{session_id}-{}-{decision}",
                    permission.request.call_id
                ),
                cx,
            );
            buttons = buttons.child(
                div()
                    .id(SharedString::from(format!(
                        "computer-permission-{session_id}-{}-{decision}",
                        permission.request.call_id
                    )))
                    .debug_selector(|| {
                        format!(
                            "computer-option-{session_id}-{}-{decision}",
                            permission.request.call_id
                        )
                    })
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(29.0))
                    .px(px(13.0))
                    .rounded(px(9.0))
                    .border(hairline())
                    .border_color(if primary {
                        theme.inverse
                    } else {
                        theme.border_strong
                    })
                    .flex()
                    .items_center()
                    .cursor_default()
                    .text_size(sp(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(primary, |element| {
                        element
                            .bg(theme.inverse)
                            .text_color(theme.on_inverse)
                            .hover(|element| element.opacity(0.9))
                    })
                    .when(!primary, |element| {
                        element
                            .text_color(theme.text_secondary)
                            .hover(|element| element.bg(theme.overlay).text_color(theme.text))
                    })
                    .active(|element| element.opacity(0.8))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .child(label)
                    .on_activation(cx, move |this, _, cx| {
                        this.respond_computer_permission(session_id, decision, cx);
                    }),
            );
        }

        div()
            .w_full()
            .max_w(px(CONTENT_MAX_WIDTH))
            .mx_auto()
            .p(px(13.0))
            .rounded(px(15.0))
            .border(hairline())
            .border_color(theme.warning.opacity(0.5))
            .bg(theme.raised)
            .shadow_md()
            // Escape answers "deny" — a real rejection, not a hide, so
            // the waiting tool call settles instead of hanging.
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.respond_computer_permission(session_id, "deny", cx);
                    cx.stop_propagation();
                }
            }))
            .children(attribution)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(icon("icons/globe.svg", 14.0, theme.warning))
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(tr!("computer_use.allow_control", app = &target.app_name)),
                    ),
            )
            .child(
                div()
                    .mt(px(7.0))
                    .text_size(sp(12.5))
                    .line_height(sp(14.0))
                    .text_color(theme.text_secondary)
                    .child(tr!("computer_use.screenshot_shared")),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .p(px(9.0))
                    .rounded(px(10.0))
                    .bg(theme.inset)
                    .child(
                        div()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .truncate()
                            .child(SharedString::from(target.window_title.clone())),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(permission.request.summary())),
                    )
                    .when(permission.sensitive, |element| {
                        element.child(
                            div()
                                .mt(px(5.0))
                                .text_size(sp(12.5))
                                .text_color(theme.warning)
                                .child(tr!("computer_use.sensitive_action")),
                        )
                    }),
            )
            .child(
                div()
                    .mt(px(7.0))
                    .text_size(sp(12.5))
                    .text_color(theme.text_tertiary)
                    .child(if target.persistable() {
                        tr!("computer_use.bundle_id", id = &target.bundle_id)
                    } else {
                        tr!("computer_use.no_bundle_id")
                    }),
            )
            .child(buttons)
    }

    pub(super) fn render_computer_use_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let previews = self
            .selected_runtime()?
            .computer_use_previews
            .iter()
            .filter(|state| {
                state.visible
                    && state.target.is_some()
                    && state.phase != ComputerUsePhase::AwaitingApproval
            })
            .collect::<Vec<_>>();
        if previews.is_empty() {
            return None;
        }
        let theme = Theme::current(cx);
        let stack_x_offset = 14.0;
        let stack_y_offset = 24.0;
        let deepest_x_offset = (previews.len().saturating_sub(1) as f32) * stack_x_offset;
        let deepest_y_offset = (previews.len().saturating_sub(1) as f32) * stack_y_offset;
        let stack_size = gpui::size(
            px(COMPUTER_USE_PREVIEW_WIDTH + deepest_x_offset),
            px(COMPUTER_USE_PREVIEW_HEIGHT + deepest_y_offset),
        );
        let position = clamp_computer_use_preview_position(
            self.computer_use_preview_position.unwrap_or_else(|| {
                let viewport = window.viewport_size();
                point(
                    viewport.width - px(self.right_panel_rendered_width + 16.0) - stack_size.width,
                    viewport.height - px(82.0) - stack_size.height,
                )
            }),
            stack_size,
            window,
        );
        let top_index = previews.len() - 1;
        let cards = previews
            .into_iter()
            .enumerate()
            .filter_map(|(index, state)| {
                let target = state.target.as_ref()?;
                let window_id = target.window_id;
                let app_name = target.app_name.clone();
                let screenshot = state
                    .frames
                    .current
                    .as_ref()
                    .map(|frame| frame.image.clone());
                let is_top = index == top_index;
                let depth = (top_index - index) as f32;
                let x_offset = depth * stack_x_offset;
                let y_offset = depth * stack_y_offset;
                let card_offset = point(
                    px(deepest_x_offset - x_offset),
                    px(deepest_y_offset - y_offset),
                );
                let focus =
                    self.transcript_control_focus(format!("computer-use-preview-{window_id}"), cx);
                let mouse_focus = focus.clone();
                let close_focus = self.transcript_control_focus(
                    format!("computer-use-preview-close-{window_id}"),
                    cx,
                );
                let group_name = SharedString::from(format!("computer-use-preview-{window_id}"));
                let keyboard_controls = window.last_input_was_keyboard()
                    && (focus.contains_focused(window, cx) || close_focus.is_focused(window));

                Some(
                    div()
                        .id(SharedString::from(format!(
                            "computer-use-preview-{window_id}"
                        )))
                        .track_focus(&focus)
                        .tab_index(0)
                        .tab_stop(true)
                        .group(group_name.clone())
                        .absolute()
                        .right(px(x_offset))
                        .bottom(px(y_offset))
                        .w(px(COMPUTER_USE_PREVIEW_WIDTH))
                        .h(px(COMPUTER_USE_PREVIEW_HEIGHT))
                        .rounded(px(COMPUTER_USE_PREVIEW_RADIUS))
                        .overflow_hidden()
                        .border(hairline())
                        .border_color(if is_top {
                            theme.border_strong
                        } else {
                            theme.border
                        })
                        .bg(theme.raised)
                        .shadow(vec![
                            gpui::BoxShadow::new(
                                px(0.0),
                                px(4.0),
                                gpui::black().opacity(if theme.is_dark { 0.32 } else { 0.16 }),
                            )
                            .blur_radius(px(16.0)),
                        ])
                        .occlude()
                        .cursor(gpui::CursorStyle::OpenHand)
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        .on_drag(
                            ComputerUsePreviewDrag {
                                cursor_offset: Cell::default(),
                            },
                            move |drag, offset, _, cx| {
                                drag.cursor_offset.set(offset + card_offset);
                                cx.new(|_| gpui::EmptyView)
                            },
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            window.focus(&mouse_focus, cx);
                            cx.stop_propagation();
                        })
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if !focus.is_focused(window) {
                                return;
                            }
                            let step = px(if event.keystroke.modifiers.shift {
                                40.0
                            } else {
                                10.0
                            });
                            let delta = match event.keystroke.key.as_str() {
                                "left" => point(-step, px(0.0)),
                                "right" => point(step, px(0.0)),
                                "up" => point(px(0.0), -step),
                                "down" => point(px(0.0), step),
                                _ => return,
                            };
                            this.computer_use_preview_position =
                                Some(clamp_computer_use_preview_position(
                                    position + delta,
                                    stack_size,
                                    window,
                                ));
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(
                            // GPUI overflow clipping is rectangular. Round
                            // each painted layer inside the card's hairline border.
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(COMPUTER_USE_PREVIEW_INNER_RADIUS))
                                .overflow_hidden()
                                .bg(theme.inset)
                                .when_some(screenshot, |element, screenshot| {
                                    element.child(
                                        img(screenshot)
                                            .w_full()
                                            .h_full()
                                            .rounded(px(COMPUTER_USE_PREVIEW_INNER_RADIUS))
                                            .object_fit(ObjectFit::Contain),
                                    )
                                })
                                .when(state.frames.current.is_none(), |element| {
                                    element.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(sp(12.0))
                                            .text_color(theme.text_secondary)
                                            .child(tr!("computer_use.preparing_preview")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w_full()
                                .h(px(64.0))
                                .rounded_t(px(COMPUTER_USE_PREVIEW_INNER_RADIUS))
                                .pt(px(6.0))
                                .pl(px(6.0))
                                .pr(px(10.0))
                                .flex()
                                .items_start()
                                .gap(px(6.0))
                                .opacity(if keyboard_controls { 1.0 } else { 0.0 })
                                .group_hover(group_name, |style| style.opacity(1.0))
                                .bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(gpui::black().opacity(0.65), 0.5),
                                    linear_color_stop(gpui::transparent_black(), 1.0),
                                ))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "computer-use-preview-close-{window_id}"
                                        )))
                                        .track_focus(&close_focus)
                                        .aria_label(tr!("common.close"))
                                        .tab_index(0)
                                        .tab_stop(true)
                                        .size(px(26.0))
                                        .flex_none()
                                        .rounded_full()
                                        .border(hairline())
                                        .border_color(gpui::transparent_black())
                                        .focus_visible(|style| style.bg(gpui::white().opacity(0.2)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_default()
                                        .hover(|style| style.bg(gpui::white().opacity(0.16)))
                                        .active(|style| style.bg(gpui::white().opacity(0.24)))
                                        .tooltip(Tooltip::text(tr!("common.close")))
                                        .child(icon("icons/x.svg", 11.0, gpui::white()))
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            window.focus(&close_focus, cx);
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.dismiss_computer_use(window_id, cx);
                                            window.focus(&this.composer_focus(cx), cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .pt(px(5.0))
                                        .text_size(sp(12.0))
                                        .line_height(sp(16.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui::white())
                                        .truncate()
                                        .child(SharedString::from(app_name)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.bring_computer_use_to_front(window_id, cx);
                        })),
                )
            })
            .collect::<Vec<_>>();

        let stack = div()
            .id("computer-use-previews")
            .tab_group()
            .tab_stop(false)
            .relative()
            .w(stack_size.width)
            .h(stack_size.height)
            .children(cards)
            .on_drag_move::<ComputerUsePreviewDrag>(cx.listener(
                move |this, event: &gpui::DragMoveEvent<ComputerUsePreviewDrag>, window, cx| {
                    let position = event.event.position - event.drag(cx).cursor_offset.get();
                    this.computer_use_preview_position = Some(clamp_computer_use_preview_position(
                        position, stack_size, window,
                    ));
                    // Native drag dispatch already refreshes the window; avoid
                    // an additional root notify for every pointer movement.
                },
            ));

        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(stack),
            )
            .into_any_element(),
        )
    }

    // ── Composer ───────────────────────────────────────────────────────────

    pub(super) fn render_provider_model_control(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let session = controls.session;
        let provider = session.map(|session| session.provider).unwrap_or_default();
        let auto_route = session.is_some_and(routing::pending_auto_route);
        let decision = session.and_then(|session| session.route_decision.as_ref());
        let selected_model = session.and_then(|session| self.catalog_model_id_for_session(session));
        let session_key = session
            .map(|session| self.daemons.session_owner(session.id))
            .unwrap_or(waku_client::DaemonKey::Local);
        let selected_model_name = if auto_route {
            tr!("models.auto")
        } else {
            let model = self.model_display_name_on(session_key, provider, selected_model);
            match decision {
                Some(decision) if routing::is_start_fallback(decision) => {
                    tr!("models.auto_fallback", model = model)
                }
                Some(_) => tr!("models.auto_routed", model = model),
                None => model,
            }
        };
        let picker_enabled = controls.model_pickers
            && session.is_some_and(|session| session.can_choose_model(provider));

        // Auto routes through Jev, not the provider the draft would land on —
        // brand the chip with the router's mark instead of that provider's.
        let chip = MenuChip::new(controls.chip_id("composer-provider-model")).compact();
        let chip = if auto_route {
            chip.icon("icons/provider-typesafe-padded.svg", theme.text_secondary)
                .label(selected_model_name)
                .suffix("Jev")
        } else {
            chip.provider(provider, theme.text_secondary)
                .label(selected_model_name)
        };

        if !picker_enabled {
            return chip.caret(false).disabled(true).into_any_element();
        }

        let weak = cx.entity().downgrade();
        let search = self.model_picker.search.clone();
        let search_focus = search.read(cx).focus_handle(cx);
        let empty_focus = self.model_picker.empty_focus.clone();
        let no_providers =
            self.model_picker_has_no_providers() && !self.model_picker_offers_auto_route();

        let menu_id = controls.model_menu_id(MODEL_PICKER_MENU_ID);
        let pick_target = controls.model_pick_target();
        let focus_restore = controls.focus_restore.clone();
        let handle = {
            let reset_weak = weak.clone();
            let reset_search = search.clone();
            let picker_focus = search_focus.clone();
            let empty_picker_focus = empty_focus.clone();
            self.menu_handle_with(menu_id, cx, move |open, window, cx| {
                // The empty state draws no filter field, so the handle the
                // deferred focus below targets depends on which body opened.
                let mut empty = false;
                let _ = reset_weak.update(cx, |this, cx| {
                    if open {
                        // The menu shares its search field with the ⌘/
                        // modal — one surface owns it at a time.
                        if this.keyboard_options_is_open() {
                            this.dismiss_keyboard_options(false, window, cx);
                        }
                        this.model_picker_target = pick_target;
                        empty = this.model_picker_has_no_providers()
                            && !this.model_picker_offers_auto_route();
                        let locked_provider = this.model_picker_locked_provider();
                        let picker_key = this.model_picker_daemon_key();
                        // Opening re-runs catalog discovery for every provider
                        // the merged list can draw, so models authored since
                        // launch appear without a restart.
                        for kind in ProviderKind::ALL {
                            if picker_lists_provider(
                                Self::probes_on(&this.probes, picker_key),
                                this.disabled_providers_on(picker_key),
                                locked_provider,
                                kind,
                            ) {
                                this.refresh_provider_model_discovery_on(picker_key, kind);
                            }
                        }
                        this.model_picker.highlight = None;
                        reset_search.update(cx, |search, cx| search.clear(cx));
                        this.reveal_selected_picker_model(cx);
                    } else {
                        // The picker's parked unstars only hold their slots
                        // while it's open — hiding the panel lets them fall
                        // to their natural position.
                        this.pinned_unfavorites.clear();
                        this.model_picker_target = ModelPickerTarget::Composer;
                        window.focus(&focus_restore, cx);
                    }
                    cx.notify();
                });
                if open {
                    // The panel is deferred, so its input joins the dispatch
                    // tree only after the deferred draw — same two-frame wait
                    // the menus need before they can take focus. The reveal is
                    // re-issued here too: a parked scroll request resolves
                    // against the viewport bounds of the *previous* paint, so
                    // on the container's first-ever paint it reads a zeroed
                    // viewport, lands wrong, and is consumed. By this frame
                    // the panel has painted real bounds to resolve against.
                    let picker_focus = if empty {
                        empty_picker_focus.clone()
                    } else {
                        picker_focus.clone()
                    };
                    let reveal_weak = reset_weak.clone();
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| {
                            window.focus(&picker_focus, cx);
                            let _ = reveal_weak.update(cx, |this, cx| {
                                this.reveal_selected_picker_model(cx);
                            });
                        });
                    });
                }
            })
        };

        // With nothing to pick from, naming a model the app cannot run would
        // be a lie. The chip says so instead, and stays a trigger because the
        // panel behind it is where the fix lives. Icon plus wording carry the
        // state on their own, so the warning tint is never the only signal.
        let trigger = if no_providers {
            MenuChip::new(controls.chip_id("composer-provider-model"))
                .compact()
                .icon("icons/alert.svg", theme.warning)
                .label(tr!("models.no_providers"))
        } else {
            chip.tooltip(tr!("command_palette.choose_model"))
                // ⌘/ opens the session column's modal picker — a side
                // chat's chip answers clicks, not the global chord.
                .when(controls.interactive, |trigger| {
                    trigger.shortcut_action(&ToggleModelPicker)
                })
        };

        popover(
            trigger.selected(handle.is_open()),
            &handle,
            MenuAlign::AboveLeft,
            move |popover, _window, cx| {
                let weak = weak.clone();
                let panel_weak = weak.clone();
                weak.read_with(cx, move |this, cx| {
                    this.render_model_picker_panel(&panel_weak, popover, cx)
                })
                .unwrap_or_else(|_| div().into_any_element())
            },
        )
    }

    /// The picker's panel — provider rail, filter field, virtualized rows.
    /// Shared by the composer chip and the automation editor's model control:
    /// `model_picker_target` decides what a pick writes and which granularity
    /// the rows name. The panel only paints while its popover is open, so the
    /// catalog clones below never run for a closed picker.
    pub(super) fn render_model_picker_panel(
        &self,
        weak: &WeakEntity<Waku>,
        popover: &ContextMenuHandle,
        cx: &App,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let weak = weak.clone();
        let popover = popover.clone();
        if self.model_picker_has_no_providers() && !self.model_picker_offers_auto_route() {
            let empty_focus = self.model_picker.empty_focus.clone();
            return model_picker_empty_state(&theme, &empty_focus, popover, weak);
        }
        let search_query = self.model_picker.search.read(cx).content().to_owned();
        let normalized_query = search_query.trim().to_ascii_lowercase();
        let searching = !normalized_query.is_empty();
        let picker_key = self.model_picker_daemon_key();
        let probes = Self::probes_on(&self.probes, picker_key).to_vec();
        let disabled_providers = self.disabled_providers_on(picker_key).to_vec();
        let pending_discoveries = self.provider_model_discoveries_pending.clone();
        let search = self.model_picker.search.clone();
        let locked_provider = self.model_picker_locked_provider();
        let available_rows = Rc::new(self.composer_picker_rows(&normalized_query));
        // A rail button's jump clears the query before scrolling, so which
        // sections exist is answered by the unfiltered list — not by what a
        // live search happens to leave. A provider whose models are all
        // filtered out of the merged list entirely (a locked session's other
        // providers, or one whose combos all sit in favorites/recents) gets
        // no rail button, and neither does a favorites or recents section
        // with nothing to scroll to.
        let section_rows = if searching {
            Rc::new(self.composer_picker_rows(""))
        } else {
            available_rows.clone()
        };
        let highlight = self
            .model_picker
            .highlight
            .filter(|index| *index < available_rows.len());
        let list_state = self.model_picker.list.clone();
        let scrollbar_state = self.model_picker.scrollbar.clone();
        let session_selection = self.model_picker_selection(cx);
        let auto_route = self.composer_picker_auto_route();
        // The rail offers a favorites or recents jump only when the merged
        // list actually draws that section — a stored entry whose provider
        // fell out of the picker (switched off, locked out, uninstalled)
        // leaves nothing to scroll to.
        let rail_favorites = section_rows
            .iter()
            .any(|row| picker_row_section(row) == PickerSection::Favorites);
        let rail_recents = section_rows
            .iter()
            .any(|row| picker_row_section(row) == PickerSection::Recents);

        // The favorites and recents rail buttons jump: a click drops
        // the query and brings the section's first row into view.
        let mut rail_sections = Vec::new();
        if rail_favorites {
            rail_sections.push(picker_section_rail_item(
                "model-rail-favorites",
                icon("icons/star.svg", 17.0, theme.text_tertiary).into_any_element(),
                PickerSection::Favorites,
                |this| this.composer_picker_rows(""),
                model_picker_state,
            ));
        }
        if rail_recents {
            rail_sections.push(picker_section_rail_item(
                "model-rail-recents",
                icon("icons/hourglass.svg", 17.0, theme.text_tertiary).into_any_element(),
                PickerSection::Recents,
                |this| this.composer_picker_rows(""),
                model_picker_state,
            ));
        }
        // Provider buttons filter rather than jump: a click toggles a
        // `provider:<id>` token in the query, and the button's wash mirrors
        // the token's presence. No provider block in the merged list means
        // nothing to filter to — a locked session's other providers land
        // here, as does one whose combos are all favorites or recents.
        let rail_providers = ProviderKind::ALL
            .into_iter()
            .filter(|kind| {
                picker_lists_provider(&probes, &disabled_providers, locked_provider, *kind)
                    && section_rows
                        .iter()
                        .any(|row| picker_row_section(row) == PickerSection::Provider(*kind))
            })
            .map(|kind| {
                let active = normalized_query.split_whitespace().any(|token| {
                    token
                        .strip_prefix("provider:")
                        .is_some_and(|value| value == kind.id())
                });
                picker_provider_rail_item(
                    kind,
                    provider_mark(kind, 18.0, theme.text_tertiary).into_any_element(),
                    active,
                    model_picker_state,
                )
            })
            .collect();

        let empty_label = if searching {
            tr!("models.none_found")
        } else if ProviderKind::ALL.into_iter().any(|kind| {
            pending_discoveries.contains(&(picker_key, kind))
                && picker_lists_provider(
                    &probes,
                    &disabled_providers,
                    locked_provider,
                    kind,
                )
        }) {
            tr!("models.loading")
        } else {
            tr!("models.none_reported")
        };

        let render_row = Rc::new({
            let weak = weak.clone();
            let session_selection = session_selection.clone();
            let auto_available = self.auto_route_available() && !self.jev_credential_missing();
            let jev_credential_missing = !auto_available;
            let auto_favorite_position = self.state.auto_favorite_position;
            let render = move |_row_index: usize,
                               row: &PickerRow,
                               is_highlighted: bool,
                               popover: &ContextMenuHandle,
                               window: &mut Window,
                               cx: &mut App|
                  -> AnyElement {
                let theme = Theme::current(cx);
                if let PickerRow::Policy(policy) = row {
                    // Auto keeps its Jev settings gear alongside its favorite controls.
                    let select_weak = weak.clone();
                    let select_popover = popover.clone();
                    let settings_weak = weak.clone();
                    let settings_popover = popover.clone();
                    let auto = matches!(policy, PolicyRowId::Auto | PolicyRowId::AutoFavorite(_));
                    let (mark, title, subtitle) = policy_row_parts(*policy, &theme);
                    let favorite_weak = weak.clone();
                    let drop_weak = weak.clone();
                    let mut element = model_picker_row_shell(
                        SharedString::from(format!("model-row-policy-{policy:?}")),
                        auto && auto_route,
                        is_highlighted,
                        &theme,
                    )
                    .child(model_picker_row_body(
                        title,
                        auto.then(|| {
                            div()
                                .flex_none()
                                .truncate()
                                .text_size(sp(12.5))
                                .text_color(theme.text_tertiary)
                                .child(SharedString::from(tr!("models.auto_hint")))
                                .into_any_element()
                        }),
                        mark,
                        subtitle,
                        &theme,
                    ))
                    // The selected backend has no usable
                    // credential — flag it beside the
                    // settings shortcut that fixes it.
                    .when(jev_credential_missing && auto, |element| {
                        element.child(
                            div()
                                .id("jev-credential-warning")
                                .tab_index(0)
                                .flex()
                                .items_center()
                                .justify_center()
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .tooltip(Tooltip::text(tr!("models.auto_unavailable")))
                                .child(icon("icons/alert.svg", 13.0, theme.warning)),
                        )
                    })
                    .child(
                        div()
                            .id("jev-settings")
                            .tab_index(0)
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|element| element.bg(theme.overlay_strong))
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .tooltip(Tooltip::text(tr!("settings.jev")))
                            .child(icon("icons/settings.svg", 14.0, theme.text_ghost))
                            .on_activation_app(move |window, cx| {
                                open_settings_page_from_picker(
                                    &settings_weak,
                                    &settings_popover,
                                    SettingsPage::Jev,
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = select_weak.update(cx, |this, cx| {
                            if auto_available {
                                this.choose_auto_route(cx);
                            }
                        });
                        if auto_available {
                            select_popover.close(window, cx);
                        }
                    });
                    if auto_available {
                        element = element.child(model_picker::auto_favorite_star(
                            auto_favorite_position.is_some(),
                            favorite_weak,
                            theme,
                        ));
                    }
                    if let PolicyRowId::AutoFavorite(index) = policy {
                        if let Some(chord) = favorite_chord_index(*index) {
                            let hint =
                                crate::ui::shortcut::ShortcutHint::action(&SelectFavoriteModel {
                                    index: chord,
                                })
                                .resolve(window, cx)
                                .unwrap_or_else(|| {
                                    crate::ui::shortcut::sequence_label(&format!(
                                        "secondary-alt-{}",
                                        chord + 1
                                    ))
                                });
                            element = element.child(
                                div()
                                    .flex_none()
                                    .text_size(sp(11.0))
                                    .text_color(theme.text_ghost)
                                    .child(SharedString::from(hint)),
                            );
                        }
                        let target = *index;
                        element = element
                            .on_drag(
                                FavoriteModelDrag {
                                    index: target,
                                    label: tr!("models.auto").into(),
                                },
                                |drag, _, _, cx| {
                                    cx.new(|_| FavoriteModelDragView {
                                        label: drag.label.clone(),
                                    })
                                },
                            )
                            .drag_over::<FavoriteModelDrag>(move |style, _, _, _| {
                                style.bg(theme.overlay_strong)
                            })
                            .on_drop(move |drag: &FavoriteModelDrag, _, cx| {
                                let _ = drop_weak.update(cx, |this, cx| {
                                    this.move_favorite_model(drag.index, target, cx)
                                });
                            });
                    }
                    return element.into_any_element();
                }
                if let PickerRow::ProviderDefault(provider) = row {
                    // The composer spec never lists one — class pickers
                    // render their own.
                    return model_picker_row_shell(
                        SharedString::from(format!("model-row-default-{}", provider.id())),
                        false,
                        is_highlighted,
                        &theme,
                    )
                    .child(model_picker_row_body(
                        provider.short_name().to_owned(),
                        [],
                        provider_mark(*provider, 12.0, theme.text_tertiary).into_any_element(),
                        tr!("routing.provider_default"),
                        &theme,
                    ))
                    .into_any_element();
                }
                let PickerRow::Combo(row) = row else {
                    unreachable!("every row kind is covered above")
                };
                let kind = row.provider;
                let model = &row.model;
                let is_selected =
                    session_selection
                        .as_ref()
                        .is_some_and(|(provider, model_id, effort, fast)| {
                            *provider == kind
                                && model_id == &model.id
                                && effort == &row.effort
                                && *fast == row.fast
                        });
                let favorite_index = row.favorite_index;
                let is_favorite = favorite_index.is_some();
                let model_id = model.id.clone();
                let favorite_model_id = model.id.clone();
                let effort = row.effort.clone();
                let favorite_effort = row.effort.clone();
                let fast = row.fast;
                let select_weak = weak.clone();
                let select_popover = popover.clone();
                let favorite_weak = weak.clone();
                let drop_weak = weak.clone();
                let effort_label = row
                    .effort
                    .as_deref()
                    .and_then(|effort| {
                        model
                            .reasoning_efforts
                            .iter()
                            .find(|option| option.id == effort)
                            .map(|option| {
                                option
                                    .label_i18n
                                    .as_ref()
                                    .map(waku_client::WireTranslation::render)
                                    .unwrap_or_else(|| option.label.clone())
                            })
                    })
                    .or_else(|| row.effort.clone());
                let sub_provider = model
                    .sub_provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty());
                let detail = model_picker_subtitle(kind, sub_provider);
                // Shortcuts follow the first nine favorites in order.
                // Resolve against the live keymap so a remapped chord
                // still advertises itself; fall back to the default's
                // label when the picker's own context path cannot see the
                // scoped binding.
                let shortcut_hint = favorite_index.and_then(favorite_chord_index).map(|index| {
                    crate::ui::shortcut::ShortcutHint::action(&SelectFavoriteModel { index })
                        .resolve(window, cx)
                        .unwrap_or_else(|| {
                            crate::ui::shortcut::sequence_label(&format!(
                                "secondary-alt-{}",
                                index + 1
                            ))
                        })
                });
                let mut row_element = model_picker_row_shell(
                    SharedString::from(format!(
                        "model-row-{}-{}-{}-{}",
                        kind.id(),
                        model.id,
                        row.effort.as_deref().unwrap_or("base"),
                        row.fast
                    )),
                    is_selected,
                    is_highlighted,
                    &theme,
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(sp(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .child(SharedString::from(
                                            model
                                                .name_i18n
                                                .as_ref()
                                                .map(waku_client::WireTranslation::render)
                                                .unwrap_or_else(|| model.name.clone()),
                                        )),
                                )
                                .when_some(effort_label, |element, label| {
                                    element.child(
                                        div()
                                            .flex_none()
                                            .truncate()
                                            .text_size(sp(12.5))
                                            .text_color(theme.text_tertiary)
                                            .child(SharedString::from(label)),
                                    )
                                })
                                .when(fast, |element| {
                                    element.child(icon("icons/zap.svg", 11.5, theme.text_tertiary))
                                }),
                        )
                        .child(
                            div()
                                .mt(px(4.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(provider_mark(kind, 12.0, theme.text_tertiary))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(sp(12.5))
                                        .text_color(theme.text_tertiary)
                                        .child(SharedString::from(detail)),
                                ),
                        ),
                )
                .when_some(shortcut_hint, |element, hint| {
                    element.child(
                        div()
                            .flex_none()
                            .text_size(sp(11.0))
                            .text_color(theme.text_ghost)
                            .child(SharedString::from(hint)),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "favorite-model-{}-{}-{}-{}",
                            kind.id(),
                            model.id,
                            row.effort.as_deref().unwrap_or("base"),
                            row.fast
                        )))
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|element| element.bg(theme.overlay_strong))
                        .child(icon(
                            if is_favorite {
                                "icons/star-filled.svg"
                            } else {
                                "icons/star.svg"
                            },
                            14.0,
                            if is_favorite {
                                theme.favorite
                            } else {
                                theme.text_ghost
                            },
                        ))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = favorite_weak.update(cx, |this, cx| {
                                this.toggle_favorite_model(
                                    kind,
                                    favorite_model_id.clone(),
                                    favorite_effort.clone(),
                                    fast,
                                    cx,
                                );
                            });
                        }),
                )
                .on_click(move |_, window, cx| {
                    let _ = select_weak.update(cx, |this, cx| {
                        this.choose_model(kind, model_id.clone(), effort.clone(), fast, window, cx);
                    });
                    select_popover.close(window, cx);
                });
                // Starred rows are the drag-reorder surface: dragging one
                // onto another favorite takes that row's slot.
                if let Some(target) = favorite_index {
                    let label = SharedString::from(model.name.clone());
                    row_element = row_element
                        .on_drag(
                            FavoriteModelDrag {
                                index: target,
                                label,
                            },
                            move |drag, _, _, cx| {
                                cx.new(|_| FavoriteModelDragView {
                                    label: drag.label.clone(),
                                })
                            },
                        )
                        .drag_over::<FavoriteModelDrag>(move |style, _, _, _| {
                            style.bg(theme.overlay_strong)
                        })
                        .on_drop(move |drag: &FavoriteModelDrag, _, cx| {
                            let _ = drop_weak.update(cx, |this, cx| {
                                this.move_favorite_model(drag.index, target, cx);
                            });
                        });
                }
                row_element.into_any_element()
            };
            render
        });

        model_picker_panel(
            ModelPickerPanel {
                rows: available_rows.clone(),
                search: search.clone(),
                list_state: list_state.clone(),
                scrollbar_state: scrollbar_state.clone(),
                highlight,
                empty_label: empty_label.into(),
                rail_sections,
                rail_providers,
                render_row,
                on_move: Rc::new(|this, key, rows, cx| {
                    this.move_model_picker_highlight(key, rows, cx);
                }),
                on_confirm: Rc::new(|this, rows, window, cx| {
                    this.choose_highlighted_model(rows, window, cx);
                }),
                on_cycle_section: Some(Rc::new(|this, key, cx| {
                    this.cycle_model_picker_section(key, cx);
                })),
            },
            &popover,
            &theme,
            &weak,
        )
    }

    /// The provider the picker cannot switch away from. A started session
    /// keeps listing every provider — a different-provider pick routes
    /// through the switch dialog — so only a skeleton, whose unloaded
    /// transcript cannot be compacted, still locks the picker. The
    /// automation editor never locks one.
    pub(super) fn model_picker_locked_provider(&self) -> Option<ProviderKind> {
        match self.model_picker_target {
            ModelPickerTarget::Composer | ModelPickerTarget::SideChat(_) => self
                .model_picker_session()
                .filter(|session| {
                    session.provider_locked() && !self.session_detail_is_ready(session)
                })
                .map(|session| session.provider),
            ModelPickerTarget::AutomationEditor | ModelPickerTarget::QaSetup => None,
        }
    }

    /// The picker's "current" row — the composer session's effective combo, or
    /// the editor's bare provider/model pair (no effort, no tier).
    pub(super) fn model_picker_selection(
        &self,
        cx: &App,
    ) -> Option<(ProviderKind, String, Option<String>, bool)> {
        match self.model_picker_target {
            ModelPickerTarget::Composer | ModelPickerTarget::SideChat(_) => {
                self.model_picker_session().and_then(|session| {
                    self.session_model_combo(session)
                        .map(|(model, effort, fast)| (session.provider, model, effort, fast))
                })
            }
            ModelPickerTarget::QaSetup => {
                let setup = self.qa_setup.as_ref()?;
                setup
                    .model
                    .clone()
                    .map(|model| (setup.provider, model, None, false))
            }
            ModelPickerTarget::AutomationEditor => {
                let editor = self.automations_editor.as_ref()?;
                let model = editor.model.read(cx).content().trim().to_owned();
                (!model.is_empty()).then(|| (editor.provider, model, None, false))
            }
        }
    }

    /// The Auto row only exists for the composer — the editor stores a bare
    /// `provider:model` pair, so it cannot express routing.
    pub(super) fn model_picker_offers_auto_route(&self) -> bool {
        matches!(
            self.model_picker_target,
            ModelPickerTarget::Composer | ModelPickerTarget::SideChat(_)
        )
    }

    /// Composer picks carry effort and tier; the editor's bare pair cannot.
    fn model_picker_granularity(&self) -> PickerGranularity {
        match self.model_picker_target {
            ModelPickerTarget::Composer | ModelPickerTarget::SideChat(_) => {
                PickerGranularity::Combos
            }
            ModelPickerTarget::AutomationEditor | ModelPickerTarget::QaSetup => {
                PickerGranularity::Models
            }
        }
    }

    /// The composer's row list: Auto, favorites, recents, and provider blocks.
    /// A starred Auto joins the favorites in their saved order — combos for the
    /// composer, bare models for the automation editor's provider/model
    /// pair.
    pub(super) fn composer_picker_rows(&self, normalized_query: &str) -> Vec<PickerRow> {
        let picker_key = self.model_picker_daemon_key();
        let mut rows = picker_rows(
            Self::probes_on(&self.probes, picker_key),
            &PickerRowSpec {
                leading: if self.model_picker_offers_auto_route() {
                    &[PolicyRowId::Auto]
                } else {
                    &[]
                },
                provider_defaults: false,
                granularity: self.model_picker_granularity(),
                favorites: &self.state.favorite_models,
                pinned: &self.pinned_unfavorites,
                recents: &self.state.recent_model_uses,
                disabled_providers: self.disabled_providers_on(picker_key),
                locked_provider: self.model_picker_locked_provider(),
                normalized_query,
            },
        );
        if self.model_picker_offers_auto_route() {
            model_picker::place_auto_favorite(
                &mut rows,
                self.state.auto_favorite_position,
                &self.pinned_unfavorites,
            );
        }
        rows
    }

    /// Whether the composer session is routed — the picker's selection and
    /// cursor seed sit on the Auto row while it is.
    pub(super) fn composer_picker_auto_route(&self) -> bool {
        matches!(
            self.model_picker_target,
            ModelPickerTarget::Composer | ModelPickerTarget::SideChat(_)
        ) && self
            .model_picker_session()
            .is_some_and(routing::pending_auto_route)
    }

    /// Move the picker's drawn selection. Nothing is focused: the filter field
    /// keeps focus so typing continues to narrow the list.
    fn move_model_picker_highlight(
        &mut self,
        key: &str,
        rows: &[PickerRow],
        cx: &mut Context<Self>,
    ) {
        // With nothing highlighted yet the cursor sits on the session's
        // combo — the row the reveal scrolled into view — so the first arrow
        // moves relative to it rather than jumping to an end. A combo that is
        // not listed (an unknown model, an unlisted effort) keeps the old
        // behavior of starting at an edge.
        let selection = self.model_picker_selection(cx);
        let seed =
            picker_selected_row_index(selection.as_ref(), self.composer_picker_auto_route(), rows);
        if self
            .model_picker
            .move_highlight(seed, rows.len(), key)
            .is_some()
        {
            cx.notify();
        }
    }

    /// Bring the current selection's row into view whenever the picker shows
    /// the unfiltered list — on open and on a cleared query.
    ///
    /// The offset sits in the list state until the row list next paints, so
    /// it may be issued from the open toggle before the deferred panel
    /// exists, and a provider whose models are still loading reveals the row
    /// once they arrive. Without a row to reveal it falls back to the top, so
    /// a scroll offset from an earlier open never leaks into a fresh list.
    pub(super) fn reveal_selected_picker_model(&self, cx: &App) {
        let rows = self.composer_picker_rows("");
        let selection = self.model_picker_selection(cx);
        let index =
            picker_selected_row_index(selection.as_ref(), self.composer_picker_auto_route(), &rows)
                .unwrap_or(0);
        self.model_picker.reveal(index, rows.len());
    }

    /// Step the rail to the adjacent section, wrapping at both ends.
    /// `tab`/`shift-tab` land here from under the focused filter field, the
    /// same route the arrows take. A live query filters across all
    /// sections, so cycling waits until the field is cleared.
    fn cycle_model_picker_section(&mut self, key: &str, cx: &mut Context<Self>) {
        let rows = self.composer_picker_rows("");
        // Seed from the session combo's row the way the reveal lands, so the
        // first tab steps relative to the selection rather than an end.
        let selection = self.model_picker_selection(cx);
        let seed =
            picker_selected_row_index(selection.as_ref(), self.composer_picker_auto_route(), &rows)
                .unwrap_or(0);
        self.model_picker.cycle_section(&rows, seed, key, cx);
    }

    /// Take the row the selection is on, defaulting to the first so `enter`
    /// works the moment the panel opens.
    fn choose_highlighted_model(
        &mut self,
        rows: &[PickerRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = rows.get(self.model_picker.highlight.unwrap_or(0)) else {
            return;
        };
        match row {
            PickerRow::Policy(PolicyRowId::Auto | PolicyRowId::AutoFavorite(_)) => {
                self.choose_auto_route(cx)
            }
            PickerRow::Combo(row) => {
                let (kind, model_id, effort, fast) = (
                    row.provider,
                    row.model.id.clone(),
                    row.effort.clone(),
                    row.fast,
                );
                self.choose_model(kind, model_id, effort, fast, window, cx);
            }
            // The composer spec lists neither stance.
            PickerRow::Policy(PolicyRowId::NoOverride) | PickerRow::ProviderDefault(_) => {}
        }
    }

    pub(super) fn render_model_traits_control(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::current(cx);
        let session = controls.session?;
        let model = self.model_metadata_for_session(session)?;
        // Auto (Jev) chooses the effort for each turn, so don't offer a
        // manual effort control while that route is active.
        let show_reasoning_effort = !routing::pending_auto_route(session);
        if (!show_reasoning_effort || model.reasoning_efforts.is_empty())
            && model.service_tiers.is_empty()
            && model.context_windows.is_empty()
        {
            return None;
        }

        // A stored packed alias carries its traits in the id's suffix — decode
        // them so the chip shows what the session would run at.
        let packed_suffix = self
            .model_for_session(session)
            .and_then(|requested| {
                self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)
                    .and_then(|probe| {
                        waku_protocol::model_catalog::packed_catalog_model(
                            &probe.models,
                            requested,
                            session.provider,
                        )
                    })
            })
            .map(|matched| matched.suffix)
            .unwrap_or_default();
        let suffix_effort = waku_protocol::model_catalog::packed_suffix_reasoning_effort(
            &packed_suffix,
            &model.reasoning_efforts,
        );
        let suffix_tier = waku_protocol::model_catalog::packed_suffix_service_tier(
            &packed_suffix,
            &model.service_tiers,
        );

        let supports_default_reset = supports_reasoning_default_reset(session.provider);
        let mut selected_effort = session
            .reasoning_effort
            .as_deref()
            .filter(|selected| {
                model
                    .reasoning_efforts
                    .iter()
                    .any(|option| option.id == *selected)
            })
            .or(suffix_effort.as_deref())
            .map(str::to_owned);
        if selected_effort.is_none() && !supports_default_reset {
            selected_effort = model.default_reasoning_effort.clone().or_else(|| {
                model
                    .reasoning_efforts
                    .first()
                    .map(|option| option.id.clone())
            });
        }
        let effort_label = if !show_reasoning_effort || model.reasoning_efforts.is_empty() {
            None
        } else if selected_effort.is_none() {
            Some(tr!("common.default"))
        } else {
            selected_effort.as_deref().and_then(|selected| {
                model
                    .reasoning_efforts
                    .iter()
                    .find(|option| option.id == selected)
                    .map(|option| {
                        option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| option.label.clone())
                    })
            })
        };

        let selected_tier = session
            .service_tier
            .as_deref()
            .filter(|selected| {
                *selected == "default"
                    || model
                        .service_tiers
                        .iter()
                        .any(|option| option.id == *selected)
            })
            .or(suffix_tier.as_deref())
            .or(model.default_service_tier.as_deref())
            .unwrap_or("default")
            .to_owned();
        let tier_label = if selected_tier == "default" {
            tr!("models.standard")
        } else {
            model
                .service_tiers
                .iter()
                .find(|option| option.id == selected_tier)
                .map(|option| {
                    option
                        .label_i18n
                        .as_ref()
                        .map(waku_client::WireTranslation::render)
                        .unwrap_or_else(|| option.label.clone())
                })
                .unwrap_or_else(|| selected_tier.clone())
        };
        let selected_window = session
            .context_window
            .as_deref()
            .filter(|selected| {
                model
                    .context_windows
                    .iter()
                    .any(|option| option.id == *selected)
            })
            .or(model.default_context_window.as_deref())
            .or_else(|| {
                model
                    .context_windows
                    .first()
                    .map(|option| option.id.as_str())
            })
            .map(str::to_owned);
        // A non-default window changes what the session costs and how much it
        // can hold, so it reads on the chip rather than only inside the menu.
        let window_label = selected_window
            .as_deref()
            .filter(|selected| model.default_context_window.as_deref() != Some(selected))
            .and_then(|selected| {
                model
                    .context_windows
                    .iter()
                    .find(|option| option.id == selected)
                    .map(|option| {
                        option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or_else(|| option.label.clone())
                    })
            });

        let fast = selected_tier == "fast" || tier_label.eq_ignore_ascii_case("fast");
        let trigger_label = match (
            effort_label.unwrap_or_else(|| tier_label.clone()),
            window_label,
        ) {
            (label, Some(window)) => format!("{label} · {window}"),
            (label, None) => label,
        };
        let reasoning_efforts = if show_reasoning_effort {
            model.reasoning_efforts.clone()
        } else {
            Vec::new()
        };
        let service_tiers = model.service_tiers.clone();
        let context_windows = model.context_windows.clone();
        let trigger = MenuChip::new(controls.chip_id("model-traits"))
            .when(fast, |trigger| trigger.icon("icons/zap.svg", theme.accent))
            .label(trigger_label)
            .label_color(if fast {
                theme.accent
            } else {
                theme.text_tertiary
            })
            .caret(false);
        if !controls.model_pickers {
            return Some(trigger.disabled(true).into_any_element());
        }
        let weak = cx.entity().downgrade();
        let target_weak = weak.clone();
        let pick_target = controls.model_pick_target();
        let handle = self.menu_handle_with(
            controls.model_menu_id("model-traits"),
            cx,
            move |open, _, cx| {
                let _ = target_weak.update(cx, |this, cx| {
                    this.model_picker_target = if open {
                        pick_target
                    } else {
                        ModelPickerTarget::Composer
                    };
                    cx.notify();
                });
            },
        );
        Some(dropdown_menu(
            trigger
                .tooltip(tr!("models.options"))
                // ⌘E only cycles effort — a tier/window-only model has no
                // ladder for it to step through, so the hint stays off.
                // The chord belongs to the session column's composer.
                .when(
                    !model.reasoning_efforts.is_empty() && controls.interactive,
                    |trigger| {
                        trigger.shortcut_action(&CycleReasoningEffort {
                            direction: EffortCycleDirection::Forward,
                        })
                    },
                )
                .selected(handle.is_open()),
            "model-traits-menu",
            &handle,
            MenuAlign::AboveLeft,
            move |_| {
                let mut items = Vec::new();
                if !reasoning_efforts.is_empty() {
                    items.push(MenuItem::Header(tr!("models.reasoning").into()));
                    if supports_default_reset {
                        let weak_default = weak.clone();
                        items.push(
                            traits_choice(theme, tr!("common.default"), selected_effort.is_none())
                                .on_click(move |_, cx| {
                                    let _ = weak_default.update(cx, |this, cx| {
                                        this.clear_reasoning_effort(cx);
                                    });
                                }),
                        );
                    }
                    for option in reasoning_efforts.clone() {
                        let weak = weak.clone();
                        let label = option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or(option.label);
                        let effort = option.id;
                        let selected = selected_effort.as_deref() == Some(effort.as_str());
                        items.push(
                            traits_choice(theme, label, selected).on_click(move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_reasoning_effort(effort.clone(), cx);
                                });
                            }),
                        );
                    }
                }
                if !service_tiers.is_empty() {
                    if !reasoning_efforts.is_empty() {
                        items.push(MenuItem::Separator);
                    }
                    items.push(MenuItem::Header(tr!("models.service_tier").into()));
                    let weak_standard = weak.clone();
                    items.push(
                        traits_choice(theme, tr!("models.standard"), selected_tier == "default")
                            .on_click(move |_, cx| {
                                let _ = weak_standard.update(cx, |this, cx| {
                                    this.set_service_tier("default".to_owned(), cx);
                                });
                            }),
                    );
                    for option in service_tiers.clone() {
                        let weak = weak.clone();
                        let label = option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or(option.label);
                        let tier = option.id;
                        let selected = selected_tier == tier;
                        items.push(
                            traits_choice(theme, label, selected).on_click(move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_service_tier(tier.clone(), cx);
                                });
                            }),
                        );
                    }
                }
                if !context_windows.is_empty() {
                    if !reasoning_efforts.is_empty() || !service_tiers.is_empty() {
                        items.push(MenuItem::Separator);
                    }
                    items.push(MenuItem::Header(tr!("models.context_window").into()));
                    for option in context_windows.clone() {
                        let weak = weak.clone();
                        let label = option
                            .label_i18n
                            .as_ref()
                            .map(waku_client::WireTranslation::render)
                            .unwrap_or(option.label);
                        let window = option.id;
                        let selected = selected_window.as_deref() == Some(window.as_str());
                        items.push(
                            traits_choice(theme, label, selected).on_click(move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_context_window(window.clone(), cx);
                                });
                            }),
                        );
                    }
                }
                items
            },
        ))
    }

    pub(super) fn render_access_control(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = controls
            .session
            .filter(|session| self.session_detail_is_ready(session))?;
        let selected_mode = session.runtime_mode;
        let theme = Theme::current(cx);
        let environment = session.environment();
        let sandbox_enabled = self.state.sandbox_experiment_enabled;
        let provider = session.provider;
        let provider_sandboxable = provider.supports_sandbox();
        let provider_cloud = provider.supports_cloud();
        let trigger = MenuChip::new(controls.chip_id("runtime-mode"))
            // Non-local sessions trade the mode glyph for the
            // environment's — the same icon the badge wears while the
            // task runs. The experiment gate keeps a hidden feature
            // from leaking an icon.
            .icon(
                if sandbox_enabled && !environment.is_local() {
                    environment.icon()
                } else {
                    selected_mode.icon()
                },
                theme.text_tertiary,
            )
            .icon_size(14.0)
            .label(selected_mode.label())
            .caret(false);
        if !controls.interactive {
            return Some(trigger.disabled(true).into_any_element());
        }
        // The environment is provisioned when the session boots — a started
        // task's section still shows where it runs, but no longer changes it.
        let started = session.has_started();
        // Switching access posture restarts the driver, so the mode rows read
        // but don't pick while a turn is live — same gate as the model picker.
        let busy = session.is_busy();
        let weak = cx.entity().downgrade();
        let handle = self.menu_handle(RUNTIME_MODE_MENU_ID, cx);
        // One row shape for both sections: leading icon, label over a
        // description, a trailing check on the live choice. `enabled` dims a
        // row that can only be read, not picked.
        let choice_row = Rc::new(
            move |icon_path: &'static str,
                  label: String,
                  description: String,
                  selected: bool,
                  enabled: bool| {
                div()
                    .w(px(288.0))
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(icon_path, 14.0, theme.text_tertiary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(sp(12.5))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if enabled {
                                        theme.text
                                    } else {
                                        theme.text_tertiary
                                    })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .mt(px(2.0))
                                    .text_size(sp(12.5))
                                    .line_height(sp(14.0))
                                    .whitespace_normal()
                                    .text_color(theme.text_tertiary)
                                    .child(description),
                            ),
                    )
                    .when(selected, |element| {
                        element.child(icon("icons/check.svg", 11.0, theme.text_tertiary))
                    })
                    .into_any_element()
            },
        );
        Some(dropdown_menu(
            trigger
                .selected(handle.is_open())
                .tooltip(tr!("mode.choose"))
                .shortcut_action(&ToggleRuntimeModePicker),
            "runtime-mode-menu",
            &handle,
            MenuAlign::AboveLeft,
            move |_| {
                let mut items: Vec<MenuItem> = RuntimeMode::ACCESS_OPTIONS
                    .into_iter()
                    .map(|option| {
                        let weak = weak.clone();
                        let choice_row = choice_row.clone();
                        let selected = option == selected_mode;
                        let row = MenuItem::custom(move |_, _| {
                            choice_row(
                                option.icon(),
                                option.label(),
                                option.description(),
                                selected,
                                !busy,
                            )
                        });
                        // No `on_click` while a turn runs — switching posture
                        // would restart the driver and cancel the turn.
                        if busy {
                            row
                        } else {
                            row.on_click(move |window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_runtime_mode(option, window, cx)
                                });
                            })
                        }
                    })
                    .collect();
                if sandbox_enabled {
                    items.push(MenuItem::Separator);
                    items.push(MenuItem::Header(tr!("sandbox.environment").into()));
                    let mut rows = vec![
                        (
                            SessionEnvironment::Local,
                            tr!("sandbox.this_mac"),
                            tr!("sandbox.this_mac_description"),
                        ),
                        (
                            SessionEnvironment::Sandbox,
                            tr!("sandbox.sandbox_vm"),
                            tr!("sandbox.sandbox_vm_description"),
                        ),
                    ];
                    // The cloud row names its provider — the remote
                    // environment is provider-owned, not interchangeable.
                    if provider_cloud {
                        rows.push((
                            SessionEnvironment::Cloud,
                            tr!("sandbox.provider_cloud", provider = provider.display_name()),
                            tr!(
                                "sandbox.provider_cloud_description",
                                provider = provider.display_name()
                            ),
                        ));
                    }
                    for (value, label, description) in rows {
                        // A provider without a guest build still lists the
                        // choice — the row explains why starting it would
                        // fail rather than silently disabling.
                        let description = if value.is_sandbox() && !provider_sandboxable {
                            tr!(
                                "sandbox.sandbox_vm_unsupported",
                                provider = provider.display_name()
                            )
                        } else {
                            description
                        };
                        let icon_path = value.icon();
                        let selected = value == environment;
                        let weak = weak.clone();
                        let choice_row = choice_row.clone();
                        let row = MenuItem::custom(move |_, _| {
                            choice_row(
                                icon_path,
                                label.clone(),
                                description.clone(),
                                selected,
                                !started,
                            )
                        });
                        // No `on_click` once the session exists — the row
                        // reports the environment rather than choosing it.
                        items.push(if started {
                            row
                        } else {
                            row.on_click(move |_, cx| {
                                let _ = weak.update(cx, |this, cx| this.set_environment(value, cx));
                            })
                        });
                    }
                }
                items
            },
        ))
    }

    pub(super) fn render_agent_preset_control(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = controls
            .session
            .filter(|session| session.provider == ProviderKind::DeepSeek)?;
        if session.has_started() || session.is_busy() {
            return None;
        }
        let presets = self
            .provider_probe_on(
                self.daemons.session_owner(session.id),
                ProviderKind::DeepSeek,
            )
            .map(|probe| probe.agent_presets.clone())
            .unwrap_or_default();
        if presets.is_empty() {
            return None;
        }
        let selected_id = self.agent_preset_for_session(session)?;
        let selected_label = self.agent_preset_label_for_session(session)?;
        let theme = Theme::current(cx);
        let trigger = MenuChip::new(controls.chip_id("agent-preset"))
            .icon("icons/bot.svg", theme.text_tertiary)
            .label(selected_label)
            .caret(false);
        if !controls.model_pickers {
            return Some(trigger.disabled(true).into_any_element());
        }
        let weak = cx.entity().downgrade();
        let refresh_weak = weak.clone();
        let pick_target = controls.model_pick_target();
        let handle = self.menu_handle_with(
            controls.model_menu_id("agent-preset"),
            cx,
            move |open, _, cx| {
                let _ = refresh_weak.update(cx, |this, cx| {
                    this.model_picker_target = if open {
                        pick_target
                    } else {
                        ModelPickerTarget::Composer
                    };
                    cx.notify();
                    if open {
                        this.refresh_provider_model_discovery_on(
                            this.model_picker_daemon_key(),
                            ProviderKind::DeepSeek,
                        );
                    }
                });
            },
        );
        let trigger = trigger.selected(handle.is_open());

        Some(dropdown_menu(
            trigger,
            "agent-preset-menu",
            &handle,
            MenuAlign::AboveLeft,
            move |_| {
                presets
                    .clone()
                    .into_iter()
                    .map(|preset| {
                        let weak = weak.clone();
                        let preset_id = preset.id.clone();
                        let selected = preset_id == selected_id;
                        let name = if preset.is_custom {
                            format!("{} · {}", preset.display_name(), tr!("agent_preset.custom"))
                        } else {
                            preset.display_name()
                        };
                        let description = preset
                            .display_description()
                            .unwrap_or_else(|| tr!("agent_preset.no_description"))
                            // GPUI wraps at Unicode line-break opportunities,
                            // but an underscored tool name is otherwise one
                            // indivisible word. The zero-width spaces preserve
                            // its visible spelling while allowing the menu to
                            // keep it inside the card.
                            .replace('_', "_\u{200b}");
                        MenuItem::custom(move |_, _| {
                            div()
                                .w(px(340.0))
                                .py(px(5.0))
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .w_full()
                                                .truncate()
                                                .text_size(sp(12.5))
                                                .font_weight(if selected {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(theme.text)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .mt(px(2.0))
                                                .text_size(sp(12.5))
                                                .line_height(sp(14.0))
                                                .whitespace_normal()
                                                .overflow_hidden()
                                                .text_color(theme.text_tertiary)
                                                .child(description.clone()),
                                        ),
                                )
                                .when(selected, |element| {
                                    element.child(icon(
                                        "icons/check.svg",
                                        11.0,
                                        theme.text_tertiary,
                                    ))
                                })
                                .into_any_element()
                        })
                        .on_click(move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.set_agent_preset(preset_id.clone(), cx);
                            });
                        })
                    })
                    .collect()
            },
        ))
    }

    /// The thread-goal chip: present only while the provider reports a goal,
    /// it pairs a target icon with the status phrase (and budget consumption)
    /// and opens the goal dialog. `/goal` is the keyboard route to the same
    /// surface.
    pub(super) fn render_goal_control(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = controls.session?;
        let goal = session.thread_goal.as_ref()?;
        let session_id = session.id;
        let theme = Theme::current(cx);
        let color = super::goal_dialog::goal_status_color(goal.status, &theme);
        // Elapsed pursuit time accrues only while a turn actually runs,
        // matching how the provider accounts it.
        let live_elapsed_seconds = (goal.status == crate::model::ThreadGoalStatus::Active
            && session.is_busy())
        .then(|| self.goal_observed_at.get(&session_id))
        .flatten()
        .map_or(0, |observed| observed.elapsed().as_secs() as i64);
        let label = super::goal_dialog::goal_chip_label(goal, live_elapsed_seconds);
        let objective = goal.objective.clone();
        let weak = cx.entity().downgrade();
        Some(
            div()
                .id(controls.chip_id("composer-goal"))
                .h(px(24.0))
                .px(px(7.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_default()
                .text_size(sp(12.5))
                .line_height(sp(14.0))
                .text_color(color)
                .child(icon("icons/target.svg", 10.5, color))
                .child(div().max_w(px(220.0)).truncate().child(label))
                .hover(|element| element.bg(theme.overlay))
                .tooltip(Tooltip::text_wrapped(objective))
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.request_goal_dialog(session_id, None, false, cx);
                    });
                })
                .into_any_element(),
        )
    }

    /// Stage files dropped onto the main task column.
    pub(super) fn stage_dropped_files(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stage_dropped_files_for(&ComposerCard::Main, paths, window, cx);
    }

    fn stage_dropped_files_for(
        &mut self,
        surface: &ComposerCard,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.stage_attachment_paths(surface, paths.paths(), cx) {
            return;
        }
        let focus = self.surface_composer(surface).read(cx).focus();
        window.focus(&focus, cx);
    }

    /// The session a composer submission would go to right now — Big
    /// Picture's targeted card when the overlay is open, otherwise the
    /// selected session.
    pub(super) fn composer_target_session(&self) -> Option<Uuid> {
        self.big_picture.target().or(self.state.selected_session)
    }

    /// Stage a task dragged from the sidebar as an inline session atom on
    /// `surface`'s field — the marker splices in at the caret so the
    /// reference holds its place in the prompt like a mention. Dropping a
    /// task onto the composer that already addresses it is a no-op, as is
    /// dropping one already staged.
    pub(super) fn stage_session_reference_for(
        &mut self,
        surface: &ComposerCard,
        session_id: Uuid,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.surface_session_atom_allowed(surface, session_id) {
            return;
        }
        let composer = self.surface_composer(surface);
        let marker = composer.update(cx, |composer, cx| composer.insert_inline_marker(cx));
        self.record_session_atom_for(surface, session_id, title, marker, cx);
        let focus = composer.read(cx).focus();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Stage a deliverable dragged from the sidebar as an inline reference
    /// atom on `surface`'s field — the ref half of
    /// [`Self::stage_session_reference_for`]. The drop lands only where the
    /// `@` pool would offer the reference: a surface owned by the boss of
    /// the daemon that published it. Anywhere else the `deliverable_id`
    /// token would resolve against the wrong boss — or name nothing at all.
    pub(super) fn stage_deliverable_reference_for(
        &mut self,
        surface: &ComposerCard,
        drag: &SidebarDeliverableDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.surface_boss_key(surface) != Some(drag.key) {
            return;
        }
        let reference = ComposerRef {
            kind: waku_protocol::model::AtomRefKind::Deliverable,
            name: drag.name.clone(),
            target: SharedString::from(drag.deliverable_id.to_string()),
            detail: drag.detail.clone(),
        };
        if !self.surface_ref_atom_allowed(surface, reference.kind, &reference.target) {
            return;
        }
        let composer = self.surface_composer(surface);
        let marker = composer.update(cx, |composer, cx| composer.insert_inline_marker(cx));
        self.record_ref_atom_for(surface, reference, marker, cx);
        let focus = composer.read(cx).focus();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Push the atoms into the field, in marker order — the painted text
    /// substitutes each [`INLINE_ATOM_MARKER`] for its atom's chip.
    pub(super) fn sync_inline_atoms(&mut self, cx: &mut Context<Self>) {
        let avatars = self.session_atom_avatars(&self.composer_inline_atoms);
        let atoms = inline_atom_paints(
            &self.composer_inline_atoms,
            &planning_session_ids(&self.state.sessions),
            &avatars,
        );
        self.composer
            .update(cx, |composer, cx| composer.set_inline_atoms(atoms, cx));
    }

    /// The lane's version of [`Self::sync_inline_atoms`].
    pub(super) fn sync_side_chat_atoms(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let planning = planning_session_ids(&self.state.sessions);
        let avatars = self
            .side_chat_composers
            .get(&session_id)
            .map(|chat| self.session_atom_avatars(&chat.atoms))
            .unwrap_or_default();
        let Some(chat) = self.side_chat_composers.get_mut(&session_id) else {
            return;
        };
        let painted = inline_atom_paints(&chat.atoms, &planning, &avatars);
        chat.composer
            .update(cx, |composer, cx| composer.set_inline_atoms(painted, cx));
    }

    /// A fold-in paste into a side chat's field: the text lives as an atom
    /// until submit — a lane draft takes no daemon blob hop.
    pub(super) fn stage_side_chat_pasted_text(
        &mut self,
        session_id: Uuid,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.side_chat_composers.get_mut(&session_id) else {
            return;
        };
        let marker = chat
            .composer
            .update(cx, |composer, cx| composer.insert_inline_marker(cx));
        chat.atoms.push(ComposerInlineAtom {
            marker,
            revision: Uuid::new_v4(),
            paste_category: None,
            kind: ComposerAtomKind::PastedText(text),
        });
        chat.atoms.sort_by_key(|atom| atom.marker);
        self.sync_side_chat_atoms(session_id, cx);
        cx.notify();
    }

    /// A click on a lane atom's chip: a pasted block opens its text in the
    /// right panel — the lane has no floating editor, so the panel is its
    /// only view — and other atoms keep their double-click activation.
    pub(super) fn click_side_chat_atom(
        &mut self,
        session_id: Uuid,
        marker: usize,
        cx: &mut Context<Self>,
    ) {
        let paste = self
            .side_chat_composers
            .get(&session_id)
            .and_then(|chat| chat.atoms.iter().find(|atom| atom.marker == marker))
            .and_then(|atom| match &atom.kind {
                ComposerAtomKind::PastedText(text) => Some((atom.revision, text.clone())),
                ComposerAtomKind::SessionRef { .. } | ComposerAtomKind::Ref(_) => None,
            });
        if let Some((revision, text)) = paste {
            self.open_pasted_atom_text(revision, text, cx);
        }
    }

    /// Double-click on a lane atom: a session reference opens its task; a
    /// folded paste opens its right-panel view, the lane's only affordance.
    pub(super) fn activate_side_chat_atom(
        &mut self,
        session_id: Uuid,
        marker: usize,
        cx: &mut Context<Self>,
    ) {
        let atom = self
            .side_chat_composers
            .get(&session_id)
            .and_then(|chat| chat.atoms.iter().find(|atom| atom.marker == marker))
            .map(|atom| (atom.revision, atom.kind.clone()));
        match atom {
            Some((
                _,
                ComposerAtomKind::SessionRef {
                    session_id: target, ..
                },
            )) => self.select_session(target, cx),
            Some((revision, ComposerAtomKind::PastedText(text))) => {
                self.open_pasted_atom_text(revision, text, cx)
            }
            Some((_, ComposerAtomKind::Ref(_))) | None => {}
        }
        cx.notify();
    }

    /// The lane's remap: each splice can move or drop the markers the chat's
    /// atoms anchor to.
    pub(super) fn remap_side_chat_atoms(
        &mut self,
        session_id: Uuid,
        splice: &ComposerSplice,
        cx: &mut Context<Self>,
    ) {
        let planning = planning_session_ids(&self.state.sessions);
        let avatars = self
            .side_chat_composers
            .get(&session_id)
            .map(|chat| self.session_atom_avatars(&chat.atoms))
            .unwrap_or_default();
        let Some(chat) = self.side_chat_composers.get_mut(&session_id) else {
            return;
        };
        if chat.atoms.is_empty() && splice.0.pasted_atoms.is_none() {
            return;
        }
        let composer = chat.composer.clone();
        remap_atoms_for_splice(&composer, &mut chat.atoms, splice, &planning, &avatars, cx);
    }

    pub(super) fn attachment_draft_key(&self, surface: &ComposerCard) -> Option<ComposerDraftKey> {
        match surface {
            ComposerCard::Main => self.composer_draft_key(),
            ComposerCard::SideChat {
                session_id,
                composer,
            } => self
                .side_chat_composers
                .get(session_id)
                .filter(|chat| chat.composer == *composer)
                .map(|_| ComposerDraftKey::Session(*session_id)),
        }
    }

    fn pick_composer_attachment(
        &self,
        surface: ComposerCard,
        directory: bool,
        focus_restore: FocusHandle,
        cx: &mut Context<Self>,
    ) {
        let draft_owner = self.attachment_draft_key(&surface);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: !directory,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if draft_owner.is_some() && this.attachment_draft_key(&surface) == draft_owner {
                    window.focus(&focus_restore, cx);
                    if let Ok(Ok(Some(paths))) = result {
                        this.stage_attachment_paths(&surface, &paths, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn render_attachment_control(
        &self,
        surface: &ComposerCard,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let handle = self.menu_handle(controls.model_menu_id("composer-attachment"), cx);
        let weak = cx.entity().downgrade();
        let surface = surface.clone();
        let focus_restore = controls.focus_restore.clone();
        dropdown_menu_on_hover(
            crate::ui::icon_button_sized(
                controls.chip_id("composer-attachment"),
                "icons/plus.svg",
                theme,
                theme.text_secondary,
                14.,
            )
            .size(px(28.0))
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .aria_label(tr!("composer.attach")),
            controls.chip_id("composer-attachment-menu"),
            &handle,
            MenuAlign::AboveLeft,
            move |_| {
                [false, true]
                    .into_iter()
                    .map(|directory| {
                        let weak = weak.clone();
                        let surface = surface.clone();
                        let focus_restore = focus_restore.clone();
                        MenuItem::new(
                            if directory {
                                tr!("composer.attach_folder")
                            } else {
                                tr!("composer.attach_files")
                            },
                            move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.pick_composer_attachment(
                                        surface.clone(),
                                        directory,
                                        focus_restore.clone(),
                                        cx,
                                    );
                                });
                            },
                        )
                        .icon(if directory {
                            "icons/folder.svg"
                        } else {
                            "icons/file.svg"
                        })
                    })
                    .collect()
            },
        )
    }

    pub(super) fn composer_attachments_mut(
        &mut self,
        surface: &ComposerCard,
    ) -> Option<&mut Vec<ComposerAttachment>> {
        match surface {
            ComposerCard::Main => Some(&mut self.composer_attachments),
            ComposerCard::SideChat {
                session_id,
                composer,
            } => self
                .side_chat_composers
                .get_mut(session_id)
                .filter(|chat| chat.composer == *composer)
                .map(|chat| &mut chat.attachments),
        }
    }

    pub(super) fn composer_attachments_edited(
        &mut self,
        surface: &ComposerCard,
        cx: &mut Context<Self>,
    ) {
        if matches!(surface, ComposerCard::Main) {
            self.schedule_composer_draft_save(cx);
        }
        cx.notify();
    }

    fn stage_attachment_paths(
        &mut self,
        surface: &ComposerCard,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let paths = paths.to_vec();
        let draft_owner = self.attachment_draft_key(surface);
        let daemon = draft_owner.and_then(|key| self.daemon_for_draft_key(key));
        let Some(daemon) = daemon else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return false;
        };
        let surface = surface.clone();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut stored = Vec::with_capacity(paths.len());
                    for source_path in paths {
                        let (name, upload, image_bytes) =
                            attachment_upload_from_path(&source_path)?;
                        let is_image = image_bytes.is_some();
                        let preview_image = image_bytes.and_then(|bytes| {
                            image_preview::image_format_for_name(&name)
                                .map(|format| Arc::new(gpui::Image::from_bytes(format, bytes)))
                        });
                        let response = daemon.client().request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::ImportAttachment { name, upload },
                        )?;
                        let waku_client::ResponsePayload::AttachmentStored { attachment } =
                            response
                        else {
                            anyhow::bail!("the daemon returned an invalid attachment response");
                        };
                        stored.push((attachment, preview_image, is_image));
                    }
                    Ok::<_, anyhow::Error>(stored)
                })
                .await;
            let _ = waku.update(cx, |waku, cx| match result {
                Ok(stored) => {
                    if waku.attachment_draft_key(&surface) != draft_owner {
                        return;
                    }
                    let mut changed = false;
                    for (attachment, preview_image, is_image) in stored {
                        changed |= waku.stage_daemon_attachment(
                            &surface,
                            attachment.path,
                            attachment.name,
                            attachment.is_dir,
                            is_image,
                            attachment.reference,
                            preview_image,
                            None,
                        );
                    }
                    if changed {
                        waku.composer_attachments_edited(&surface, cx);
                    }
                }
                Err(error) => {
                    waku.show_toast(error.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    fn stage_daemon_attachment(
        &mut self,
        surface: &ComposerCard,
        path: PathBuf,
        name: String,
        is_dir: bool,
        is_image: bool,
        reference: String,
        client_preview_image: Option<Arc<gpui::Image>>,
        pasted_text_preview: Option<String>,
    ) -> bool {
        let Some(attachments) = self.composer_attachments_mut(surface) else {
            return false;
        };
        if attachments.iter().any(|attachment| {
            attachment.path == path
                || attachment.blob_reference.as_deref() == Some(reference.as_str())
        }) {
            return false;
        }
        let mut mention = path.display().to_string();
        if is_dir && !mention.ends_with('/') {
            mention.push('/');
        }
        attachments.push(ComposerAttachment {
            path,
            client_preview_image,
            crop: None,
            mention,
            name: SharedString::from(name),
            is_dir,
            is_image,
            blob_reference: Some(reference),
            pasted_text_preview,
            session_id: None,
        });
        true
    }

    /// Stage the clipboard's primary image/file representation. On-disk paths
    /// reuse drop handling immediately; raw image bytes are copied into Goddard's
    /// durable blob store on the background executor before their chip appears.
    pub(super) fn stage_pasted_attachments(
        &mut self,
        surface: &ComposerCard,
        entries: Vec<ClipboardEntry>,
        cx: &mut Context<Self>,
    ) {
        let mut paths = Vec::new();
        let mut images = Vec::new();
        for entry in entries {
            match entry {
                ClipboardEntry::Image(image) if !image.bytes.is_empty() => images.push(image),
                ClipboardEntry::ExternalPaths(external) => {
                    paths.extend(external.paths().iter().cloned())
                }
                ClipboardEntry::String(_) | ClipboardEntry::Image(_) => {}
            }
        }
        self.stage_attachment_paths(surface, &paths, cx);
        if images.is_empty() {
            return;
        }

        let draft_owner = self.attachment_draft_key(surface);
        let daemon = draft_owner.and_then(|key| self.daemon_for_draft_key(key));
        let Some(daemon) = daemon else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let surface = surface.clone();
        cx.spawn(async move |waku, cx| {
            let stored = cx
                .background_executor()
                .spawn(async move {
                    let image_count = images.len();
                    images
                        .into_iter()
                        .enumerate()
                        .map(|(index, image)| {
                            let preview_image = Arc::new(image);
                            let bytes = preview_image.bytes.clone();
                            let response = daemon
                                .client()
                                .request(
                                    Uuid::nil(),
                                    Uuid::nil(),
                                    waku_client::Command::StoreBlob {
                                        mime_type: preview_image.format.mime_type().to_owned(),
                                        bytes,
                                    },
                                )
                                .map_err(|error| error.to_string())?;
                            let waku_client::ResponsePayload::BlobStored { reference, path } =
                                response
                            else {
                                return Err("the daemon returned an invalid blob response".into());
                            };
                            let extension = path
                                .extension()
                                .and_then(|extension| extension.to_str())
                                .unwrap_or("png");
                            let name = if image_count == 1 {
                                format!("image.{extension}")
                            } else {
                                format!("image-{}.{extension}", index + 1)
                            };
                            Ok::<_, String>((path, name, reference, preview_image))
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .await;
            let _ = waku.update(cx, |waku, cx| match stored {
                Ok(stored) => {
                    if waku.attachment_draft_key(&surface) != draft_owner {
                        return;
                    }
                    let mut staged = false;
                    for (path, name, reference, preview_image) in stored {
                        staged |= waku.stage_daemon_attachment(
                            &surface,
                            path,
                            name,
                            false,
                            true,
                            reference,
                            Some(preview_image),
                            None,
                        );
                    }
                    if staged {
                        waku.composer_attachments_edited(&surface, cx);
                    }
                }
                Err(error) => {
                    waku.show_toast(tr!("errors.store_pasted_image", error = error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A text paste the field refused to splice. Past
    /// [`PASTED_TEXT_FILE_BYTES`] the text takes the same durable route as a
    /// pasted image — a `.txt` blob that submits as an ordinary file
    /// attachment; under it the paste folds into the field as an inline
    /// atom at the caret, and still joins the submission verbatim.
    pub(super) fn stage_pasted_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.stage_text_block(text, None, PASTED_TEXT_FILE_NAME, cx);
    }

    pub(super) fn stage_wireframe_feedback(&mut self, text: String, cx: &mut Context<Self>) {
        if self.composer_inline_atoms.iter().any(|atom| {
            matches!(&atom.kind, ComposerAtomKind::PastedText(staged) if staged.trim() == text.trim())
        }) {
            return;
        }
        self.stage_text_block(
            text,
            Some(WIREFRAME_FEEDBACK_LABEL),
            "wireframe-feedback.txt",
            cx,
        );
    }

    pub(super) fn stage_saved_wireframe_comment(
        &mut self,
        owner: crate::persistence::ComposerDraftKey,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let owner = self.rotated_draft_key(owner);
        if self.composer_draft_key() == Some(owner) {
            self.stage_wireframe_feedback(text, cx);
            return;
        }
        if self.draft_key_incognito(owner) {
            return;
        }
        let mut draft = self.composer_drafts.get(owner).cloned().unwrap_or_default();
        let payload = text.trim();
        if draft.inline_atoms.iter().any(|atom| {
            matches!(&atom.kind, crate::persistence::ComposerDraftInlineAtomKind::PastedText { text, .. } if text.trim() == payload)
        }) {
            return;
        }
        if !draft.text.is_empty() {
            draft.text.push_str("\n\n");
        }
        let offset = draft.text.len();
        draft.text.push_str(payload);
        draft
            .inline_atoms
            .push(crate::persistence::ComposerDraftInlineAtom {
                offset,
                length: payload.len(),
                revision: Uuid::new_v4(),
                kind: crate::persistence::ComposerDraftInlineAtomKind::PastedText {
                    text,
                    paste_category: Some(WIREFRAME_FEEDBACK_LABEL.to_owned()),
                },
            });
        self.composer_drafts.set(owner, draft);
        self.schedule_composer_draft_save(cx);
        cx.notify();
    }

    fn stage_text_block(
        &mut self,
        text: String,
        label: Option<&str>,
        file_name: &'static str,
        cx: &mut Context<Self>,
    ) {
        if text.len() <= PASTED_TEXT_FILE_BYTES {
            let revision = Uuid::new_v4();
            let marker = self.composer.update(cx, |composer, cx| {
                if label.is_some() {
                    let end = composer.content(cx).len();
                    composer.insert_inline_marker_at(end..end, cx)
                } else {
                    composer.insert_inline_marker(cx)
                }
            });
            self.composer_inline_atoms.push(ComposerInlineAtom {
                marker,
                revision,
                paste_category: label.map(str::to_owned),
                kind: ComposerAtomKind::PastedText(text),
            });
            self.composer_inline_atoms.sort_by_key(|atom| atom.marker);
            self.sync_inline_atoms(cx);
            if label.is_none() {
                self.classify_pasted_atom(revision, cx);
            }
            self.schedule_composer_draft_save(cx);
            cx.notify();
            return;
        }
        let draft_owner = self.composer_draft_key();
        let daemon = draft_owner.and_then(|key| self.daemon_for_draft_key(key));
        let Some(daemon) = daemon else {
            self.show_toast(tr!("errors.daemon_disconnected"));
            cx.notify();
            return;
        };
        let preview = pasted_text_preview(&text);
        cx.spawn(async move |waku, cx| {
            let stored = cx
                .background_executor()
                .spawn(async move {
                    let response = daemon
                        .client()
                        .request(
                            Uuid::nil(),
                            Uuid::nil(),
                            waku_client::Command::StoreBlob {
                                mime_type: "text/plain".to_owned(),
                                bytes: text.into_bytes(),
                            },
                        )
                        .map_err(|error| error.to_string())?;
                    let waku_client::ResponsePayload::BlobStored { reference, path } = response
                    else {
                        return Err("the daemon returned an invalid blob response".into());
                    };
                    Ok::<_, String>((path, reference))
                })
                .await;
            let _ = waku.update(cx, |waku, cx| match stored {
                Ok((path, reference)) => {
                    if waku.composer_draft_key() != draft_owner {
                        return;
                    }
                    if waku.stage_daemon_attachment(
                        &ComposerCard::Main,
                        path,
                        file_name.to_owned(),
                        false,
                        false,
                        reference,
                        None,
                        Some(preview.clone()),
                    ) {
                        waku.schedule_composer_draft_save(cx);
                        cx.notify();
                    }
                }
                Err(error) => {
                    waku.show_toast(tr!("errors.store_pasted_text", error = error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A click on an atom's painted label — the field reports the marker's
    /// byte offset. A paste atom opens its text in the right panel, like the
    /// `.txt` chip; a session atom keeps double-click as its activation, so
    /// the caret placement the field already did is the whole answer.
    pub(super) fn click_inline_atom(&mut self, marker: usize, cx: &mut Context<Self>) {
        // An open editor commits its edit to its own atom first — the same
        // contract opening a second editor used to keep, and a commit can
        // bump this atom's revision, so the text lookup follows it.
        self.commit_pasted_text_editor(cx);
        let paste = self
            .composer_inline_atoms
            .iter()
            .find(|atom| {
                atom.marker == marker && matches!(atom.kind, ComposerAtomKind::PastedText(_))
            })
            .and_then(|atom| match &atom.kind {
                ComposerAtomKind::PastedText(text) => Some((atom.revision, text.clone())),
                ComposerAtomKind::SessionRef { .. } | ComposerAtomKind::Ref(_) => None,
            });
        if let Some((revision, text)) = paste {
            self.open_pasted_atom_text(revision, text, cx);
        }
    }

    /// A double-click on an atom's painted label — the field reports the
    /// marker's byte offset. A pasted block opens its floating editor, so
    /// double-click is the edit gesture behind single-click's view; a
    /// session atom opens its session.
    pub(super) fn activate_inline_atom(&mut self, marker: usize, cx: &mut Context<Self>) {
        let kind = self
            .composer_inline_atoms
            .iter()
            .find(|atom| atom.marker == marker)
            .map(|atom| atom.kind.clone());
        match kind {
            Some(ComposerAtomKind::PastedText(_)) => self.open_pasted_atom_editor(marker, cx),
            Some(ComposerAtomKind::SessionRef { session_id, .. }) => {
                self.select_session(session_id, cx)
            }
            Some(ComposerAtomKind::Ref(_)) | None => {}
        }
        cx.notify();
    }

    /// Open the paste atom's floating editor; the card anchors to the
    /// chip's painted bounds in [`Self::render_pasted_text_editor`]. The
    /// field carries the atom's text — click-outside commits it back,
    /// Escape discards.
    fn open_pasted_atom_editor(&mut self, marker: usize, cx: &mut Context<Self>) {
        let Some(text) = self
            .composer_inline_atoms
            .iter()
            .find(|atom| atom.marker == marker)
            .and_then(|atom| match &atom.kind {
                ComposerAtomKind::PastedText(text) => Some(text.clone()),
                ComposerAtomKind::SessionRef { .. } | ComposerAtomKind::Ref(_) => None,
            })
        else {
            return;
        };
        // One editor at a time — an already-open one commits its edit to
        // its own atom first.
        self.commit_pasted_text_editor(cx);
        let previous_focus = self
            .window_handle
            .update(cx, |_, window, cx| window.focused(cx))
            .ok()
            .flatten();
        self.pasted_text_editor = Some(PastedTextEditor {
            marker,
            previous_focus,
        });
        self.pasted_text_input
            .update(cx, |input, cx| input.set_content(text, cx));
        // The card is a deferred element; its focus handle joins the
        // dispatch tree only after the deferred draw, so focus lands two
        // frames out — the annotation editor's timing.
        let focus = self.pasted_text_input.read(cx).focus();
        let _ = self.window_handle.update(cx, |_, window, _| {
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        });
        cx.notify();
    }

    /// Write the field's text back onto the atom and close the editor — an
    /// emptied paste deletes the atom outright, the same commit contract the
    /// annotation editor keeps.
    pub(super) fn commit_pasted_text_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.pasted_text_editor.take() else {
            return;
        };
        let text = self.pasted_text_input.read(cx).content().to_owned();
        if text.trim().is_empty() {
            self.remove_atom_marker(editor.marker, cx);
        } else {
            let mut revision = None;
            if let Some(atom) = self
                .composer_inline_atoms
                .iter_mut()
                .find(|atom| atom.marker == editor.marker)
                && let ComposerAtomKind::PastedText(slot) = &mut atom.kind
                && *slot != text
            {
                *slot = text;
                atom.revision = Uuid::new_v4();
                atom.paste_category = None;
                revision = Some(atom.revision);
            }
            if let Some(revision) = revision {
                self.sync_inline_atoms(cx);
                self.classify_pasted_atom(revision, cx);
            }
        }
        self.schedule_composer_draft_save(cx);
        self.restore_pasted_editor_focus(editor.previous_focus, cx);
        cx.notify();
    }

    /// Escape: close without writing — the atom keeps its text.
    fn discard_pasted_text_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.pasted_text_editor.take() else {
            return;
        };
        self.pasted_text_input
            .update(cx, |input, cx| input.set_content("", cx));
        let focus = editor
            .previous_focus
            .unwrap_or_else(|| self.composer_focus(cx));
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The card's trash button: delete the atom outright — the splice that
    /// removes its marker drops the entry through the usual remap.
    fn remove_pasted_atom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.pasted_text_editor.take() else {
            return;
        };
        self.pasted_text_input
            .update(cx, |input, cx| input.set_content("", cx));
        self.remove_atom_marker(editor.marker, cx);
        self.schedule_composer_draft_save(cx);
        let focus = editor
            .previous_focus
            .unwrap_or_else(|| self.composer_focus(cx));
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Splice the marker char at `marker` out of the composer when it is
    /// still there — the splice drops the atom through
    /// [`Self::remap_inline_atoms`]. Guarded so a stale offset cannot
    /// delete live text.
    fn remove_atom_marker(&mut self, marker: usize, cx: &mut Context<Self>) {
        let marker_len = INLINE_ATOM_MARKER.len_utf8();
        let live = self
            .composer
            .read(cx)
            .content(cx)
            .get(marker..)
            .is_some_and(|rest| rest.starts_with(INLINE_ATOM_MARKER));
        if live {
            self.composer.update(cx, |composer, cx| {
                composer.replace_range(marker..marker + marker_len, "", cx);
            });
        }
    }

    /// Focus hand-back for the floating editor — the same window-handle
    /// path `restore_annotation_focus` takes when no `&mut Window` is in
    /// scope.
    fn restore_pasted_editor_focus(&self, previous: Option<FocusHandle>, cx: &mut Context<Self>) {
        let focus = previous.unwrap_or_else(|| self.composer_focus(cx));
        let _ = self
            .window_handle
            .update(cx, |_, window, cx| window.focus(&focus, cx));
    }

    /// Re-anchor each atom's marker after a field splice — see
    /// [`remap_marker_seats`] for the seating rules — then keep the painted
    /// labels in step with the survivors.
    pub(super) fn remap_inline_atoms(&mut self, splice: &ComposerSplice, cx: &mut Context<Self>) {
        if self.composer_inline_atoms.is_empty() && splice.0.pasted_atoms.is_none() {
            return;
        }
        // Capture the open paste editor's pre-filter seat — a splice that
        // deleted its marker closes the editor.
        let editor_seat = self.pasted_text_editor.as_ref().and_then(|editor| {
            self.composer_inline_atoms
                .iter()
                .position(|atom| atom.marker == editor.marker)
        });
        let composer = self.composer.clone();
        let planning = planning_session_ids(&self.state.sessions);
        let avatars = self.session_atom_avatars(&self.composer_inline_atoms);
        let seats = remap_atoms_for_splice(
            &composer,
            &mut self.composer_inline_atoms,
            splice,
            &planning,
            &avatars,
            cx,
        );
        if let Some(editor) = self.pasted_text_editor.as_mut() {
            match editor_seat.and_then(|index| seats.get(index).copied().flatten()) {
                Some(marker) => editor.marker = marker,
                None => self.pasted_text_editor = None,
            }
        }
    }

    /// The text and attachment presentation accepted from the composer. The
    /// stored prompt keeps its `@` mentions and visible command syntax, while
    /// sent-message UI uses `display_content` and retained attachment metadata.
    pub(super) fn submission_with_attachments(
        &mut self,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> Option<ComposerSubmission> {
        let bare_rename = crate::composer_complete::parse_rename_submission(prompt) == Some(None);
        let prompt = if bare_rename {
            let Some(session_id) = self.composer_session().map(|session| session.id) else {
                self.show_toast(tr!("commands.rename_no_session"));
                return None;
            };
            if let Some(session) = self.state.session_mut(session_id) {
                session.agent_rename_allowed = true;
                self.save();
                cx.notify();
            }
            "You have permission to rename this task. First read this task's transcript with `goddard-agent read` to see its current title. Keep it unless the task has substantially changed or pivoted. If renaming, preserve its unique subject and describe the task's purpose, not recent steps or progress; use `goddard-agent rename`."
                .to_owned()
        } else {
            prompt.to_owned()
        };
        if self.execute_local_composer_command(&prompt, cx) {
            return None;
        }
        // Nothing installed or switched on can run this. Refuse before the
        // draft is consumed, so the text and its attachments survive until a
        // provider is available — every send route lands here, so `enter`,
        // the button, and steering are all covered by this one check.
        if self.model_picker_has_no_providers() {
            return None;
        }
        self.take_composer_submission(&prompt, bare_rename, cx)
    }

    /// Serialize the visible main composer for a Voice Pad submission. Voice
    /// Pad owns the send action while visible, so slash commands remain
    /// ordinary attached composer content instead of executing independently.
    pub(super) fn voice_pad_composer_submission(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<ComposerSubmission> {
        let prompt = self.composer.read(cx).content(cx).to_owned();
        if prompt.trim().is_empty()
            && self.composer_attachments.is_empty()
            && self.composer_inline_atoms.is_empty()
            && self.annotation_count() == 0
        {
            return None;
        }
        self.take_composer_submission(&prompt, false, cx)
    }

    fn take_composer_submission(
        &mut self,
        prompt: &str,
        bare_rename: bool,
        cx: &mut Context<Self>,
    ) -> Option<ComposerSubmission> {
        // The recent-prompt history reads the live composer before the
        // drains below consume it. Incognito slots file nothing — their
        // text must never persist.
        let history_draft = match self.composer_draft_key() {
            Some(key) if self.draft_key_incognito(key) => None,
            key => Some(self.current_composer_draft(key, cx)),
        };
        for attachment in &self.composer_attachments {
            if let (Some(reference), Some(image)) = (
                attachment.blob_reference.as_ref(),
                attachment.client_preview_image.as_ref(),
            ) {
                let evicted = self
                    .remote_images
                    .borrow_mut()
                    .insert(reference.clone(), RemoteImageState::Ready(image.clone()));
                self.release_remote_images(evicted, cx);
            }
        }
        let attachments = self
            .composer_attachments
            .drain(..)
            .map(MessageAttachment::from)
            .collect::<Vec<_>>();
        let atoms = std::mem::take(&mut self.composer_inline_atoms);
        // The atoms just shipped — an editor still open would be holding a
        // marker offset that could collide with a fresh atom's.
        self.pasted_text_editor = None;
        // Markers splice back to their atoms in place — pasted text and
        // session tokens — then the attachment tokens `merged_submission`
        // still trails.
        let body = splice_inline_atoms(prompt, &atoms);
        let annotations = self.drain_annotations();
        let submission = match merged_submission(&body, &attachments) {
            Some(body) => {
                // Resolve command syntax while the body's leading `/` is
                // still visible — the annotation header would hide it from
                // the transport-boundary resolvers.
                let body = match (annotations.is_empty(), self.composer_session()) {
                    (false, Some(session)) => crate::composer_complete::resolved_submission(
                        session.provider,
                        &body,
                        &self.slash_command_index,
                    )
                    .unwrap_or(body),
                    _ => body,
                };
                format!("{}{}", annotation_prompt_prefix(&annotations), body)
            }
            // Annotations alone still send: their header is the whole prompt.
            None if !annotations.is_empty() => {
                annotation_prompt_prefix(&annotations).trim_end().to_owned()
            }
            // An armed memory-feedback batch counts as draft content too —
            // the Boss-command path packs the notes into the submission.
            None if self.memory_feedback_armed_daemon().is_some() => String::new(),
            None => return None,
        };
        // Presentation splits two ways: the bubble shows each annotation's
        // quote and comment above the typed text, while titles and a restored
        // draft keep the user's own words — the comments when nothing was
        // typed.
        let typed_content = text_without_atom_markers(prompt);
        let typed = typed_content.trim();
        let human_content =
            (bare_rename || !annotations.is_empty() || !atoms.is_empty()).then(|| {
                if bare_rename {
                    "/rename".to_owned()
                } else if typed.is_empty() {
                    annotation_display_content(&annotations)
                } else {
                    typed.to_owned()
                }
            });
        // The bubble keeps the composer's chip presentation: atom markers
        // become labelled spans in `display_content` while `prompt` keeps
        // the spliced payloads the provider sees.
        let display_content =
            (!attachments.is_empty() || !annotations.is_empty() || !atoms.is_empty()).then(|| {
                let typed = if atoms.is_empty() {
                    body.clone()
                } else {
                    atom_display_content(prompt, &atoms)
                };
                if annotations.is_empty() {
                    typed
                } else {
                    annotation_bubble_content(&annotations, &typed)
                }
            });
        if let Some(draft) = history_draft {
            self.record_recent_prompt(draft);
        }
        let boss_reply = self.composer_session()
            .and_then(|session| self.boss_chat_key_for(session))
            .and_then(|key| self.boss_ui.reply_drafts.remove(&key))
            .map(|(target, _)| target);
        self.discard_current_composer_draft(cx);
        // The session column's field becomes the composer later typing and
        // outside-Enter aim at — the last place a message actually went out.
        self.last_sent_composer = None;
        Some(ComposerSubmission {
            boss_reply,
            configuration: None,
            prompt: submission,
            display_content,
            human_content,
            attachments,
            message_atoms: atoms.iter().map(ComposerInlineAtom::message_atom).collect(),
            atoms,
            annotations,
            queued_id: None,
            from_durable_queue: false,
            hidden: false,
        })
    }

    pub(super) fn execute_local_composer_command(
        &mut self,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.execute_resume_composer_command(prompt, cx)
            || self.execute_rename_composer_command(prompt, cx)
            || self.execute_land_composer_command(prompt, cx)
            || self.execute_compact_composer_command(prompt, cx)
            || self.execute_clear_managed_command(prompt, cx)
            || self.execute_counsel_composer_command(prompt, cx)
            || self.execute_side_composer_command(prompt, cx)
            || self.execute_incognito_composer_command(prompt, cx)
            || self.execute_fast_mode_toggle(prompt, cx)
            || self.execute_goal_composer_command(prompt, cx)
    }

    /// Reserve the local reset for the Boss and Counsel conversations.
    fn execute_clear_managed_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        if prompt.trim() != "/clear" {
            return false;
        }
        let Some(session_id) = self.composer_session_id() else {
            return false;
        };
        let Some((key, is_counsel)) = self.managed_chat_clear_target(session_id) else {
            return false;
        };
        let (operation, reply) = if is_counsel {
            (
                waku_client::boss::BossOperation::Counsel {
                    action: waku_protocol::counsel::CounselOperation::Clear { session_id },
                },
                boss::BossReply::CounselOpen(Some(session_id)),
            )
        } else {
            (
                waku_client::boss::BossOperation::Clear,
                boss::BossReply::Clear,
            )
        };
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.boss_request(key, operation, reply, cx);
        true
    }

    fn execute_rename_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        let Some(title) = crate::composer_complete::parse_rename_submission(prompt) else {
            return false;
        };
        let Some(session_id) = self.composer_session().map(|session| session.id) else {
            self.show_toast(tr!("commands.rename_no_session"));
            return true;
        };
        if let Some(title) = title {
            self.composer.update(cx, |input, cx| input.clear(cx));
            if self
                .state
                .session_mut(session_id)
                .is_some_and(|session| session.set_title_from_user(title))
            {
                self.record_task_metadata(
                    session_id,
                    waku_protocol::task_metadata::TaskMetadataField::Title,
                );
                self.save();
                cx.notify();
            }
        } else {
            return false;
        }
        true
    }

    fn execute_resume_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        if !crate::composer_complete::is_resume_submission(prompt) {
            return false;
        }
        self.composer.update(cx, |input, cx| input.clear(cx));
        // Submission notifications already hold this entity mutably. Dispatch
        // after that effect returns so the window action can safely re-enter
        // Waku and move focus into the Resume picker.
        cx.defer(|cx| cx.dispatch_action(&OpenResumePicker));
        true
    }

    /// `/land` — the same operation the Git panel's land button runs. Unlike
    /// `/resume` this starts no window action, so it can run inline; errors
    /// and the conflict modal surface without the panel open.
    fn execute_land_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        if !crate::composer_complete::is_land_submission(prompt) {
            return false;
        }
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.land_composer_session(waku_client::git::PullStrategy::Rebase, cx);
        true
    }

    /// `/compact` — asks the provider to compact the session's context
    /// through the daemon's control path. No user message is written: the
    /// compaction activity card is the transcript record.
    fn execute_compact_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        if !crate::composer_complete::is_compact_submission(prompt, &self.slash_command_index) {
            return false;
        }
        let Some(session_id) = self.composer_session_id() else {
            return false;
        };
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.compact_session(session_id, cx);
        true
    }

    /// The `/` catalog a submission resolves against — a side chat
    /// composer's own mirror, the selected session's index otherwise.
    pub(super) fn submission_catalog(&self, session: &AgentSession) -> Rc<Vec<SlashCommand>> {
        if session.is_side_chat()
            && let Some(chat) = self.side_chat_composers.get(&session.id)
        {
            return chat.commands.clone();
        }
        self.slash_command_index.clone()
    }

    /// Ask the provider to compact `session_id`'s context — the shared entry
    /// point for `/compact`, the usage panel's compact action, and the
    /// command palette. Compaction is never queued behind live work and
    /// there is nothing to shrink on a session that has not started, so both
    /// cases refuse with a toast rather than reaching the provider.
    pub(super) fn compact_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if session.is_busy() {
            self.show_toast(tr!("commands.compact_turn_running"));
            return;
        }
        if !session.has_started() {
            self.show_toast(tr!("commands.compact_nothing_to_compact"));
            return;
        }
        // Interception already proved a path exists; the affordances gate on
        // the same check, so this only guards a stale catalog. The reserved
        // providers count unconditionally — their RPC exists whether or not
        // discovery has landed yet.
        if !session.provider.supports_compact()
            && !crate::composer_complete::has_compact_path(&self.submission_catalog(session))
        {
            return;
        }
        if let Some(runtime) = self.runtimes.get(&session_id) {
            runtime.driver.compact();
        } else {
            let operations = self
                .pending_runtime_operations
                .entry(session_id)
                .or_default();
            if !operations
                .iter()
                .any(|operation| matches!(operation, runtime::PendingRuntimeOperation::Compact))
            {
                operations.push(runtime::PendingRuntimeOperation::Compact);
            }
            self.start_control_runtime(session_id, cx);
        }
        cx.notify();
    }

    /// `/side [prompt]` — open a fresh side chat in this task's right panel.
    /// A bare invocation opens an empty one; a prompt submits as its first
    /// turn. The chat is a new session linked to this task, not a provider
    /// fork: the agent reads the parent's transcript through
    /// `goddard-agent read` when it needs it.
    fn execute_side_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        let Some(side_prompt) = crate::composer_complete::parse_side_submission(prompt) else {
            return false;
        };
        let Some(parent_id) = self.composer_session().map(|session| session.id) else {
            self.show_toast(tr!("side_chat.no_task"));
            return true;
        };
        if self
            .composer_session()
            .is_some_and(AgentSession::is_side_chat)
        {
            self.show_toast(tr!("side_chat.no_nesting"));
            return true;
        }
        self.composer.update(cx, |input, cx| input.clear(cx));
        let Some(side_chat_id) = self.create_side_chat(parent_id, cx) else {
            return true;
        };
        self.open_right_panel_surface(RightPanelSurface::SideChat(side_chat_id), cx);
        if let Some(prompt) = side_prompt {
            // A prompted `/side` leaves the caret where it was — the chat
            // runs alongside the task. Only a bare `/side` hands the
            // panel's composer focus.
            self.right_panel_pending_side_chat_focus = None;
            self.submit_composer_submission_to(side_chat_id, ComposerSubmission::plain(prompt), cx);
        }
        true
    }

    /// A side chat prompt's routing: `/side` stays reserved since a lane
    /// cannot nest one, session-scoped Waku commands execute against the
    /// chat's own session, and the rest becomes a submission carrying the
    /// lane's attachments, atoms, and annotations. Both submit routes
    /// (Enter and the card's send button) funnel through here.
    pub(super) fn submit_side_chat_prompt(
        &mut self,
        session_id: Uuid,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        self.send_side_chat_prompt(session_id, prompt, false, cx);
    }

    fn stop_composer_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        use waku_protocol::boss_chat::RequestStatus;

        // Stopping only the provider would leave an admitted request pending
        // and eligible for recovery. Use the same control as its transcript row.
        let key = self.daemons.session_owner(session_id);
        if self.boss_ui.request_sessions.contains(&session_id)
            && let Some(state) = self.boss_ui.states.get(&key)
            && let Some(request) = state.chat_requests.iter().find(|request| {
                request.coordinator_session == Some(session_id)
                    && matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
            })
        {
            self.stop_boss_request(key, request.id, request.version, cx);
        } else {
            self.cancel_session_turn(session_id, cx);
        }
    }

    pub(super) fn send_side_chat_prompt(
        &mut self,
        session_id: Uuid,
        prompt: String,
        steer: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        // A request opens its existing coordinator in a regular side panel.
        // It accepts direct messages, but closing the tab must not delete it.
        let is_side_chat = session.is_side_chat()
            || self.boss_ui.request_sessions.contains(&session_id);
        let ready = self.session_detail_is_ready(session);
        let employee_command = (!is_side_chat && ready)
            .then(|| self.employee_panel_command(session_id))
            .flatten();
        if let Some(command) = employee_command {
            if let Some(submission) = self.side_chat_submission(session_id, prompt, cx) {
                match self.composer_target(&command) {
                    boss::ComposerTarget::Boss => {
                        self.submit_boss_composer_command(command, submission, steer, cx);
                    }
                    target => self.submit_composer_employee_send(
                        command,
                        target,
                        submission,
                        if steer {
                            waku_client::AgentPromptDelivery::Interrupt
                        } else {
                            waku_client::AgentPromptDelivery::Queue
                        },
                        cx,
                    ),
                }
            }
            return;
        }
        if !is_side_chat {
            if let Some(chat) = self.side_chat_composers.get(&session_id) {
                chat.composer
                    .update(cx, |composer, cx| composer.set_content(prompt, cx));
            }
            if ready {
                self.show_toast(tr!("boss.unreachable"));
            } else {
                self.ensure_session_loaded(session_id, cx);
            }
            return;
        }
        if steer {
            if let Some(submission) = self.side_chat_submission(session_id, prompt, cx) {
                self.steer_session_submission(session_id, submission, cx);
            }
            return;
        }
        if crate::composer_complete::parse_side_submission(&prompt).is_some() {
            self.show_toast(tr!("side_chat.no_nesting"));
            return;
        }
        if self.execute_side_chat_composer_command(session_id, &prompt, cx) {
            return;
        }
        if let Some(submission) = self.side_chat_submission(session_id, prompt, cx) {
            self.submit_composer_submission_to(session_id, submission, cx);
        }
    }

    /// The lane's `submission_with_attachments`: the chat's atoms splice to
    /// their payloads, its staged annotations fold in as the header, and the
    /// stored prompt keeps the typed slash form — the transport resolves
    /// against the chat's own catalog in `submit_submission_for_session`.
    pub(super) fn side_chat_submission(
        &mut self,
        session_id: Uuid,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Option<ComposerSubmission> {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            return None;
        };
        let incognito = session.incognito;
        let Some(chat) = self.side_chat_composers.get_mut(&session_id) else {
            return None;
        };
        // File the lane's prompt into the recent-prompt history before the
        // atoms move out — incognito chats file nothing.
        let history_draft = (!incognito).then(|| {
            let (text, inline_atoms) = composer_draft_content(&prompt, &chat.atoms);
            crate::persistence::ComposerDraft {
                text,
                attachments: chat.attachments.iter().map(Into::into).collect(),
                annotations: Vec::new(),
                inline_atoms,
            }
        });
        let atoms = std::mem::take(&mut chat.atoms);
        let attachments = chat
            .attachments
            .drain(..)
            .map(MessageAttachment::from)
            .collect::<Vec<_>>();
        let commands = chat.commands.clone();
        chat.composer
            .update(cx, |composer, cx| composer.set_inline_atoms(Vec::new(), cx));
        let annotations = self.drain_side_chat_annotations(session_id, cx);
        // Markers splice back to their atoms in place — pasted text and
        // session tokens.
        let body = splice_inline_atoms(&prompt, &atoms);
        let provider_body = if attachments.is_empty() {
            (!body.trim().is_empty()).then(|| body.clone())
        } else {
            merged_submission(&body, &attachments)
        };
        let submission = if let Some(body) = provider_body {
            // Resolve command syntax while the body's leading `/` is still
            // visible — the annotation header would hide it from the
            // transport-boundary resolver.
            if annotations.is_empty() {
                body
            } else {
                let resolved = crate::composer_complete::resolved_submission(
                    session.provider,
                    &body,
                    &commands,
                )
                .unwrap_or_else(|| body.clone());
                format!("{}{}", annotation_prompt_prefix(&annotations), resolved)
            }
        } else if !annotations.is_empty() {
            annotation_prompt_prefix(&annotations).trim_end().to_owned()
        } else {
            // The atoms the caller's splice remap may have dropped go back —
            // an empty outcome must not swallow a staged draft.
            if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                chat.atoms = atoms;
                self.sync_side_chat_atoms(session_id, cx);
            }
            return None;
        };
        // Presentation splits like the session column's: the bubble keeps
        // the composer's chip rendering while titles and a restored draft
        // keep the user's own words.
        let typed_content = text_without_atom_markers(&prompt);
        let typed = typed_content.trim();
        let human_content = (!annotations.is_empty() || !atoms.is_empty()).then(|| {
            if typed.is_empty() {
                annotation_display_content(&annotations)
            } else {
                typed.to_owned()
            }
        });
        let display_content =
            (!attachments.is_empty() || !annotations.is_empty() || !atoms.is_empty()).then(|| {
                let typed = if atoms.is_empty() {
                    body.clone()
                } else {
                    atom_display_content(&prompt, &atoms)
                };
                if annotations.is_empty() {
                    typed
                } else {
                    annotation_bubble_content(&annotations, &typed)
                }
            });
        if let Some(draft) = history_draft {
            self.record_recent_prompt(draft);
        }
        // The lane becomes the composer later typing and outside-Enter aim
        // at — the last place a message actually went out.
        self.last_sent_composer = Some(session_id);
        Some(ComposerSubmission {
            boss_reply: None,
            configuration: None,
            prompt: submission,
            display_content,
            human_content,
            attachments,
            message_atoms: atoms.iter().map(ComposerInlineAtom::message_atom).collect(),
            atoms,
            annotations,
            queued_id: None,
            from_durable_queue: false,
            hidden: false,
        })
    }

    pub(super) fn side_chat_has_staged_content(&self, session_id: Uuid) -> bool {
        self.side_chat_composers
            .get(&session_id)
            .is_some_and(|chat| !chat.atoms.is_empty() || !chat.attachments.is_empty())
            || self.side_chat_has_annotations(session_id)
    }

    /// The lane's reserved-command executor: session-scoped commands
    /// retarget to the chat's session — compact, rename, goal, fast — while
    /// the Waku commands hidden from its popup refuse rather than leak a
    /// literal `/word` to the provider.
    pub(super) fn execute_side_chat_composer_command(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.intercept_side_chat_reserved(prompt)
            || self.execute_side_chat_compact(session_id, prompt, cx)
            || self.execute_side_chat_rename(session_id, prompt, cx)
            || self.execute_side_chat_goal(session_id, prompt, cx)
            || self.execute_side_chat_fast(session_id, prompt, cx)
    }

    /// Reserved Waku commands that do not apply inside a lane — the popup
    /// hides them, and a typed one still refuses so it cannot reach the
    /// provider as a literal prompt.
    fn intercept_side_chat_reserved(&mut self, prompt: &str) -> bool {
        let prompt = prompt.trim_start();
        let Some(token) = prompt.strip_prefix('/') else {
            return false;
        };
        let name = token.split_whitespace().next().unwrap_or("");
        if autocomplete::SIDE_CHAT_HIDDEN_COMMANDS.contains(&name) {
            self.show_toast(tr!("side_chat.command_unavailable"));
            return true;
        }
        false
    }

    /// `/compact` in a lane — the same control path as the session
    /// column's, aimed at the chat's session.
    fn execute_side_chat_compact(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.side_chat_composers.get(&session_id) else {
            return false;
        };
        if !crate::composer_complete::is_compact_submission(prompt, &chat.commands) {
            return false;
        }
        chat.composer.update(cx, |input, cx| input.clear(cx));
        self.compact_session(session_id, cx);
        true
    }

    /// `/rename <title>` in a lane retitles the chat's own session. A bare
    /// `/rename` stays a provider submission — the same pass-through the
    /// session column keeps.
    fn execute_side_chat_rename(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(title) = crate::composer_complete::parse_rename_submission(prompt) else {
            return false;
        };
        let Some(title) = title else {
            return false;
        };
        let Some(chat) = self.side_chat_composers.get(&session_id) else {
            return true;
        };
        chat.composer.update(cx, |input, cx| input.clear(cx));
        if self
            .state
            .session_mut(session_id)
            .is_some_and(|session| session.set_title_from_user(title))
        {
            self.record_task_metadata(
                session_id,
                waku_protocol::task_metadata::TaskMetadataField::Title,
            );
            self.save();
            cx.notify();
        }
        true
    }

    /// `/goal` in a lane — the chat's session and command catalog, the same
    /// dialogs and operations.
    fn execute_side_chat_goal(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.side_chat_composers.get(&session_id) else {
            return false;
        };
        let composer = chat.composer.clone();
        let commands = chat.commands.clone();
        self.execute_goal_composer_command_for(session_id, prompt, composer, commands, cx)
    }

    /// `/fast` in a lane retunes the chat's own session — the picker's
    /// service-tier write with the lane's catalog deciding the toggle.
    fn execute_side_chat_fast(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return false;
        };
        let Some(commands) = self
            .side_chat_composers
            .get(&session_id)
            .map(|chat| chat.commands.clone())
        else {
            return false;
        };
        if !crate::composer_complete::is_fast_mode_toggle_submission(
            session.provider,
            prompt,
            &commands,
        ) {
            return false;
        }
        let Some(next_tier) = self.model_metadata_for_session(session).and_then(|model| {
            crate::composer_complete::toggled_fast_service_tier(
                session.service_tier.as_deref(),
                &model.service_tiers,
            )
        }) else {
            return true;
        };
        let enabled = next_tier != "default";
        let Some(chat) = self.side_chat_composers.get(&session_id) else {
            return true;
        };
        chat.composer.update(cx, |input, cx| input.clear(cx));
        if let Some(session) = self.state.session_mut(session_id) {
            session.service_tier = Some(next_tier.clone());
        }
        self.state.last_service_tier = Some(next_tier);
        self.apply_session_options(session_id, cx);
        self.show_success_toast(tr!(if enabled {
            "commands.fast_enabled"
        } else {
            "commands.fast_disabled"
        }));
        cx.notify();
        true
    }

    /// Start a separate, read-only challenge of the current task. The side
    /// chat receives the parent's transcript index through the usual path.
    pub(super) fn double_check_action(
        &mut self,
        _: &crate::DoubleCheck,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_double_check(cx);
    }

    pub(super) fn start_double_check(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self
            .composer_session()
            .filter(|session| session.has_started())
        else {
            self.show_toast(tr!("side_chat.no_task"));
            return;
        };
        if parent.is_side_chat() {
            self.show_toast(tr!("side_chat.no_nesting"));
            return;
        }
        let parent_id = parent.id;
        let Some(side_chat_id) = self.create_side_chat(parent_id, cx) else {
            return;
        };
        if let Some(side_chat) = self
            .state
            .sessions
            .iter_mut()
            .find(|s| s.id == side_chat_id)
        {
            side_chat.set_title(tr!("shortcuts.double_check"));
            self.save();
        }
        self.open_right_panel_surface(RightPanelSurface::SideChat(side_chat_id), cx);
        // The prompt below is the chat's opening turn — opening it is not
        // a request to type, so the caret stays where it was.
        self.right_panel_pending_side_chat_focus = None;
        self.submit_composer_submission_to(
            side_chat_id,
            ComposerSubmission::plain(DOUBLE_CHECK_PROMPT.to_owned()),
            cx,
        );
    }

    /// `/incognito [prompt]` toggles the current draft's incognito state.
    /// A prompt submits as its first turn; started sessions cannot change it.
    pub(super) fn execute_incognito_composer_command(
        &mut self,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(incognito_prompt) = crate::composer_complete::parse_incognito_submission(prompt)
        else {
            return false;
        };
        let Some(session) = self.composer_session() else {
            // An untargeted Big Picture composer has no draft session yet —
            // the flag rides the overlay's pending new-task destination and
            // lands on whatever session the submit creates.
            if self.big_picture.is_open() {
                if !self.big_picture.new_task_incognito {
                    let return_focus = self.composer_focus(cx);
                    if self.require_incognito_disclosure(
                        crate::app::incognito_dialog::IncognitoDisclosureAction::ComposerCommand(
                            prompt.to_owned(),
                        ),
                        return_focus,
                        cx,
                    ) {
                        return true;
                    }
                }
                self.big_picture.new_task_incognito = !self.big_picture.new_task_incognito;
                self.composer.update(cx, |input, cx| input.clear(cx));
                if let Some(prompt) = incognito_prompt {
                    self.submit_composer_submission(ComposerSubmission::plain(prompt), cx);
                }
                cx.notify();
                return true;
            }
            self.show_toast(tr!("commands.incognito_no_draft"));
            return true;
        };
        if session.has_started() {
            self.show_toast(tr!("commands.incognito_too_late"));
            return true;
        }
        let session_id = session.id;
        let was_incognito = session.incognito;
        let draft_key =
            self.rotated_draft_key(crate::persistence::ComposerDraftKey::for_session(session));
        if !was_incognito {
            let return_focus = self.composer_focus(cx);
            if self.require_incognito_disclosure(
                crate::app::incognito_dialog::IncognitoDisclosureAction::ComposerCommand(
                    prompt.to_owned(),
                ),
                return_focus,
                cx,
            ) {
                return true;
            }
        }
        self.state
            .session_mut(session_id)
            .map(|session| session.incognito = !was_incognito);
        if was_incognito {
            self.schedule_composer_draft_save(cx);
        } else {
            // Incognito drafts never leave a persisted composer row.
            self.remove_composer_draft(draft_key, cx);
        }
        self.composer.update(cx, |input, cx| input.clear(cx));
        if let Some(prompt) = incognito_prompt {
            self.submit_composer_submission_to(session_id, ComposerSubmission::plain(prompt), cx);
        }
        cx.notify();
        true
    }

    pub(super) fn disable_composer_incognito(&mut self, cx: &mut Context<Self>) {
        if self.big_picture.is_open() && self.big_picture.target().is_none() {
            self.big_picture.new_task_incognito = false;
        } else if let Some(session) = self
            .composer_session()
            .filter(|session| session.incognito && !session.has_started())
        {
            let session_id = session.id;
            self.state
                .session_mut(session_id)
                .map(|session| session.incognito = false);
            self.schedule_composer_draft_save(cx);
        } else {
            return;
        }
        cx.notify();
    }

    /// Bridge Codex's native `/goal` command without starting a turn. Reads run
    /// against the session's cached goal; mutations go to the app-server and
    /// echo back as `GoalUpdated` events.
    fn execute_goal_composer_command(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        let Some(session_id) = self.composer_session().map(|session| session.id) else {
            return false;
        };
        self.execute_goal_composer_command_for(
            session_id,
            prompt,
            self.composer.clone(),
            self.slash_command_index.clone(),
            cx,
        )
    }

    /// The shared half of `/goal` — the composer card the command empties
    /// and the catalog it parses against ride with the surface.
    fn execute_goal_composer_command_for(
        &mut self,
        session_id: Uuid,
        prompt: &str,
        composer: Entity<ComposerInput>,
        commands: Rc<Vec<SlashCommand>>,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::composer_complete::GoalCommand;
        use crate::model::{GoalOperation, ThreadGoalStatus};
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return false;
        };
        let Some(command) =
            crate::composer_complete::parse_goal_submission(session.provider, prompt, &commands)
        else {
            return false;
        };
        let current_goal = session.thread_goal.clone();
        match command {
            GoalCommand::Show | GoalCommand::Edit => {
                self.request_goal_dialog(session_id, None, false, cx);
            }
            GoalCommand::Pause => {
                self.dispatch_goal_operation(
                    session_id,
                    GoalOperation::Set {
                        objective: None,
                        status: Some(ThreadGoalStatus::Paused),
                        replace: false,
                    },
                    cx,
                );
            }
            GoalCommand::Resume => {
                self.dispatch_goal_operation(
                    session_id,
                    GoalOperation::Set {
                        objective: None,
                        status: Some(ThreadGoalStatus::Active),
                        replace: false,
                    },
                    cx,
                );
            }
            GoalCommand::Clear => {
                self.dispatch_goal_operation(session_id, GoalOperation::Clear, cx);
            }
            GoalCommand::Set(objective) => match &current_goal {
                // Replacing unfinished work needs a look at what it replaces;
                // the dialog carries the confirmation.
                Some(goal) if !goal.status.is_terminal() => {
                    self.request_goal_dialog(session_id, Some(objective), true, cx);
                }
                Some(_) | None => {
                    self.dispatch_goal_operation(
                        session_id,
                        GoalOperation::Set {
                            objective: Some(objective),
                            status: Some(ThreadGoalStatus::Active),
                            replace: current_goal.is_some(),
                        },
                        cx,
                    );
                }
            },
        }
        composer.update(cx, |input, cx| input.clear(cx));
        cx.notify();
        true
    }

    fn execute_fast_mode_toggle(&mut self, prompt: &str, cx: &mut Context<Self>) -> bool {
        let Some(next_tier) = self.composer_session().and_then(|session| {
            if !crate::composer_complete::is_fast_mode_toggle_submission(
                session.provider,
                prompt,
                &self.slash_command_index,
            ) {
                return None;
            }
            let model = self.model_metadata_for_session(session)?;
            crate::composer_complete::toggled_fast_service_tier(
                session.service_tier.as_deref(),
                &model.service_tiers,
            )
        }) else {
            return false;
        };
        let enabled = next_tier != "default";
        // Clearing emits an Edited event. Apply the tier afterward so any
        // draft refresh caused by that event cannot repaint the old choice.
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.set_service_tier(next_tier, cx);
        self.show_success_toast(tr!(if enabled {
            "commands.fast_enabled"
        } else {
            "commands.fast_disabled"
        }));
        true
    }

    /// Put a failed submission's draft back where it was typed — the lane's
    /// composer for a side chat, the session column's otherwise.
    pub(super) fn restore_composer_submission(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        if submission.hidden {
            // The continue nudge was never the user's draft; a failed send
            // leaves the composer as it was rather than revealing it.
            return;
        }
        if self.duo.session_id() == Some(session_id) && self.restore_duo_submission(&submission, cx)
        {
            return;
        }
        if self.state.selected_session != Some(session_id)
            && self.side_chat_composers.contains_key(&session_id)
        {
            self.restore_side_chat_submission(session_id, submission, cx);
            return;
        }
        if let Some(target) = submission.boss_reply
            && let Some(key) = self.state.sessions.iter().find(|session| session.id == session_id)
                .and_then(|session| self.boss_chat_key_for(session))
            && !self.boss_ui.reply_drafts.contains_key(&key)
            && let Some(state) = self.boss_ui.states.get(&key)
        {
            use waku_protocol::boss_chat::EventContent;
            let text = state.chat_prompts.iter()
                .find(|prompt| prompt.id == target.event_id).map(|prompt| prompt.text.as_str())
                .or_else(|| {
                    let event = state.chat_events.iter().find(|event| event.id == target.event_id)?;
                    match &event.content {
                        EventContent::Answer { text, .. }
                        | EventContent::Blocker { text, .. }
                        | EventContent::Decision { text }
                        | EventContent::Outcome { text } => Some(text.as_str()),
                        EventContent::Deliverable { deliverable_id } => state.deliverables.iter()
                            .find(|item| item.id == *deliverable_id).map(|item| item.name.as_str()),
                    }
                });
            if let Some(text) = text {
                let excerpt = crate::model::truncate_chars(text.lines().next().unwrap_or_default(), 140);
                self.boss_ui.reply_drafts.insert(key, (target, excerpt));
            }
        }
        self.composer_attachments = submission
            .attachments
            .into_iter()
            .map(ComposerAttachment::from)
            .collect();
        if !submission.annotations.is_empty() {
            // The bubble's quote blocks are the annotations' own
            // presentation — a draft keeps only what was typed, and the
            // structured set returning to the stores re-chips on resubmit.
            if let Some(display) = submission.display_content.as_mut()
                && let Some(typed) =
                    display.strip_prefix(&annotation_bubble_content(&submission.annotations, ""))
            {
                *display = typed.to_owned();
            }
            // The drain consumed the highlights; hand them back so the
            // restored draft still carries its comments — file annotations
            // return to their editors, plan annotations to their session's
            // plan store, the rest to the transcript store. A file whose
            // editor is gone parks in `pending_file_annotations` until it
            // opens again.
            let (memory_annotations, rest): (Vec<_>, Vec<_>) = submission
                .annotations
                .into_iter()
                .partition(|annotation| annotation.memory.is_some());
            // Memory notes return to the pending feedback batch — never
            // the transcript store, which would orphan them on a session
            // that cannot show their records.
            self.restore_memory_feedback(memory_annotations);
            let (file_annotations, transcript_annotations): (Vec<_>, Vec<_>) = rest
                .into_iter()
                .partition(|annotation| annotation.file.is_some());
            self.transcript_selection
                .annotations
                .borrow_mut()
                .items
                .extend(transcript_annotations);
            for annotation in file_annotations {
                let Some(file) = &annotation.file else {
                    continue;
                };
                if let Some(plan_session) = file.plan_session {
                    self.plan_annotations
                        .entry(plan_session)
                        .or_default()
                        .borrow_mut()
                        .items
                        .push(annotation);
                    continue;
                }
                match self.right_panel_file_editors.get_mut(&file.path) {
                    Some(editor) => editor.annotations.borrow_mut().items.push(annotation),
                    None => self
                        .pending_file_annotations
                        .entry(file.path.clone())
                        .or_default()
                        .push(annotation),
                }
            }
        }
        // A restored draft gets the payloads, never the chip markup: the
        // bubble's atom spans splice back to pasted text and session
        // tokens. A queued message's edit instead reseats its chips — its
        // submission carries the wire atoms but none of the composer's own.
        let mut seated_atoms = Vec::new();
        let content = submission.human_content.unwrap_or_else(|| {
            submission
                .display_content
                .map(|display| {
                    if submission.atoms.is_empty() {
                        let (content, atoms) =
                            atom_marker_content(&display, &submission.message_atoms);
                        seated_atoms = atoms;
                        content
                    } else {
                        atom_payload_content(&display, &submission.message_atoms)
                    }
                })
                .unwrap_or(submission.prompt)
        });
        if !seated_atoms.is_empty() {
            // The markers ride in the restored text — the seats an earlier
            // draft held left with the content set_content replaces.
            self.composer_inline_atoms = seated_atoms;
            self.pasted_text_editor = None;
        }
        self.composer
            .update(cx, |input, cx| input.set_content(content, cx));
        // Restored atoms fold back in as inline mentions, appended after the
        // typed text rather than at their original positions.
        for atom in submission.atoms {
            let marker = self
                .composer
                .update(cx, |composer, cx| composer.insert_inline_marker(cx));
            self.composer_inline_atoms
                .push(ComposerInlineAtom { marker, ..atom });
        }
        self.composer_inline_atoms.sort_by_key(|atom| atom.marker);
        self.sync_inline_atoms(cx);
        self.schedule_composer_draft_save(cx);
        cx.notify();
    }

    /// The lane's restore: the chat's field, attachments, atoms, and annotation store get
    /// their draft back. Called only when the lane's composer still exists.
    fn restore_side_chat_submission(
        &mut self,
        session_id: Uuid,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        if !submission.annotations.is_empty() {
            // Same split as the main restore — a draft keeps the typed
            // text, not the bubble's quote blocks.
            if let Some(display) = submission.display_content.as_mut()
                && let Some(typed) =
                    display.strip_prefix(&annotation_bubble_content(&submission.annotations, ""))
            {
                *display = typed.to_owned();
            }
            if let Some(view) = self.side_chat_views.get(&session_id) {
                view.selection
                    .annotations
                    .borrow_mut()
                    .items
                    .extend(submission.annotations);
            }
        }
        // Same contract as the main restore — a queued edit reseats its
        // chips, anything else gets payloads, never chip markup.
        let mut seated_atoms = Vec::new();
        let content = submission.human_content.unwrap_or_else(|| {
            submission
                .display_content
                .map(|display| {
                    if submission.atoms.is_empty() {
                        let (content, atoms) =
                            atom_marker_content(&display, &submission.message_atoms);
                        seated_atoms = atoms;
                        content
                    } else {
                        atom_payload_content(&display, &submission.message_atoms)
                    }
                })
                .unwrap_or(submission.prompt)
        });
        let Some(chat) = self.side_chat_composers.get_mut(&session_id) else {
            return;
        };
        for attachment in submission.attachments {
            if !chat
                .attachments
                .iter()
                .any(|existing| existing.path == attachment.path)
            {
                chat.attachments.push(attachment.into());
            }
        }
        if !seated_atoms.is_empty() {
            chat.atoms = seated_atoms;
        }
        chat.composer
            .update(cx, |input, cx| input.set_content(content, cx));
        for atom in submission.atoms {
            let marker = chat
                .composer
                .update(cx, |composer, cx| composer.insert_inline_marker(cx));
            chat.atoms.push(ComposerInlineAtom { marker, ..atom });
        }
        chat.atoms.sort_by_key(|atom| atom.marker);
        self.sync_side_chat_atoms(session_id, cx);
        cx.notify();
    }

    /// Incognito status for the current draft, with a close control while it
    /// can still be changed. Big Picture's untargeted composer uses its
    /// pending new-task destination flag.
    fn render_composer_incognito_chip(
        &self,
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let incognito = controls.session.is_some_and(|session| session.incognito)
            || (controls.interactive
                && self.big_picture.is_open()
                && self.big_picture.target().is_none()
                && self.big_picture.new_task_incognito);
        if !incognito {
            return None;
        }
        let theme = Theme::current(cx);
        let can_disable = controls.interactive
            && (controls
                .session
                .is_some_and(|session| session.incognito && !session.has_started())
                || (self.big_picture.is_open()
                    && self.big_picture.target().is_none()
                    && self.big_picture.new_task_incognito));
        let weak = cx.entity().downgrade();
        Some(
            div()
                .id(controls.chip_id("composer-incognito"))
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(8.0))
                .group("composer-incognito-chip")
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(sp(13.0))
                .line_height(sp(16.0))
                .text_color(theme.text_secondary)
                .child(icon("icons/ghost.svg", 14.0, theme.text_tertiary))
                .child(tr!("session.incognito"))
                .when(can_disable, |chip| {
                    chip.child(
                        div()
                            .id(controls.chip_id("composer-incognito-disable"))
                            .ml(px(1.0))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .opacity(0.0)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_default()
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()).opacity(1.0))
                            .hover(|element| element.bg(theme.overlay_strong))
                            .group_hover("composer-incognito-chip", |element| element.opacity(1.0))
                            .child(icon("icons/x.svg", 9.0, theme.text_secondary))
                            .tooltip(Tooltip::text(tr!("common.close")))
                            .on_click(move |_, _, cx| {
                                let _ =
                                    weak.update(cx, |this, cx| this.disable_composer_incognito(cx));
                            })
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.disable_composer_incognito(cx);
                                    cx.stop_propagation();
                                }
                            })),
                    )
                })
                .tooltip(Tooltip::text(tr!("session.incognito_hint")))
                .into_any_element(),
        )
    }

    /// The staged-attachment chips above the input: a thumbnail tile per
    /// image and a one-line file chip for everything else, each with a remove
    /// button — T3 Code's attachment row in graphite.
    fn render_composer_attachments(
        &self,
        surface: &ComposerCard,
        attachments: &[ComposerAttachment],
        controls: &ComposerControls,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let mut row = div()
            .px(px(14.0))
            .pt(px(2.0))
            .pb(px(8.0))
            .flex()
            .flex_wrap()
            .gap(px(8.0));
        for (index, attachment) in attachments.iter().enumerate() {
            if let Some(session_id) = attachment.session_id {
                row = row
                    .child(self.render_session_attachment_chip(index, session_id, attachment, cx));
                continue;
            }
            let menu = self.menu_handle(
                controls.chip_id(&format!("composer-attachment-{index}-menu")),
                cx,
            );
            if attachment.pasted_text_preview.is_some() {
                row = row
                    .child(self.render_pasted_text_attachment_chip(index, attachment, &menu, cx));
                continue;
            }
            let icon_path = if attachment.is_dir {
                "icons/folder.svg"
            } else {
                super::right_panel::file_icon_for_path(&attachment.mention)
            };
            let tile_radius = px(10.0);
            let mut tile = div()
                .id(controls.chip_id(&format!("composer-attachment-{index}")))
                .relative()
                .rounded(tile_radius)
                .overflow_hidden()
                .border(hairline())
                .border_color(theme.border_subtle)
                .bg(theme.inset)
                .track_focus(menu.trigger_focus_handle())
                .tab_index(0)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .tooltip(Tooltip::text(format!("@{}", attachment.mention)));
            if attachment.is_image {
                tile = tile.w(px(64.0)).h(px(64.0));
            } else {
                tile = tile
                    .h(px(28.0))
                    .max_w(px(400.0))
                    .pl(px(8.0))
                    .pr(px(26.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0));
            }
            let attachment_image = attachment.client_preview_image.clone().or_else(|| {
                attachment
                    .is_image
                    .then(|| {
                        attachment.blob_reference.as_deref().and_then(|reference| {
                            self.image_for_reference(
                                reference,
                                Some(&attachment.path),
                                Some(attachment.name.as_ref()),
                                cx,
                            )
                        })
                    })
                    .flatten()
            });
            // Reveal acts on this Mac's filesystem; a remote host's staged
            // path means nothing to Finder.
            let can_reveal = !self.is_remote_path(&attachment.path);
            if attachment.is_image {
                if let Some(attachment_image) = attachment_image.as_ref() {
                    let preview_image = attachment_image.clone();
                    let preview_path = attachment.path.clone();
                    let preview_surface = surface.clone();
                    tile = tile.child(
                        div()
                            .id(SharedString::from(format!(
                                "composer-attachment-{index}-preview"
                            )))
                            .debug_selector(|| format!("composer-image-{index}"))
                            .size_full()
                            .cursor_default()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_attachment_preview(
                                    preview_surface.clone(),
                                    index,
                                    preview_image.clone(),
                                    preview_path.clone(),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }))
                            .child(
                                img(attachment_image.clone())
                                    .size_full()
                                    .rounded(tile_radius - hairline())
                                    .object_fit(ObjectFit::Cover),
                            ),
                    );
                } else {
                    tile = tile.child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("icons/file-types/image.svg", 16.0, theme.text_ghost)),
                    );
                }
            } else {
                let click_path = attachment.path.to_string_lossy().into_owned();
                tile = tile
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(icon_path, 16.0, theme.text_tertiary)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text_tertiary)
                            .child(attachment.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_path_in_default_app(&click_path, cx);
                        cx.stop_propagation();
                    }));
            }
            let key_menu = menu.clone();
            let key_image = attachment_image.clone();
            let preview_surface = surface.clone();
            let key_path = attachment.path.clone();
            let is_image = attachment.is_image;
            tile = tile.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "enter" | "space") {
                    if is_image {
                        if let Some(key_image) = key_image.as_ref() {
                            this.open_attachment_preview(
                                preview_surface.clone(),
                                index,
                                key_image.clone(),
                                key_path.clone(),
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    } else {
                        this.open_path_in_default_app(&key_path.to_string_lossy(), cx);
                        cx.stop_propagation();
                    }
                } else if key == "f10" && event.keystroke.modifiers.shift {
                    key_menu.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }));
            let click_surface = surface.clone();
            let key_surface = surface.clone();
            let tile = tile.child(
                div()
                    .id(controls.chip_id(&format!("composer-attachment-remove-{index}")))
                    .absolute()
                    .when(attachment.is_image, |button| button.top(px(3.0)))
                    .when(!attachment.is_image, |button| button.top(px(6.0)))
                    .right(px(3.0))
                    .w(px(16.0))
                    .h(px(16.0))
                    .tab_index(0)
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .bg(theme.canvas.opacity(0.8))
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.canvas.opacity(0.95)))
                    .active(|element| element.opacity(0.8))
                    .child(icon("icons/x.svg", 9.0, theme.text_secondary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_composer_attachment(&click_surface, index, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.remove_composer_attachment(&key_surface, index, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
            let reveal_path = attachment.path.clone();
            row = row.child(context_menu(
                tile,
                controls.chip_id(&format!("composer-attachment-{index}-context-menu")),
                &menu,
                move |_| image_preview::attachment_menu_items(reveal_path.clone(), can_reveal),
            ));
        }
        row
    }

    fn remove_composer_attachment(
        &mut self,
        surface: &ComposerCard,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(attachments) = self.composer_attachments_mut(surface)
            && index < attachments.len()
        {
            attachments.remove(index);
            self.composer_attachments_edited(surface, cx);
        }
    }

    /// A paste too large to stay inline, stored as a durable `.txt` blob: the
    /// same compact "Pasted text" chip a collapsed block gets, with the
    /// paste's leading characters on hover, a click that opens the full text
    /// in the right panel, and the reveal menu behind it.
    fn render_pasted_text_attachment_chip(
        &self,
        index: usize,
        attachment: &ComposerAttachment,
        menu: &ContextMenuHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::current(cx);
        let preview = attachment
            .pasted_text_preview
            .as_ref()
            .filter(|preview| !preview.is_empty())
            .map(|preview| SharedString::from(preview.clone()));
        let key_menu = menu.clone();
        let click_attachment = attachment.clone();
        let key_attachment = attachment.clone();
        let chip = div()
            .id(SharedString::from(format!("composer-attachment-{index}")))
            .h(px(24.0))
            .pl(px(6.0))
            .pr(px(4.0))
            .rounded(px(8.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.inset)
            .flex()
            .items_center()
            .gap(px(10.0))
            .track_focus(menu.trigger_focus_handle())
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .when_some(preview, |element, preview| {
                element.tooltip(pasted_text_tooltip(preview))
            })
            .child(
                div()
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/file.svg", 14.0, theme.text_tertiary)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.5))
                    .text_color(theme.text_secondary)
                    .child(if attachment.name.as_ref() == PASTED_TEXT_FILE_NAME {
                        SharedString::from(tr!("composer.pasted_block"))
                    } else {
                        attachment.name.clone()
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "composer-attachment-remove-{index}"
                    )))
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.overlay_strong))
                    .active(|element| element.opacity(0.8))
                    .child(icon("icons/x.svg", 9.0, theme.text_secondary))
                    .tooltip(Tooltip::text(tr!("composer.remove_pasted_block")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if index < this.composer_attachments.len() {
                            this.composer_attachments.remove(index);
                            this.schedule_composer_draft_save(cx);
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            if index < this.composer_attachments.len() {
                                this.composer_attachments.remove(index);
                                this.schedule_composer_draft_save(cx);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_pasted_text_attachment(&click_attachment, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "backspace" | "delete") {
                    if index < this.composer_attachments.len() {
                        this.composer_attachments.remove(index);
                        this.schedule_composer_draft_save(cx);
                        cx.notify();
                    }
                    cx.stop_propagation();
                } else if matches!(key, "enter" | "space") {
                    this.open_pasted_text_attachment(&key_attachment, cx);
                    cx.stop_propagation();
                } else if key == "f10" && event.keystroke.modifiers.shift {
                    key_menu.open_context_menu(window, cx);
                    cx.stop_propagation();
                }
            }));
        let reveal_path = attachment.path.clone();
        let can_reveal = !self.is_remote_path(&attachment.path);
        context_menu(
            chip,
            SharedString::from(format!("composer-attachment-{index}-context-menu")),
            menu,
            move |_| image_preview::attachment_menu_items(reveal_path.clone(), can_reveal),
        )
    }

    /// The chip a dragged-in task gets: a chat bubble and the session title,
    /// sized inline with the text rather than the file tiles' 64px grid.
    /// Enter opens the task; backspace/delete unstages it.
    fn render_session_attachment_chip(
        &self,
        index: usize,
        session_id: Uuid,
        attachment: &ComposerAttachment,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::current(cx);
        let focus = self
            .menu_handle(format!("composer-attachment-{index}-menu"), cx)
            .trigger_focus_handle()
            .clone();
        div()
            .id(SharedString::from(format!("composer-attachment-{index}")))
            .h(px(24.0))
            .max_w(px(240.0))
            .pl(px(6.0))
            .pr(px(4.0))
            .rounded(px(8.0))
            .border(hairline())
            .border_color(theme.border_subtle)
            .bg(theme.inset)
            .flex()
            .items_center()
            .gap(px(8.0))
            .track_focus(&focus)
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .tooltip(Tooltip::text(format!("{} — {session_id}", attachment.name)))
            .child(icon("icons/chat.svg", 11.0, theme.text_tertiary))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(sp(12.5))
                    .text_color(theme.text_secondary)
                    .child(attachment.name.clone()),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "composer-attachment-remove-{index}"
                    )))
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.overlay_strong))
                    .active(|element| element.opacity(0.8))
                    .child(icon("icons/x.svg", 9.0, theme.text_secondary))
                    .tooltip(Tooltip::text(tr!("common.remove")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if index < this.composer_attachments.len() {
                            this.composer_attachments.remove(index);
                            this.schedule_composer_draft_save(cx);
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            if index < this.composer_attachments.len() {
                                this.composer_attachments.remove(index);
                                this.schedule_composer_draft_save(cx);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }
                    })),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "backspace" | "delete") {
                    if index < this.composer_attachments.len() {
                        this.composer_attachments.remove(index);
                        this.schedule_composer_draft_save(cx);
                        cx.notify();
                    }
                    cx.stop_propagation();
                } else if matches!(key, "enter" | "space") {
                    this.select_session(session_id, cx);
                    cx.stop_propagation();
                }
            }))
    }

    /// The pending follow-up queue between the transcript and the composer: a
    /// single card tucked against the composer's top edge, one row per queued
    /// message plus a labelled row for the parked continue nudge. A steer
    /// parked mid-turn is not a row — its preview trails the transcript's
    /// working indicator until delivery claims it. A follow-up row pulls its
    /// text back into the composer on click and carries steer/remove/more
    /// controls on the right; the nudge row only removes.
    pub(super) fn render_queued_messages(&self, cx: &mut Context<Self>) -> Option<Div> {
        // The composer card's floating chips and the autocomplete popup
        // anchor off the card's top edge; the probe lets them clear the
        // parked queue instead of covering its rows. The cell goes stale
        // the moment the card unmounts, so it is cleared on every miss.
        let queue_bounds = self.composer_autocomplete.queue_bounds_cell();
        // The queue never shares the lane with a deliverable's page or a
        // visible VoicePad — the pad's card underlaps the lane the queue
        // would paint into.
        if self.big_picture.rush_session_id().is_none()
            && (self.live_deliverable_page().is_some() || self.voice_scratchpad_visible())
        {
            queue_bounds.set(None);
            return None;
        }
        let Some(session) = self.transcript_session() else {
            queue_bounds.set(None);
            return None;
        };
        let Some(card) = self.queued_messages_card(session, cx) else {
            queue_bounds.set(None);
            return None;
        };
        Some(
            div()
                .flex_none()
                .relative()
                .px(px(COMPOSER_GUTTER))
                .child(super::autocomplete::composer_card_bounds_probe(
                    queue_bounds,
                ))
                .child(
                    div()
                        .w_full()
                        .max_w(px(COMPOSER_MAX_WIDTH))
                        .mx_auto()
                        .px(px(14.0))
                        .child(card),
                ),
        )
    }

    pub(super) fn queued_messages_visible(&self) -> bool {
        if self.big_picture.rush_session_id().is_none()
            && (self.live_deliverable_page().is_some() || self.voice_scratchpad_visible())
        {
            return false;
        }
        self.transcript_session()
            .is_some_and(|session| self.has_visible_queued_messages(session))
    }

    fn has_visible_queued_messages(&self, session: &AgentSession) -> bool {
        self.visible_queued_messages(session).next().is_some()
    }

    /// Show pending writes in the card without adding them to the queue
    /// that dispatch and edit actions operate on.
    fn visible_queued_messages<'a>(
        &'a self,
        session: &'a AgentSession,
    ) -> impl Iterator<Item = (&'a QueuedMessage, bool)> {
        let boss_chat = self.is_boss_chat_session(session.id);
        let pending = self.pending_desktop_queue_writes.get(&session.id);
        session
            .queued_messages
            .iter()
            .map(move |message| {
                let optimistic =
                    pending.is_some_and(|writes| writes.iter().any(|write| write.id == message.id));
                (message, optimistic)
            })
            .chain(
                pending
                    .into_iter()
                    .flatten()
                    .filter(|message| {
                        !session
                            .queued_messages
                            .iter()
                            .any(|queued| queued.id == message.id)
                    })
                    .map(|message| (message, true)),
            )
            .filter(move |(message, _)| {
                // A steer parked mid-turn renders at the transcript's end, not
                // in this card.
                // Employee notifications stay in the durable queue, where the
                // daemon waits behind user prompts; they are not Boss chat drafts.
                (!boss_chat || !message.is_agent_owned())
                    && !super::runtime::queued_message_is_pending_steer(session, message)
                    && (!message.hidden || queued_message_is_continue(message))
            })
    }

    fn is_boss_chat_session(&self, session_id: Uuid) -> bool {
        self.boss_ui
            .states
            .values()
            .any(|state| state.session_id == Some(session_id))
    }

    /// `session`'s queue card — the bordered, top-rounded sheet of parked
    /// follow-ups a lane insets above its composer card. Shared by the
    /// session column and a side chat's lane.
    pub(super) fn queued_messages_card(
        &self,
        session: &AgentSession,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let session_id = session.id;
        let mut messages = self.visible_queued_messages(session).peekable();
        if messages.peek().is_none() {
            return None;
        }
        let theme = Theme::current(cx);
        let steerable = self.session_can_request_steer(session)
            || (!session.is_busy() && Self::latest_turn_was_user_stopped(session));
        let mut list = div().flex().flex_col().py(px(4.0));
        // Painted rows, not message indices: hidden entries leave gaps, and
        // the card's overflow_hidden clips to a rectangle rather than its
        // rounded corners — so the first rendered row carries the card's top
        // radii itself and only later rows draw a separator.
        let mut rows = 0usize;
        for (message, optimistic) in messages {
            let message_id = message.id;
            // The parked continue nudge is client work too: it renders as a
            // labelled row with a remove control instead of hiding, so the
            // armed composer button has a visible record and a cancel path.
            if queued_message_is_continue(message) {
                let remove_button =
                    self.queued_message_remove_button(session_id, message_id, &theme, cx);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("queued-message-{message_id}")))
                        .min_h(px(30.0))
                        .overflow_hidden()
                        .when(rows == 0, |row| {
                            row.rounded_tl(px(14.0)).rounded_tr(px(14.0))
                        })
                        .when(rows > 0, |row| {
                            row.border_t(hairline()).border_color(theme.separator)
                        })
                        .pl(px(12.0))
                        .pr(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .child(div().h(px(30.0)).flex().items_center().child(icon(
                            "icons/play.svg",
                            12.0,
                            theme.text_tertiary,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .py(px(6.0))
                                .line_height(sp(18.0))
                                .truncate()
                                .text_size(sp(12.5))
                                .text_color(theme.text_secondary)
                                .child(tr!("composer.continue")),
                        )
                        .child(div().h(px(30.0)).flex().items_center().child(remove_button)),
                );
                rows += 1;
                continue;
            }
            // A daemon-owned agent prompt is a parked delivery, not a draft:
            // it renders with the agent badge, and the only local action is
            // cancelling it — edit and steer stay client-owned.
            let agent_owned = message.is_agent_owned();
            let content = if message.visible_content().trim().is_empty() {
                message
                    .attachments
                    .iter()
                    .map(|attachment| attachment.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                waku_protocol::model::atom_visible_text(message.visible_content())
            };
            let retryable = !session.is_busy() && message.durable;
            let interactive = !agent_owned && !optimistic;
            let steer_control = ((steerable || retryable) && interactive).then(|| {
                div()
                    .id(SharedString::from(format!(
                        "queued-message-steer-{message_id}"
                    )))
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_default()
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.overlay_strong))
                    .active(|element| element.opacity(0.8))
                    .text_size(sp(12.5))
                    .text_color(theme.text_secondary)
                    .child(icon(
                        "icons/corner-down-right.svg",
                        11.0,
                        theme.text_secondary,
                    ))
                    .child(tr!("composer.steer"))
                    .when(session.is_busy(), |element| {
                        element.tooltip(Tooltip::text_with_action(
                            tr!("composer.steer_current"),
                            &crate::input::SubmitSteer,
                        ))
                    })
                    .when(!session.is_busy(), |element| {
                        element.tooltip(Tooltip::text(tr!("composer.send_queued")))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.steer_queued_message(session_id, message_id, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.steer_queued_message(session_id, message_id, cx);
                            cx.stop_propagation();
                        }
                    }))
            });
            let menu_handle = self.menu_handle(format!("queued-message-menu-{message_id}"), cx);
            let menu_open = menu_handle.is_open();
            let weak = cx.entity().downgrade();
            let more_control = dropdown_menu(
                div()
                    .id(SharedString::from(format!(
                        "queued-message-more-{message_id}"
                    )))
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_default()
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .when(menu_open, |element| element.bg(theme.overlay_strong))
                    .hover(|element| element.bg(theme.overlay_strong))
                    .active(|element| element.opacity(0.8))
                    .child(icon("icons/ellipsis.svg", 12.5, theme.text_secondary)),
                SharedString::from(format!("queued-message-more-menu-{message_id}")),
                &menu_handle,
                MenuAlign::BelowRight,
                move |_| {
                    let edit_weak = weak.clone();
                    let remove_weak = weak.clone();
                    let remove_item =
                        MenuItem::new(tr!("composer.remove_followup"), move |_, cx| {
                            let _ = remove_weak.update(cx, |this, cx| {
                                this.remove_queued_message(session_id, message_id, cx);
                            });
                        })
                        .icon("icons/trash.svg");
                    if agent_owned {
                        return vec![remove_item];
                    }
                    vec![
                        MenuItem::new(tr!("composer.edit_in_composer"), move |window, cx| {
                            let _ = edit_weak.update(cx, |this, cx| {
                                this.edit_queued_message(session_id, message_id, window, cx);
                            });
                        })
                        .icon("icons/pencil.svg"),
                        remove_item,
                    ]
                },
            );
            list = list.child(
                div()
                    .id(SharedString::from(format!("queued-message-{message_id}")))
                    .min_h(px(30.0))
                    .overflow_hidden()
                    .when(rows == 0, |row| {
                        row.rounded_tl(px(14.0)).rounded_tr(px(14.0))
                    })
                    .when(rows > 0, |row| {
                        row.border_t(hairline()).border_color(theme.separator)
                    })
                    .pl(px(12.0))
                    .pr(px(6.0))
                    .flex()
                    .items_start()
                    .gap(px(9.0))
                    .cursor_default()
                    .when(interactive, |row| {
                        row.tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .hover(|element| element.bg(theme.overlay))
                            .tooltip(Tooltip::text(tr!("composer.edit_in_composer")))
                    })
                    .when(agent_owned, |row| {
                        row.tooltip(Tooltip::text(tr!("transcript.sent_by_agent")))
                    })
                    .child(div().h(px(30.0)).flex().items_center().child(icon(
                        if agent_owned {
                            "icons/bot.svg"
                        } else {
                            "icons/queue.svg"
                        },
                        12.0,
                        theme.text_tertiary,
                    )))
                    // Three lines is enough to recognise a prompt without
                    // the queue becoming a second transcript.
                    .child(queued_preview_body(message, &content, &theme))
                    .when(!optimistic, |row| {
                        row.child(
                            div()
                                .h(px(30.0))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .children(steer_control)
                                .child(self.queued_message_remove_button(
                                    session_id, message_id, &theme, cx,
                                ))
                                .child(more_control),
                        )
                    })
                    .when(interactive, |row| {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_queued_message(session_id, message_id, window, cx);
                        }))
                        .on_key_down(cx.listener(
                            move |this, event: &KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.edit_queued_message(session_id, message_id, window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                    }),
            );
            rows += 1;
        }
        Some(
            div()
                .rounded_tl(px(15.0))
                .rounded_tr(px(15.0))
                .border_t(hairline())
                .border_l(hairline())
                .border_r(hairline())
                .border_color(theme.separator)
                .bg(theme.composer)
                // overflow_hidden clips to a rectangle, not these rounded
                // corners — the first row above carries the matching radii.
                .overflow_hidden()
                .child(list),
        )
    }

    /// A queued row's remove control — shared by follow-ups and the parked
    /// continue nudge, which carries no edit or steer affordance.
    fn queued_message_remove_button(
        &self,
        session_id: Uuid,
        message_id: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!(
                "queued-message-remove-{message_id}"
            )))
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_default()
            .tab_index(0)
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .hover(|element| element.bg(theme.overlay_strong))
            .active(|element| element.opacity(0.8))
            .child(icon("icons/trash.svg", 12.0, theme.text_secondary))
            .tooltip(Tooltip::text(tr!("composer.remove_followup")))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.remove_queued_message(session_id, message_id, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.remove_queued_message(session_id, message_id, cx);
                    cx.stop_propagation();
                }
            }))
    }

    /// The composer most recently focused, when its side-chat surface is
    /// still visible. Composer shortcuts fall back to the main composer when
    /// no visible side-chat composer has taken focus.
    pub(super) fn last_focused_composer_target(&self) -> ModelPickerTarget {
        if let Some(session_id) = self.last_focused_side_chat_composer
            && self.visible_side_chat_id() == Some(session_id)
            && self.side_chat_composers.contains_key(&session_id)
        {
            ModelPickerTarget::SideChat(session_id)
        } else {
            ModelPickerTarget::Composer
        }
    }

    /// The session the composer's submit affordances answer to: the big-
    /// picture target while the overlay is open — `None` there means the next
    /// prompt starts a fresh task — and the selected session everywhere else.
    pub(super) fn composer_session(&self) -> Option<&AgentSession> {
        if self.big_picture.is_open() {
            return self
                .big_picture
                .target()
                .and_then(|id| self.state.sessions.iter().find(|session| session.id == id));
        }
        self.selected_session()
    }

    /// `composer_session` as a bare id, for commands that only need to know
    /// which session the composer answers to.
    pub(super) fn composer_session_id(&self) -> Option<Uuid> {
        self.composer_session().map(|session| session.id)
    }

    /// The composer exists only on the session surface: the tabbed pages,
    /// a main-area terminal, the AGY TUI, and a friend watch all replace
    /// it (Big Picture remounts the same entity, so it stays mounted).
    pub(super) fn composer_mounted(&self) -> bool {
        self.selected_project().is_some()
            && !self.git_commit_overview_visible()
            && self.selected_terminal.is_none()
            && self.projects_page.is_none()
            && !self.notifications.open
            && !self.automations_page
            && self.boss_ui.page.is_none()
            && !self
                .selected_session()
                .is_some_and(|session| session.uses_antigravity_terminal())
            && self.selected_friend_watch().is_none()
    }

    /// Whether the composer holds no draft at all — no text, attachments,
    /// pasted atoms, or staged annotations. ⌘⏎ belongs to the suggestion
    /// chip only while this holds; the `SubmitSteer` handler runs the same
    /// predicate against the submitted text.
    pub(super) fn composer_is_empty(&self, cx: &App) -> bool {
        composer_content_is_empty(
            self.composer.read(cx).content(cx),
            self.composer_attachments.is_empty(),
            self.composer_inline_atoms.is_empty(),
            !self.has_annotations(),
        )
    }

    /// The mutable counterpart of [`Self::composer_session`]: writes land on
    /// the armed card's session while the overlay is open — and on no session
    /// at all when nothing is armed — the selected session otherwise.
    pub(super) fn composer_session_mut(&mut self) -> Option<&mut AgentSession> {
        let id = if self.big_picture.is_open() {
            self.big_picture.target()?
        } else {
            self.state.selected_session?
        };
        self.state.session_mut(id)
    }

    /// The session a model picker's reads and writes act on: a side chat's
    /// own session while its chip owns the picker, the composer session
    /// otherwise. The automation editor owns no session.
    pub(super) fn model_picker_session(&self) -> Option<&AgentSession> {
        match self.model_picker_target {
            ModelPickerTarget::Composer => self.composer_session(),
            ModelPickerTarget::SideChat(session_id) => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id),
            ModelPickerTarget::AutomationEditor | ModelPickerTarget::QaSetup => None,
        }
    }

    /// The mutable counterpart of [`Self::model_picker_session`].
    pub(super) fn model_picker_session_mut(&mut self) -> Option<&mut AgentSession> {
        let session_id = match self.model_picker_target {
            ModelPickerTarget::Composer => return self.composer_session_mut(),
            ModelPickerTarget::SideChat(session_id) => session_id,
            ModelPickerTarget::AutomationEditor | ModelPickerTarget::QaSetup => return None,
        };
        self.state.session_mut(session_id)
    }

    /// The session and project the workspace footer's chips describe and its
    /// pickers configure. Outside Big Picture both come from the selection;
    /// while the overlay is open they follow the composer — the armed card's
    /// session and project, or the standing new-task destination: that
    /// project's unstarted draft when one already exists, and no session at
    /// all before a workspace choice materializes one.
    pub(super) fn workspace_subject(&self) -> (Option<Uuid>, Option<Uuid>) {
        workspace_subject_for(
            self.big_picture.is_open(),
            self.big_picture.target(),
            self.state.selected_session,
            // With no session selected the project chip is the new-task
            // destination — a focused project owns that default.
            self.focused_project_id()
                .filter(|_| self.state.selected_session.is_none())
                .or(self.state.selected_project),
            self.big_picture.new_task_project,
            &self.state.sessions,
            |session| self.session_is_boss_managed(session),
        )
    }

    /// The subject's session, when one exists yet.
    pub(super) fn workspace_subject_session(&self) -> Option<&AgentSession> {
        let (session_id, _) = self.workspace_subject();
        session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
        })
    }

    /// The directory the subject's workspace resolves to — the session's
    /// materialized worktree, else its project's ordinary checkout. `None`
    /// only when the subject names no project at all.
    pub(super) fn workspace_subject_path(&self) -> Option<PathBuf> {
        let (session_id, project_id) = self.workspace_subject();
        let session = session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
        });
        let project = project_id.and_then(|project_id| {
            self.state
                .projects
                .iter()
                .find(|project| project.id == project_id)
        });
        session
            .and_then(|session| self.workspace_path_for_session(session))
            .or_else(|| project.map(|project| project.path.as_path()))
            .map(std::path::Path::to_path_buf)
    }

    /// The workspace the chips should display: the subject session's own,
    /// or — for the overlay's untargeted composer before its draft exists —
    /// the workspace a fresh task in the destination project would open
    /// with.
    pub(super) fn workspace_subject_workspace(&self) -> Option<SessionWorkspace> {
        if let Some(session) = self.workspace_subject_session() {
            return Some(session.workspace.clone());
        }
        let (_, project_id) = self.workspace_subject();
        project_id.map(|project_id| self.state.workspace_for_new_session(project_id))
    }

    /// A submit click goes where Enter would: the overlay's own routing while
    /// Big Picture is open, the selected session otherwise.
    fn route_composer_submission(
        &mut self,
        submission: ComposerSubmission,
        navigate_after_send: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !submission.hidden {
            let prompt = submission.human_prompt().trim().to_owned();
            if !prompt.is_empty() {
                self.command_palette.last_submitted_prompt = Some(prompt);
            }
        }
        if self.big_picture.is_open() {
            self.submit_big_picture_draft(submission, navigate_after_send, cx)
        } else {
            self.submit_composer_submission(submission, cx);
            true
        }
    }

    /// The received transfer behind a quarantined session that hasn't run
    /// yet — its note and file location are what an empty-composer Enter
    /// hands to the agent. The materialized receipt turn never sets
    /// `provider_turn_started`, so the first real prompt is what retires the
    /// affordance; a busy session is mid-turn already.
    pub(super) fn quarantine_handoff_transfer(
        &self,
        session: &AgentSession,
    ) -> Option<TransferInfo> {
        if !session.quarantined || session.status.is_busy() || session.provider_turns_after(0) > 0 {
            return None;
        }
        self.friends_state
            .transfers
            .iter()
            .find(|transfer| {
                transfer.session_id == Some(session.id)
                    && transfer.direction == TransferDirection::Incoming
                    && transfer.status == TransferStatus::Done
            })
            .cloned()
    }

    /// The submission an empty-composer Enter sends on a quarantined
    /// transfer session: the sender's note plus where the files landed, so
    /// the agent can reach them in the sandbox. The bubble shows the note
    /// when there is one — the path line is transport context.
    pub(super) fn quarantine_handoff_submission(
        &self,
        session: &AgentSession,
    ) -> Option<ComposerSubmission> {
        let transfer = self.quarantine_handoff_transfer(session)?;
        let dest_dir = transfer.dest_dir?;
        let context = format!(
            "{} sent me \"{}\" — the files are in {}.",
            transfer.peer_name,
            transfer.title,
            dest_dir.display()
        );
        let note = transfer
            .note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty());
        let prompt = match note {
            Some(note) => format!("{context}\n\n{note}"),
            None => context,
        };
        let display = note.unwrap_or(&prompt).to_owned();
        let mut submission = ComposerSubmission::plain(prompt);
        submission.display_content = Some(display.clone());
        submission.human_content = Some(display);
        Some(submission)
    }

    /// `composer_submit_action` plus the quarantined-transfer hand-off: an
    /// idle session whose received files haven't been handed to the agent
    /// yet gets the same no-draft Continue affordance as a stopped turn.
    pub(super) fn composer_submit_action_for(
        &self,
        session: Option<&AgentSession>,
        preparing: bool,
        has_draft: bool,
    ) -> ComposerSubmitAction {
        if !has_draft
            && session
                .is_some_and(|session| self.runtime_submission_checks.contains_key(&session.id))
        {
            return ComposerSubmitAction::Stop;
        }
        let refreshing = session.is_some_and(|session| !self.session_detail_is_ready(session));
        if preparing || refreshing {
            return composer_submit_action(session, preparing || refreshing, has_draft);
        }
        if !has_draft
            && session.is_some_and(|session| {
                self.session_awaits_continue(session)
                    || self.counsel_can_continue(session)
                    || self.quarantine_handoff_transfer(session).is_some()
            })
        {
            return ComposerSubmitAction::Continue;
        }
        composer_submit_action(session, preparing, has_draft)
    }

    /// The composer slot's quarantine boundary: a banner above the live
    /// composer carrying the Trust action that clears the flag.
    fn render_quarantine_card(&self, session_id: Uuid, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        div()
            .flex_none()
            .px(px(COMPOSER_GUTTER))
            .pb(px(8.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(COMPOSER_MAX_WIDTH))
                    .mx_auto()
                    .rounded(px(18.0))
                    .border(hairline())
                    .border_color(theme.border)
                    .bg(theme.composer)
                    .py(px(10.0))
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon("icons/lock.svg", 14.0, theme.text_tertiary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .whitespace_normal()
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .text_color(theme.text)
                                    .child(tr!("friends.quarantined_title")),
                            )
                            .child(
                                div()
                                    .text_size(sp(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(tr!("friends.quarantined_hint")),
                            ),
                    )
                    .child(
                        div()
                            .id("trust-transfer")
                            .tab_index(0)
                            .focus_visible(|style| style.bg(theme.focus_highlight()))
                            .h(px(26.0))
                            .px(px(10.0))
                            .flex_none()
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_default()
                            .bg(theme.inverse)
                            .hover(|element| element.bg(theme.inverse.opacity(0.85)))
                            .child(icon("icons/lock-open.svg", 12.0, theme.on_inverse))
                            .child(
                                div()
                                    .text_size(sp(12.0))
                                    .text_color(theme.on_inverse)
                                    .child(tr!("friends.trust")),
                            )
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.trust_transfer_session(session_id, cx);
                            }))
                            .on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, _window, cx| {
                                    if !event.keystroke.modifiers.modified()
                                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    {
                                        this.trust_transfer_session(session_id, cx);
                                        cx.stop_propagation();
                                    }
                                },
                            )),
                    ),
            )
    }

    /// A received-file session stays quarantined until the user trusts it —
    /// the composer stays live (chatting about the files is the point, and
    /// the sandbox is the boundary), and a banner above it carries the flag
    /// and the Trust action.
    pub(super) fn render_composer(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let quarantined = self
            .composer_session()
            .filter(|session| session.quarantined && session.detail_loaded)
            .map(|session| session.id);
        let field = self.render_composer_field(window, cx);
        let field = if self.duo.session_id().is_some()
            && self.duo.session_id() == self.state.selected_session
        {
            div()
                .flex()
                .flex_col()
                .child(self.render_duo_transport(cx))
                .child(field)
        } else {
            field
        };
        let Some(session_id) = quarantined else {
            return field;
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(self.render_quarantine_card(session_id, cx))
            .child(field)
    }

    fn render_composer_field(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let save_draft_chip = self.render_save_draft_chip(window, cx);
        let action_suggestion = if self.big_picture.is_open() {
            None
        } else {
            self.render_action_suggestion(window, cx)
        };
        // A sealed planning session no longer takes prompts — a muted card
        // in the composer's slot carries the state instead.
        let field = if let Some(session) = self
            .composer_session()
            .filter(|session| self.plan_execution_locked(session))
        {
            self.render_plan_sealed_card(session, cx)
        } else {
            div()
                .flex_none()
                .px(px(COMPOSER_GUTTER + 1.))
                .py(px(1.))
                .child(self.render_composer_card(&ComposerCard::Main, window, cx))
        };
        if save_draft_chip.is_none() && action_suggestion.is_none() {
            return field;
        }
        // Accessory chips borrow the transcript's airspace without changing
        // its viewport. Anchor their bottom above the parked queue so wrapped
        // rows grow upward; only the queue reserves height in the lane.
        let queue_height =
            if self.big_picture.is_open() && self.big_picture.rush_session_id().is_none() {
                0.0
            } else {
                self.composer_autocomplete.queue_card_height()
            };
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div().flex_none().relative().h_0().child(
                    div()
                        .absolute()
                        .bottom(px(8.0 + queue_height))
                        .left_0()
                        .right_0()
                        .px(px(COMPOSER_GUTTER))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(COMPOSER_MAX_WIDTH))
                                .mx_auto()
                                .pl(px(COMPOSER_CHIP_INSET))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(save_draft_chip)
                                .children(action_suggestion),
                        ),
                ),
            )
            .child(field)
    }

    fn render_save_draft_chip(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.composer_is_empty(cx) || self.queued_messages_visible() {
            return None;
        }
        let theme = Theme::current(cx);
        let focus = self.transcript_control_focus("composer-save-draft", cx);
        let shortcut = crate::ui::shortcut::ShortcutHint::action_in(
            &crate::SaveFile,
            &self.composer_focus(cx),
        )
        .resolve(window, cx);
        Some(
            div().flex_none().child(
                div()
                    .id("composer-save-draft-suggestion")
                    .track_focus(&focus)
                    .tab_index(0)
                    .h(px(24.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .border(hairline())
                    .border_color(theme.border_subtle)
                    .bg(theme.raised)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_default()
                    .text_size(sp(12.5))
                    .text_color(theme.text)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .hover(|element| element.bg(theme.raised.blend(theme.overlay_strong)))
                    .child(icon("icons/compose.svg", 11.0, theme.text_secondary))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(5.0))
                            .child(tr!("drafts.save_action"))
                            .when_some(shortcut, |row, label| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_size(sp(11.0))
                                        .text_color(theme.text_tertiary)
                                        .child(label),
                                )
                            }),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_saved_draft(window, cx);
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.create_saved_draft(window, cx);
                            cx.stop_propagation();
                        }
                    })),
            ),
        )
    }

    /// The composer card — rounded field, chip row, send/stop button —
    /// shared by the session column and a side chat's panel copy.
    /// `surface` decides which session the card reports and where its
    /// submit goes: a side chat's copy leaves out the affordances that
    /// belong to the main draft and gives each side chat its own attachments.
    #[track_caller]
    fn render_boss_reply_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.composer_session().and_then(|session| self.boss_chat_key_for(session))?;
        let (_, excerpt) = self.boss_ui.reply_drafts.get(&key)?;
        let theme = Theme::current(cx);
        let focus = self.transcript_control_focus("dismiss-boss-reply", cx);
        Some(div()
            .mx(px(12.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(theme.overlay)
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(sp(12.0))
            .text_color(theme.text_secondary)
            .child(icon("icons/undo.svg", 14.0, theme.text_secondary).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(excerpt.clone()))
            .child(div()
                .id("dismiss-boss-reply")
                .track_focus(&focus)
                .tab_index(0)
                .p(px(5.0))
                .rounded(px(5.0))
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .hover(|style| style.bg(theme.overlay_strong))
                .tooltip(Tooltip::text(tr!("boss.dismiss_reply")))
                .on_activation(cx, move |this, window, cx| {
                    this.boss_ui.reply_drafts.remove(&key);
                    window.focus(&this.composer.read(cx).focus(), cx);
                    cx.notify();
                })
                .child(icon("icons/x.svg", 14.0, theme.text_secondary)))
            .into_any_element())
    }

    pub(super) fn render_composer_card(
        &self,
        surface: &ComposerCard,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let interactive = matches!(surface, ComposerCard::Main);
        let session = match surface {
            ComposerCard::Main => self.composer_session(),
            ComposerCard::SideChat { session_id, .. } => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id),
        };
        let session_id = session.map(|session| session.id);
        // The VoicePad owner this card answers to — a live deliverable
        // page's own pad on the main card, the chat's session everywhere
        // else.
        let pad_owner = match surface {
            ComposerCard::Main => self.composer_voice_pad_owner(),
            ComposerCard::SideChat { .. } => session_id,
        };
        let composer = match surface {
            ComposerCard::Main => self.composer.clone(),
            ComposerCard::SideChat { composer, .. } => composer.clone(),
        };
        let controls = ComposerControls {
            session,
            interactive,
            model_pickers: interactive || session.is_some_and(|session| !session.has_started()),
            model_edit_session: if interactive {
                None
            } else {
                session.map(|session| session.id)
            },
            focus_restore: composer.read(cx).focus(),
            id_prefix: if interactive { "" } else { "side-chat-" },
        };
        // A submission still preparing is stoppable — the busy session shows
        // Stop — while a response fork has no abandon path at all.
        let preparing = session
            .is_some_and(|session| self.response_fork_preparations.contains_key(&session.id));
        let (has_staged_content, attachments) = match surface {
            ComposerCard::Main => (
                !self.composer_inline_atoms.is_empty() || self.annotation_count() != 0,
                self.composer_attachments.as_slice(),
            ),
            ComposerCard::SideChat { session_id, .. } => {
                let chat = self.side_chat_composers.get(session_id);
                (
                    self.side_chat_has_staged_content(*session_id),
                    chat.map(|chat| chat.attachments.as_slice()).unwrap_or_default(),
                )
            }
        };
        let has_draft = !composer.read(cx).content(cx).trim().is_empty()
            || has_staged_content
            || !attachments.is_empty()
            // A scratchpad holding speech counts as draft — its send is
            // the same one Enter performs while the panel is up.
            || (interactive && self.voice_scratchpad_sendable());
        let panel_employee = match surface {
            ComposerCard::Main => None,
            ComposerCard::SideChat { session_id, .. } => Some(*session_id),
        };
        let boss_command = match panel_employee {
            Some(id) => self.employee_panel_command(id),
            None => self.composer_boss_command(),
        };
        let employee_control = boss_command
            .as_ref()
            .and_then(|command| self.employee_prompt_control(command));
        let prompt_blocked = employee_control
            .as_ref()
            .is_some_and(|control| control.reason.is_some());
        // A typed draft always means Send — the continue affordance exists
        // only while the composer is completely empty.
        let submit_action =
            if prompt_blocked || (interactive && self.live_deliverable_page().is_some()) {
                ComposerSubmitAction::Send
            } else {
                self.composer_submit_action_for(session, preparing, has_draft)
            };
        let escape_stop_armed = session.is_some_and(|session| {
            self.escape_stop_confirmation
                .is_armed_for(EscapeStopTarget::for_session(session), Instant::now())
        });
        // With no provider to run it, a draft has nowhere to go. The button
        // reads as unavailable and the submission path refuses too, so
        // `enter` cannot slip past a disabled control.
        let no_providers = self.model_picker_has_no_providers();
        let detail_ready = session.is_none_or(|session| self.session_detail_is_ready(session));
        let can_send = has_draft && !no_providers && detail_ready && !prompt_blocked;
        // Continue needs no draft — an interrupted session is exactly what
        // makes it available — but it still needs a provider to run.
        let can_continue = !no_providers && detail_ready && !prompt_blocked;
        let (autocomplete, autocomplete_actionable) = if prompt_blocked {
            (None, false)
        } else {
            match self.render_composer_autocomplete_for(surface, window, cx) {
                Some((element, actionable)) => (Some(element), actionable),
                None => (None, false),
            }
        };
        let autocomplete_loading = autocomplete.is_some() && !autocomplete_actionable;
        let draft_ready = !has_draft
            && !prompt_blocked
            && autocomplete.is_none()
            && composer.read(cx).content(cx).is_empty();
        let draft_count = if draft_ready {
            self.available_drafts(surface, false).count()
        } else {
            0
        };
        // Files dragged in from the OS light the card up as a drop target and
        // stage as attachment chips. The wash arrives pre-blended because a
        // drag-over refinement replaces the card's fill rather than
        // compositing over it.
        let drop_wash = theme.composer.blend(theme.overlay_strong);
        let drop_ring = theme.accent.opacity(0.7);
        // The chrome artwork marks the sends that land on a boss surface:
        // the boss chat and planning sessions' own cards, plus the main
        // card while an armed boss command reroutes its submission to the
        // boss chat — a viewed employee or an armed deliverable riding
        // along as context. A chip-picked employee leaves the boss path
        // entirely, so its send keeps the plain filled disc too.
        let boss_send = session.is_some_and(|session| self.session_is_boss_owned(session))
            || boss_command.as_ref().is_some_and(|command| {
                matches!(self.composer_target(command), boss::ComposerTarget::Boss)
            });
        let send_route = surface.clone();
        let queue_route = surface.clone();
        let continue_route = surface.clone();
        div()
            .w_full()
            .when(interactive || self.panel_fullscreen_active(), |card| {
                card.max_w(px(COMPOSER_MAX_WIDTH - 2.)).mx_auto()
            })
            .raised_card(&theme, Card::Composer)
            // Horizontal insets live on each row (and inside the field's
            // scroll viewport, via `padding_x`) rather than on the card,
            // so the field's overlay scrollbar can hug the card's edge.
            .py(px(10.) - hairline())
            .drag_over::<SidebarSessionDrag>(move |style, _, _, _| {
                style.bg(drop_wash).border_color(drop_ring)
            })
            .drag_over::<SidebarDeliverableDrag>(move |style, _, _, _| {
                style.bg(drop_wash).border_color(drop_ring)
            })
            .on_drop({
                let surface = surface.clone();
                cx.listener(move |this, drag: &SidebarSessionDrag, window, cx| {
                    this.stage_session_reference_for(
                        &surface,
                        drag.session_id,
                        &drag.title,
                        window,
                        cx,
                    );
                })
            })
            .on_drop({
                let surface = surface.clone();
                cx.listener(move |this, drag: &SidebarDeliverableDrag, window, cx| {
                    this.stage_deliverable_reference_for(&surface, drag, window, cx);
                })
            })
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.bg(drop_wash).border_color(drop_ring)
            })
            .on_drop({
                let surface = surface.clone();
                cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                    this.stage_dropped_files_for(&surface, paths, window, cx);
                })
            })
            .when(interactive, |card| {
                // The same highlight when the drag is anywhere over the
                // session column — the card is where the chips will land.
                card.group_drag_over::<ExternalPaths>(SESSION_DROP_GROUP, move |style| {
                    style.bg(drop_wash).border_color(drop_ring)
                })
                .group_drag_over::<SidebarSessionDrag>(SESSION_DROP_GROUP, move |style| {
                    style.bg(drop_wash).border_color(drop_ring)
                })
                .group_drag_over::<SidebarDeliverableDrag>(SESSION_DROP_GROUP, move |style| {
                    style.bg(drop_wash).border_color(drop_ring)
                })
            })
            // Anchor for the bounds probe the autocomplete popup aligns to.
            .relative()
            .when_some(
                self.surface_ui(surface).map(|ui| ui.card_bounds_cell()),
                |card, cell| card.child(super::autocomplete::composer_card_bounds_probe(cell)),
            )
            // Only while the popup has selectable rows: the key context
            // routes arrows, `enter`, `tab` and `escape` here as actions,
            // out from under the focused field. The loading state takes
            // only Escape, so it can dismiss without swallowing input.
            .when(autocomplete_actionable, |card| {
                let surface = surface.clone();
                card.key_context("ComposerAutocomplete")
                    .on_action(cx.listener({
                        let surface = surface.clone();
                        move |this, _: &SelectNextEntry, window, cx| {
                            this.move_autocomplete_highlight(&surface, "down", window, cx);
                        }
                    }))
                    .on_action(cx.listener({
                        let surface = surface.clone();
                        move |this, _: &SelectPreviousEntry, window, cx| {
                            this.move_autocomplete_highlight(&surface, "up", window, cx);
                        }
                    }))
                    .on_action(cx.listener({
                        let surface = surface.clone();
                        move |this, _: &ConfirmEntry, window, cx| {
                            this.accept_autocomplete(&surface, None, window, cx);
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &DismissMenu, _, cx| {
                        this.dismiss_autocomplete(&surface, cx);
                    }))
            })
            .when(autocomplete_loading, |card| {
                let surface = surface.clone();
                card.key_context("ComposerAutocompleteLoading")
                    .on_action(cx.listener(move |this, _: &DismissMenu, _, cx| {
                        this.dismiss_autocomplete(&surface, cx);
                    }))
            })
            .when(
                draft_ready && (draft_count > 0 || self.draft_picker.is_some()),
                |card| self.with_draft_picker(card, surface, window, cx),
            )
            .children(autocomplete)
            .when(interactive, |card| {
                // Big Picture's "replying to" chip; absent everywhere else.
                card.children(self.render_big_picture_target_chip(cx))
            })
            .when(!attachments.is_empty(), |card| {
                card.child(self.render_composer_attachments(surface, attachments, &controls, cx))
            })
            .children(self.render_annotation_chip_for(surface, cx))
            .when(matches!(surface, ComposerCard::Main), |card| {
                card.children(self.render_boss_reply_preview(cx))
            })
            // The `Voicepad · N lines` pill — and the clear's explicit
            // recovery — sits above the field, placed like the
            // annotation chip.
            .when_some(pad_owner, |card, owner| {
                card.children(
                    self.render_voice_pad_pill_row(
                        owner,
                        press_to_talk::PressToTalkContext::Composer { owner },
                        cx,
                    )
                    .map(|pill| div().px(px(14.0)).pb(px(6.0)).flex().child(pill)),
                )
            })
            // The plan-approval chip and the briefing's pause/resume float
            // above the card like suggestion chips — they ride the
            // suggestion row instead while that slot is claimed.
            .when(interactive, |card| {
                card.children(self.render_composer_float_chips(window, &theme, cx))
            })
            .child(
                div()
                    .pt(px(2.0))
                    .when(prompt_blocked, |field| field.opacity(0.55))
                    .child(composer),
            )
            .when_some(employee_control, |card, control| {
                let message = control.reason;
                card.when_some(message, |card, message| {
                    card.child(
                        div()
                            .px(px(14.0))
                            .pt(px(6.0))
                            .text_size(sp(12.0))
                            .text_color(theme.text_secondary)
                            .child(message),
                    )
                })
                .when_some(control.successor_id, |card, successor| {
                    let key = boss_command
                        .as_ref()
                        .and_then(|command| self.composer_command_daemon(command));
                    card.child(
                        div().px(px(14.0)).pt(px(4.0)).child(
                            div()
                                .id("message-current-employee")
                                .track_focus(
                                    &self.transcript_control_focus("message-current-employee", cx),
                                )
                                .tab_index(0)
                                .rounded(px(8.0))
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .child(
                                    MenuChip::new("message-current-employee-label")
                                        .label(tr!("boss.message_current_employee"))
                                        .caret(false),
                                )
                                .on_activation(cx, move |this, _, cx| {
                                    this.request_session_activation(
                                        successor,
                                        SessionActivationTransition::Inspect,
                                        cx,
                                    );
                                    if let Some(key) = key {
                                        this.set_composer_target_for(
                                            key,
                                            Some(successor),
                                            panel_employee.map(|_| successor),
                                            cx,
                                        );
                                    }
                                }),
                        ),
                    )
                })
            })
            // The paste chip's floating editor, anchored below the
            // atom's painted label.
            .when(interactive, |card| {
                card.children(self.render_pasted_text_editor(cx))
            })
            // Press to Talk's chrome — the hold's status, the latest
            // recording's bubble, or the outcome — floats above the
            // card in the slot suggestions and status markers share.
            .when_some(pad_owner, |card, owner| {
                card.children(self.render_press_to_talk_composer_chrome(surface, owner, cx))
            })
            .child(
                div()
                    .mt(px(6.0))
                    .px(px(9.) - hairline())
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(sp(12.5))
                    .line_height(sp(14.0))
                    // An armed boss command names its destination before
                    // the model picker — the chips still describe the
                    // viewed session.
                    .children(boss_command.as_ref().and_then(|command| {
                        self.render_boss_command_chip(command, panel_employee, cx)
                    }))
                    .child(self.render_attachment_control(surface, &controls, cx))
                    .child(self.render_provider_model_control(&controls, cx))
                    .children(self.render_model_traits_control(&controls, cx))
                    .children(self.render_agent_preset_control(&controls, cx))
                    .children(self.render_access_control(&controls, cx))
                    .children(self.render_composer_incognito_chip(&controls, cx))
                    .children(self.render_drafts_count_button(&controls, surface, draft_count, cx))
                    .children(self.render_goal_control(&controls, cx))
                    .when(
                        interactive
                            && matches!(surface, ComposerCard::Main)
                            && cfg!(all(target_os = "macos", target_arch = "aarch64"))
                            && self.state.composer_dictation_experiment_enabled
                            && self.state.composer_dictation_enabled,
                        |row| {
                            let (label, tooltip, recording) = match &self.dictation_state {
                                DictationState::Idle => {
                                    (None, tr!("composer.dictation_start"), false)
                                }
                                DictationState::ModelDownloading => (
                                    Some(tr!("composer.dictation_downloading")),
                                    tr!("composer.dictation_downloading"),
                                    false,
                                ),
                                DictationState::Recording => (
                                    Some(tr!("composer.dictation_recording")),
                                    tr!("composer.dictation_stop"),
                                    true,
                                ),
                                DictationState::Transcribing => (
                                    Some(tr!("composer.dictation_transcribing")),
                                    tr!("composer.dictation_transcribing"),
                                    false,
                                ),
                                DictationState::Error(error) => {
                                    (Some(error.clone()), error.clone(), false)
                                }
                            };
                            row.child(
                                div()
                                    .id(controls.chip_id("dictation"))
                                    .tab_index(0)
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .flex_none()
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_default()
                                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                                    .hover(|element| element.bg(theme.overlay))
                                    .active(|element| element.bg(theme.overlay_strong))
                                    .aria_label(tooltip.clone())
                                    .tooltip(Tooltip::text(tooltip))
                                    .when(
                                        !matches!(
                                            &self.dictation_state,
                                            DictationState::ModelDownloading
                                                | DictationState::Transcribing
                                        ),
                                        |element| {
                                            element.on_activation(cx, |this, _, cx| {
                                                this.toggle_dictation(cx);
                                            })
                                        },
                                    )
                                    .child(icon(
                                        if recording {
                                            "icons/square.svg"
                                        } else {
                                            "icons/mic.svg"
                                        },
                                        14.0,
                                        if recording {
                                            theme.danger
                                        } else {
                                            theme.text_secondary
                                        },
                                    )),
                            )
                            .when_some(label, |row, label| {
                                row.child(
                                    div()
                                        .max_w(px(180.0))
                                        .truncate()
                                        .text_size(sp(11.5))
                                        .text_color(if recording {
                                            theme.danger
                                        } else {
                                            theme.text_secondary
                                        })
                                        .child(label),
                                )
                            })
                        },
                    )
                    .child(div().flex_1())
                    // The VP button lives on the main card only — one
                    // dictation session at a time, bound to that owner.
                    .children(if interactive {
                        self.render_voice_scratchpad_button(
                            &controls,
                            self.composer_voice_pad_owner(),
                            cx,
                        )
                    } else {
                        None
                    })
                    .child(match submit_action {
                        ComposerSubmitAction::Preparing => div()
                            .id(controls.chip_id("send-or-stop"))
                            .w(px(28.0))
                            .h(px(28.0))
                            .flex_none()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_default()
                            .bg(theme.overlay_strong)
                            .child(motion::spin(icon(
                                "icons/loader-circle.svg",
                                15.0,
                                theme.text_secondary,
                            )))
                            .tooltip(Tooltip::text(tr!("composer.preparing_task"))),
                        ComposerSubmitAction::Stop => div()
                            .id(controls.chip_id("working-actions"))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(controls.chip_id("send-or-stop"))
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .flex_none()
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_default()
                                    .bg(theme.inverse)
                                    .hover(|element| element.opacity(0.85))
                                    .active(|element| element.opacity(0.7))
                                    .when(escape_stop_armed, |element| {
                                        element.child(
                                            div()
                                                .text_size(sp(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.on_inverse)
                                                .child("Esc"),
                                        )
                                    })
                                    .when(!escape_stop_armed, |element| {
                                        element.child(icon(
                                            "icons/stop.svg",
                                            18.0,
                                            theme.on_inverse,
                                        ))
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(session_id) = session_id {
                                            this.stop_composer_session(session_id, cx);
                                        }
                                    })),
                            )
                            .when(can_send, |element| {
                                element.child(
                                    div()
                                        .id(controls.chip_id("queue-follow-up"))
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .flex_none()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_default()
                                        .bg(theme.inverse)
                                        .hover(|element| element.opacity(0.9))
                                        .active(|element| element.opacity(0.8))
                                        .child(icon("icons/send.svg", 16.0, theme.on_inverse))
                                        .tooltip(Tooltip::text(tr!("composer.queue_followup")))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.submit_composer_card_draft(&queue_route, cx);
                                        })),
                                )
                            }),
                        ComposerSubmitAction::Send => div()
                            .id(controls.chip_id("send-or-stop"))
                            .w(px(28.0))
                            .h(px(28.0))
                            .flex_none()
                            .rounded_full()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!boss_send, |element| {
                                element.bg(if can_send {
                                    theme.inverse
                                } else {
                                    theme.overlay_strong
                                })
                            })
                            // The webp's canvas is 30×31pt — the disc
                            // floats inside it with drop-shadow bleed —
                            // so it draws at that designed size and
                            // overhangs the frame a pixel. Inset into the
                            // 28pt frame, the visible disc shrank to ~25pt.
                            .when(boss_send, |element| {
                                element.child(
                                    img("images/send-button-chrome.webp")
                                        .absolute()
                                        .top(px(-1.0))
                                        .left(px(-1.0))
                                        .w(px(30.0))
                                        .h(px(31.0))
                                        .opacity(if can_send { 1.0 } else { 0.5 }),
                                )
                            })
                            .when(can_send, |element| {
                                element
                                    .cursor_default()
                                    .hover(|element| element.opacity(0.9))
                                    .active(|element| element.opacity(0.8))
                            })
                            // The design stacks a light underlay stroke
                            // beneath the dark arrow so it stays legible
                            // over the chrome artwork in every scheme.
                            // Both arrows stay at full opacity — only the
                            // chrome image dims when there is nothing to
                            // send.
                            .when(boss_send, |element| {
                                element
                                    .child(
                                        img("icons/send-chrome-underlay.svg")
                                            .absolute()
                                            .top(px(6.0))
                                            .left(px(6.0))
                                            .size(px(16.0)),
                                    )
                                    .child(
                                        img("icons/send-chrome-arrow.svg")
                                            .absolute()
                                            .top(px(6.0))
                                            .left(px(6.0))
                                            .size(px(16.0)),
                                    )
                            })
                            .when(!boss_send, |element| {
                                element.child(icon(
                                    "icons/send.svg",
                                    16.0,
                                    if can_send {
                                        theme.on_inverse
                                    } else {
                                        theme.text_ghost
                                    },
                                ))
                            })
                            // Says why the button is dead, for the case
                            // the draft is ready and the machine is not.
                            .when(no_providers, |element| {
                                element.tooltip(Tooltip::text(tr!("composer.no_providers")))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_composer_card_draft(&send_route, cx);
                            })),
                        ComposerSubmitAction::Continue => {
                            let continue_state = session.map_or(ContinueState::Ready, |session| {
                                continue_state(session, self.stopped_queue_sends.get(&session.id))
                            });
                            let armed = continue_state != ContinueState::Ready;
                            let live = !armed && can_continue;
                            let tooltip = match continue_state {
                                ContinueState::Armed => Some(
                                    if session_id
                                        .is_some_and(|id| self.ending_checkpoint_pending(id))
                                    {
                                        tr!("composer.continue_after_check")
                                    } else {
                                        tr!("composer.continue_queued")
                                    },
                                ),
                                ContinueState::Covered => None,
                                ContinueState::Ready => Some(if no_providers {
                                    tr!("composer.no_providers")
                                } else {
                                    tr!("composer.continue")
                                }),
                            };
                            div()
                                .id(controls.chip_id("send-or-stop"))
                                .w(px(28.0))
                                .h(px(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(if armed || can_continue {
                                    theme.inverse
                                } else {
                                    theme.overlay_strong
                                })
                                .when(live, |element| {
                                    element
                                        .cursor_default()
                                        .hover(|element| element.opacity(0.9))
                                        .active(|element| element.opacity(0.8))
                                })
                                .child(if armed {
                                    motion::spin_slow(icon(
                                        "icons/loader-circle.svg",
                                        13.0,
                                        theme.on_inverse,
                                    ))
                                } else {
                                    icon(
                                        "icons/play.svg",
                                        13.0,
                                        if can_continue {
                                            theme.on_inverse
                                        } else {
                                            theme.text_ghost
                                        },
                                    )
                                    .into_any_element()
                                })
                                .when_some(tooltip, |element, text| {
                                    element.tooltip(Tooltip::text(text))
                                })
                                .when(live, |element| {
                                    element.on_click(cx.listener(move |this, _, _, cx| {
                                        match &continue_route {
                                            ComposerCard::Main => {
                                                this.continue_interrupted_session(cx)
                                            }
                                            ComposerCard::SideChat { session_id, .. } => this
                                                .continue_interrupted_session_to(*session_id, cx),
                                        }
                                    }))
                                })
                        }
                    }),
            )
    }

    /// Where a card's send button routes its draft. The session column's
    /// honors Big Picture's targeting; a side chat sends to its own session.
    fn submit_composer_card_draft(&mut self, surface: &ComposerCard, cx: &mut Context<Self>) {
        let session_id = match surface {
            ComposerCard::Main => self.composer_session().map(|session| session.id),
            ComposerCard::SideChat { session_id, .. } => Some(*session_id),
        };
        if let Some(session_id) = session_id.filter(|id| {
            self.state
                .sessions
                .iter()
                .any(|session| session.id == *id && !self.session_detail_is_ready(session))
        }) {
            self.ensure_session_loaded(session_id, cx);
            cx.notify();
            return;
        }
        match surface {
            ComposerCard::Main => {
                if self.voice_scratchpad_sendable() {
                    // The scratchpad owns send while it's up — the same
                    // path Enter takes; a typed draft stays underneath.
                    self.submit_voice_scratchpad(cx);
                    return;
                }
                self.send_main_composer_draft(false, cx);
            }
            ComposerCard::SideChat {
                session_id,
                composer,
            } => {
                let prompt = composer.read(cx).content(cx).to_owned();
                if prompt.trim().is_empty() && !self.side_chat_has_staged_content(*session_id) {
                    return;
                }
                composer.update(cx, |input, cx| input.clear(cx));
                self.submit_side_chat_prompt(*session_id, prompt, cx);
            }
        }
    }

    fn send_main_composer_draft(
        &mut self,
        navigate_after_send: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let prompt = self.composer.read(cx).content(cx).to_owned();
        let Some(submission) = self.submission_with_attachments(&prompt, cx) else {
            return false;
        };
        self.composer.update(cx, |input, cx| input.clear(cx));
        self.route_composer_submission(submission, navigate_after_send, cx)
    }

    pub(super) fn submit_composer_marked_paste(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.composer_session() {
            let session_id = session.id;
            if !self.qa_accepts_submission(session_id)
                || self.response_fork_preparations.contains_key(&session_id)
            {
                return;
            }
            if !self.session_detail_is_ready(session) {
                self.ensure_session_loaded(session_id, cx);
                cx.notify();
                return;
            }
        } else if !self.big_picture.is_open() && self.composer_boss_command().is_none() {
            return;
        }
        if self.send_main_composer_draft(true, cx) {
            self.go_to_next_unread_completion_action(&GoToNextUnreadCompletion, window, cx);
        }
    }

    /// The paste chip's floating editor — the comment-annotation card's
    /// twin, anchored below the atom's painted label in the composer.
    fn render_pasted_text_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.pasted_text_editor.as_ref()?;
        let anchor = self
            .composer
            .read(cx)
            .inline_atom_label_bounds(editor.marker, cx)?;
        let theme = Theme::current(cx);
        let trash_focus = self.transcript_control_focus("pasted-text-remove", cx);
        let card = div()
            .occlude()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if matches!(event.button, MouseButton::Navigate(_)) {
                    // Navigation clears the outgoing editor, so save its text first.
                    this.commit_pasted_text_editor(cx);
                    this.navigation_mouse_down(event, window, cx);
                }
            }))
            .key_context(PASTED_TEXT_CONTEXT)
            .on_action(cx.listener(|this, _: &DismissMenu, window, cx| {
                this.discard_pasted_text_editor(window, cx);
            }))
            // The field's escape arrives as `Clear` — it is not opted into
            // `clear_on_escape`, so the action propagates up to the card.
            .on_action(cx.listener(|this, _: &Clear, window, cx| {
                this.discard_pasted_text_editor(window, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.commit_pasted_text_editor(cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("pasted-text-editor-card")
                    .w(px(360.0))
                    .p(px(6.0))
                    .font_family(crate::fonts::current(cx).ui)
                    .rounded(px(11.0))
                    .border(hairline())
                    .border_color(theme.border_subtle)
                    .bg(theme.raised)
                    .shadow_lg()
                    .flex()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.pasted_text_input.clone()),
                    )
                    .child(
                        icon_button("pasted-text-remove", "icons/trash.svg", theme)
                            .track_focus(&trash_focus)
                            .tab_index(0)
                            .tooltip(Tooltip::text(tr!("composer.remove_pasted_block")))
                            .on_activation(cx, |this, window, cx| {
                                this.remove_pasted_atom(window, cx);
                            }),
                    ),
            );
        Some(
            deferred(FloatingSurface::new(
                motion::surface_enter("pasted-text-editor-enter", card).into_any_element(),
                anchor,
                MenuAlign::BelowLeft,
                px(6.0),
                px(8.0),
            ))
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_branch_selector(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::current(cx);
        let (subject_session_id, subject_project_id) = self.workspace_subject();
        let session = subject_session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
        });
        let subject_project = subject_project_id.and_then(|project_id| {
            self.state
                .projects
                .iter()
                .find(|project| project.id == project_id)
        });
        let project = subject_project.filter(|project| !project.is_projectless())?;
        let workspace = session
            .map(|session| session.workspace.clone())
            .unwrap_or_else(|| self.state.workspace_for_new_session(project.id));
        let workspace_path = session
            .and_then(|session| session.workspace.path())
            .unwrap_or(&project.path)
            .to_path_buf();
        let branch_enabled =
            !session.is_some_and(|session| session.is_busy()) && !self.branch_operation_pending;
        let picks_base = worktrees::workspace_picks_base(&workspace, session);
        let snapshot = self.branch_snapshot_for_workspace(&workspace_path, cx)?;
        let selected_branch = workspace_selected_branch(&snapshot, &workspace, picks_base);
        // A detached HEAD reads as a bare SHA; name the base it sits on.
        let branch_label = if snapshot.current.is_none() {
            let base = match &workspace {
                SessionWorkspace::NewWorktree { base_branch }
                | SessionWorkspace::Worktree { base_branch, .. } => base_branch
                    .clone()
                    .or_else(|| snapshot.default_branch.clone()),
                SessionWorkspace::Local => snapshot.default_branch.clone(),
            };
            match base {
                Some(base) if base != selected_branch => {
                    format!("{selected_branch} ({base})")
                }
                _ => selected_branch.clone(),
            }
        } else {
            selected_branch.clone()
        };

        let weak = cx.entity().downgrade();
        let search = self.branch_search.clone();
        let create_input = self.branch_create_input.clone();
        let search_focus = search.read(cx).focus_handle(cx);
        let handle = {
            let toggle_weak = weak.clone();
            let reset_search = search.clone();
            let reset_create = create_input.clone();
            let picker_focus = search_focus.clone();
            self.menu_handle_with(BRANCH_PICKER_MENU_ID, cx, move |open, window, cx| {
                let _ = toggle_weak.update(cx, |this, cx| {
                    if open {
                        // The menu shares its search field with the ⌘⌥⇧N
                        // modal — one surface owns it at a time.
                        if this.keyboard_options_is_open() {
                            this.dismiss_keyboard_options(false, window, cx);
                        }
                        this.branch_picker_mode = BranchPickerMode::Browse;
                        this.branch_picker_highlight = None;
                        let project_name = {
                            let (_, project_id) = this.workspace_subject();
                            project_id
                                .and_then(|project_id| {
                                    this.state
                                        .projects
                                        .iter()
                                        .find(|project| project.id == project_id)
                                })
                                .map(Project::display_name)
                                .unwrap_or_else(|| tr!("project.project_lower"))
                        };
                        reset_search.update(cx, |input, cx| {
                            input.set_placeholder(
                                tr!("branches.search_project", project = project_name),
                                cx,
                            );
                            input.clear(cx);
                        });
                        reset_create.update(cx, |input, cx| input.clear(cx));
                        if let Some(path) = this.workspace_subject_path() {
                            this.refresh_workspace_branch_snapshot(&path, cx);
                        }
                    } else {
                        this.branch_picker_mode = BranchPickerMode::Browse;
                        let focus = this.composer_focus(cx);
                        window.focus(&focus, cx);
                    }
                    cx.notify();
                });
                if open {
                    let picker_focus = picker_focus.clone();
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| window.focus(&picker_focus, cx));
                    });
                }
            })
        };

        let trigger = MenuChip::new("workspace-branch")
            .icon("icons/git-branch.svg", theme.text_tertiary)
            .label(if self.branch_operation_pending {
                tr!("branches.switching")
            } else {
                branch_label.clone()
            })
            .caret(false)
            .disabled(!branch_enabled)
            .selected(branch_enabled && handle.is_open())
            .max_w(px(210.0))
            .when(branch_enabled, |chip| {
                chip.tooltip(tr!("branches.choose"))
                    .shortcut_action(&ToggleBranchPicker)
            });
        if !branch_enabled {
            return Some(trigger.into_any_element());
        }

        let normalized_query = self
            .branch_search
            .read(cx)
            .content()
            .trim()
            .to_ascii_lowercase();
        let visible_branches = Rc::new(
            if handle.is_open() && self.branch_picker_mode == BranchPickerMode::Browse {
                let now_unix_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs())
                    .unwrap_or(0);
                visible_branch_entries(
                    &snapshot.branches,
                    &selected_branch,
                    &normalized_query,
                    now_unix_secs,
                )
            } else {
                Vec::new()
            },
        );
        let allow_create = !picks_base;
        let actions = Rc::new(
            visible_branches
                .iter()
                .filter(|branch| picks_base || !branch.checked_out_elsewhere)
                .map(|branch| BranchPickerAction::Checkout(branch.name.clone()))
                .chain(allow_create.then_some(BranchPickerAction::Create))
                .collect::<Vec<_>>(),
        );
        let highlight = self
            .branch_picker_highlight
            .filter(|index| *index < actions.len());
        let mode = self.branch_picker_mode;
        if handle.is_open() && mode == BranchPickerMode::Browse {
            self.sync_branch_picker_rows(&visible_branches);
        }
        let branch_list = self.branch_picker_list_state.clone();

        Some(popover(
            trigger,
            &handle,
            MenuAlign::AboveLeft,
            move |popover, _window, _cx| {
                let popover = popover.clone();
                let next_actions = actions.clone();
                let previous_actions = actions.clone();
                let confirm_actions = actions.clone();
                let dismiss_weak = weak.clone();
                let next_weak = weak.clone();
                let previous_weak = weak.clone();
                let confirm_weak = weak.clone();
                let confirm_popover = popover.clone();

                let body = if mode == BranchPickerMode::Create {
                    div()
                        .w_full()
                        .p(px(14.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(sp(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(icon("icons/plus.svg", 14.0, theme.text_secondary))
                                .child(tr!("branches.create_and_checkout")),
                        )
                        .child(
                            div()
                                .mt(px(12.0))
                                .h(px(36.0))
                                .px(px(10.0))
                                .rounded(px(11.0))
                                .border(hairline())
                                .border_color(theme.border_strong)
                                .bg(theme.surface)
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(create_input.clone())),
                        )
                        .child(
                            div()
                                .mt(px(9.0))
                                .text_size(sp(12.5))
                                .text_color(theme.text_tertiary)
                                .child(tr!("branches.create_hint")),
                        )
                        .into_any_element()
                } else {
                    let rows = if visible_branches.is_empty() {
                        div()
                            .id("branch-picker-list-empty")
                            .h(px(64.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(sp(12.5))
                            .text_color(theme.text_ghost)
                            .child(tr!("branches.none_found"))
                            .into_any_element()
                    } else {
                        let list_branches = visible_branches.clone();
                        let list_actions = actions.clone();
                        let list_selected_branch = selected_branch.clone();
                        let list_weak = weak.clone();
                        let list_popover = popover.clone();
                        let height = (visible_branches.len() as f32 * PICKER_ROW_HEIGHT).min(260.0);
                        div()
                            .id("branch-picker-list")
                            .w_full()
                            .h(px(height))
                            .flex_none()
                            .px(px(4.0))
                            .child(
                                list(branch_list.clone(), move |index, _window, _cx| {
                                    let Some(branch) = list_branches.get(index) else {
                                        return div().into_any_element();
                                    };
                                    let selected = branch.name == list_selected_branch;
                                    let disabled = branch.checked_out_elsewhere && !picks_base;
                                    let highlighted = highlight
                                        .and_then(|index| list_actions.get(index))
                                        .is_some_and(|action| {
                                            matches!(
                                                action,
                                                BranchPickerAction::Checkout(name)
                                                    if name == &branch.name
                                            )
                                        });
                                    let color = if disabled {
                                        theme.text_ghost
                                    } else {
                                        theme.text
                                    };
                                    let row = div()
                                        .id(SharedString::from(format!(
                                            "branch-row-{}",
                                            branch.name
                                        )))
                                        .w_full()
                                        .h(px(PICKER_ROW_HEIGHT))
                                        .px(px(8.0))
                                        .rounded(px(8.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .cursor_default()
                                        .when(highlighted, |element| {
                                            element.bg(theme.overlay_strong)
                                        })
                                        .when(!disabled, |element| {
                                            element
                                                .hover(|element| element.bg(theme.overlay))
                                                .active(|element| element.opacity(0.85))
                                        })
                                        .child(icon("icons/git-branch.svg", 12.0, color))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .truncate()
                                                .text_size(sp(12.5))
                                                .line_height(sp(15.0))
                                                .text_color(color)
                                                .child(SharedString::from(branch.name.clone())),
                                        )
                                        .when(selected, |element| {
                                            element.child(icon(
                                                "icons/check.svg",
                                                11.0,
                                                theme.text_secondary,
                                            ))
                                        });
                                    if disabled {
                                        row.into_any_element()
                                    } else {
                                        let branch_name = branch.name.clone();
                                        let select_weak = list_weak.clone();
                                        let select_popover = list_popover.clone();
                                        row.on_click(move |_, window, cx| {
                                            let should_close = select_weak
                                                .update(cx, |this, cx| {
                                                    this.choose_workspace_branch(
                                                        branch_name.clone(),
                                                        cx,
                                                    )
                                                })
                                                .unwrap_or(false);
                                            if should_close {
                                                select_popover.close(window, cx);
                                                window.refresh();
                                            }
                                        })
                                        .into_any_element()
                                    }
                                })
                                .size_full(),
                            )
                            .into_any_element()
                    };

                    let create_row = allow_create.then(|| {
                        let create_weak = weak.clone();
                        div()
                            .id("create-workspace-branch")
                            .mx(px(4.0))
                            .h(px(PICKER_ROW_HEIGHT))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .cursor_default()
                            .when(
                                highlight.and_then(|index| actions.get(index))
                                    == Some(&BranchPickerAction::Create),
                                |element| element.bg(theme.overlay_strong),
                            )
                            .hover(|element| element.bg(theme.overlay))
                            .active(|element| element.opacity(0.85))
                            .child(icon("icons/plus.svg", 12.0, theme.text_secondary))
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .line_height(sp(15.0))
                                    .text_color(theme.text)
                                    .child(tr!("branches.create_and_checkout_ellipsis")),
                            )
                            .on_click(move |_, window, cx| {
                                let _ = create_weak.update(cx, |this, cx| {
                                    this.begin_branch_creation(window, cx);
                                });
                            })
                    });

                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(52.0))
                                .px(px(12.0))
                                .pt(px(10.0))
                                .pb(px(8.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(34.0))
                                        .px(px(10.0))
                                        .rounded(px(11.0))
                                        .bg(theme.surface)
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(icon("icons/search.svg", 15.0, theme.text_secondary))
                                        .child(div().flex_1().min_w_0().child(search.clone())),
                                ),
                        )
                        .child(
                            div()
                                .px(px(14.0))
                                .pt(px(3.0))
                                .pb(px(7.0))
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_tertiary)
                                .child(tr!("branches.title")),
                        )
                        .child(rows)
                        .when_some(create_row, |element, create_row| {
                            element
                                .child(
                                    div()
                                        .mx(px(6.0))
                                        .my(px(4.0))
                                        .h(hairline())
                                        .bg(theme.separator),
                                )
                                .child(create_row)
                                .child(div().h(px(4.0)))
                        })
                        .into_any_element()
                };

                div()
                    .w(px(360.0))
                    .max_h(px(390.0))
                    .rounded(px(16.0))
                    .overflow_hidden()
                    .border(hairline())
                    .border_color(theme.border_subtle)
                    .bg(theme.raised)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_action(move |_: &SelectNextEntry, _, cx| {
                        let _ = next_weak.update(cx, |this, cx| {
                            this.move_branch_picker_highlight("down", &next_actions, cx);
                        });
                    })
                    .on_action(move |_: &SelectPreviousEntry, _, cx| {
                        let _ = previous_weak.update(cx, |this, cx| {
                            this.move_branch_picker_highlight("up", &previous_actions, cx);
                        });
                    })
                    .on_action(move |_: &ConfirmEntry, window, cx| {
                        let should_close = confirm_weak
                            .update(cx, |this, cx| {
                                this.confirm_branch_picker_action(&confirm_actions, window, cx)
                            })
                            .unwrap_or(false);
                        if should_close {
                            confirm_popover.close(window, cx);
                            window.refresh();
                        }
                    })
                    // Escape backs the create form out to browsing. The rest
                    // of the peel is the fields' own clear-on-escape: a
                    // non-empty filter (or typed branch name) clears before
                    // this handler ever sees the keystroke, and an empty
                    // browse view propagates on to the menu's own dismiss.
                    .on_action(move |_: &DismissMenu, window, cx| {
                        let handled = dismiss_weak
                            .update(cx, |this, cx| {
                                if this.branch_picker_mode == BranchPickerMode::Create {
                                    this.cancel_branch_creation(window, cx);
                                    return true;
                                }
                                false
                            })
                            .unwrap_or(false);
                        if !handled {
                            cx.propagate();
                        }
                    })
                    .child(body)
                    .into_any_element()
            },
        ))
    }

    /// The branch label shared by the interactive workspace picker and the
    /// read-only footer shown for a side chat. A planned or detached worktree
    /// names its base alongside the raw checkout ref so the chip describes
    /// what the session will actually use.
    fn workspace_branch_label(
        &mut self,
        session: &AgentSession,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .filter(|project| !project.is_projectless())?;
        let workspace_path = session
            .workspace
            .path()
            .unwrap_or(&project.path)
            .to_path_buf();
        let snapshot = self.branch_snapshot_for_workspace(&workspace_path, cx)?;
        let picks_base = worktrees::workspace_picks_base(&session.workspace, Some(session));
        Some(format_workspace_branch_label(
            &snapshot,
            &session.workspace,
            picks_base,
        ))
    }

    /// The new-task sync strip under the centered greeting: how far the
    /// branch the task will start from trails (and leads) its upstream,
    /// plus the button that syncs it in a terminal tab. For a local
    /// workspace that's the checkout's HEAD; for a planned worktree it's
    /// the base the worktree will be cut from. Counts come from the local
    /// tracking ref, so they reflect the last fetch. Only drafts show it —
    /// a started task's checkout state is its agent's concern.
    pub(super) fn render_sync_notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.selected_session()?;
        if session.has_started() || session.is_busy() || self.is_remote_session(session.id) {
            return None;
        }
        self.selected_project()
            .filter(|project| !project.is_projectless())?;
        let workspace_path = self.workspace_path_for_session(session)?.to_path_buf();
        let workspace = session.workspace.clone();
        let snapshot = self.branch_snapshot_for_workspace(&workspace_path, cx)?;

        // A planned worktree runs from the base it is cut from — the picked
        // branch, else the repo default — never the checkout's HEAD. The
        // strip reports that base's divergence and names it, so the numbers
        // never describe a branch the task will not use.
        let planned_base = match &workspace {
            SessionWorkspace::NewWorktree { base_branch } => Some(
                base_branch
                    .clone()
                    .or_else(|| snapshot.default_branch.clone())?,
            ),
            _ => None,
        };
        let base_is_head =
            planned_base.is_some() && planned_base.as_deref() == snapshot.current.as_deref();
        let (label, upstream, ahead, behind, refreshing) = match (planned_base, base_is_head) {
            (Some(base), false) => {
                let (state, refreshing) = match self.base_push_state_for(&workspace_path, &base, cx)
                {
                    push_base::BasePushRead::Ready(state) => (state, false),
                    push_base::BasePushRead::Refreshing(state) => (state, true),
                    push_base::BasePushRead::Unknown => return None,
                };
                (
                    Some(base),
                    state.upstream?,
                    state.ahead.unwrap_or(0),
                    state.behind.unwrap_or(0),
                    refreshing,
                )
            }
            (planned_base, _) => {
                let upstream = snapshot.upstream?;
                // This arm never reaches `base_push_state_for`, whose read
                // is what kicks the TTL'd upstream refresh — refresh HEAD's
                // tracking ref on the same cadence so these counts are not
                // last-fetch stale either. A `remote/branch` name is the
                // only kind of upstream there is a remote for.
                if upstream.name.contains('/') {
                    if let Some(branch) = snapshot.current.clone() {
                        self.maybe_fetch_upstream(&workspace_path, &branch, cx);
                    }
                }
                // A `Loading` snapshot means the counts came from the
                // last-landed fallback while a re-read runs; an in-flight
                // upstream fetch is mid-refresh for the same reason.
                let refreshing = self.branch_snapshots.is_loading(&workspace_path)
                    || snapshot.current.as_deref().is_some_and(|branch| {
                        self.upstream_fetch_in_flight(&workspace_path, branch)
                    });
                (
                    planned_base,
                    upstream.name,
                    upstream.ahead,
                    upstream.behind,
                    refreshing,
                )
            }
        };
        if ahead == 0 && behind == 0 {
            return None;
        }
        let theme = Theme::current(cx);
        if refreshing {
            // A re-check is in flight over a drawn divergence — keep the
            // strip mounted as a spinner so it reads "refreshing" instead
            // of flashing out and back.
            return Some(
                div()
                    .h(px(26.0))
                    .mt(px(12.0))
                    .max_w_full()
                    .pl(px(10.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(motion::spin(icon(
                        "icons/loader-circle.svg",
                        12.0,
                        theme.text_tertiary,
                    )))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(theme.text_tertiary)
                            .child(tr!("sync.refreshing")),
                    )
                    .into_any_element(),
            );
        }
        // `-c core.editor/sequence.editor` rather than an env prefix: the
        // script is sourced by the user's shell, and `VAR=x cmd` is not
        // portable to PowerShell, cmd, nushell, or older fish.
        let pull_script = if self.state.sync_with_merge {
            "git -c core.editor=true -c sequence.editor=true pull --no-rebase"
        } else {
            "git -c core.editor=true -c sequence.editor=true pull --rebase"
        };
        let strip_icon = if behind > 0 {
            "icons/download.svg"
        } else {
            "icons/cloud-upload.svg"
        };
        // `git pull`/`git push` only move the checkout's own HEAD, so a base
        // checked out nowhere names its ref explicitly: a fetch refspec
        // fast-forwards it (a non-ff refusal stays on screen), a push
        // refspec spells it out. A diverged base has no one-shot fix outside
        // a checkout — same for an upstream that isn't a remote — and the
        // strip stays informational there.
        let action: Option<(String, String, &'static str, CustomCommandIcon)> =
            if label.is_none() || base_is_head {
                Some(if behind > 0 {
                    (
                        pull_script.to_owned(),
                        tr!("sync.pull"),
                        "icons/rotate-cw.svg",
                        CustomCommandIcon::Refresh,
                    )
                } else {
                    (
                        "git push".to_owned(),
                        tr!("sync.push"),
                        "icons/cloud-upload.svg",
                        CustomCommandIcon::CloudUpload,
                    )
                })
            } else {
                match (
                    label.as_deref(),
                    upstream.split_once('/'),
                    behind > 0,
                    ahead > 0,
                ) {
                    (Some(base), Some((remote, remote_branch)), true, false) => Some((
                        format!("git fetch {remote} {remote_branch}:{base}"),
                        tr!("sync.pull"),
                        "icons/rotate-cw.svg",
                        CustomCommandIcon::Refresh,
                    )),
                    (Some(base), Some((remote, remote_branch)), false, true) => Some((
                        format!("git push {remote} {base}:{remote_branch}"),
                        tr!("sync.push"),
                        "icons/cloud-upload.svg",
                        CustomCommandIcon::CloudUpload,
                    )),
                    _ => None,
                }
            };
        let mut summary = String::new();
        if behind == 1 {
            summary = tr!("sync.behind_one", upstream = upstream.clone());
        } else if behind > 1 {
            summary = tr!(
                "sync.behind_many",
                count = behind,
                upstream = upstream.clone()
            );
        }
        if ahead > 0 {
            let ahead_text = if ahead == 1 {
                tr!("sync.ahead_one")
            } else {
                tr!("sync.ahead_many", count = ahead)
            };
            summary = if summary.is_empty() {
                ahead_text
            } else {
                format!("{summary} · {ahead_text}")
            };
        }
        let summary = match &label {
            Some(base) => tr!("sync.on_base", base = base.clone(), summary = summary),
            None => summary,
        };
        let focus = self.transcript_control_focus("workspace-sync", cx);
        Some(
            div()
                .h(px(26.0))
                .mt(px(12.0))
                .max_w_full()
                .pl(px(10.0))
                .pr(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(icon(strip_icon, 12.0, theme.text_tertiary))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme.text_tertiary)
                        .child(summary),
                )
                .when_some(
                    action,
                    |element, (script, action, action_icon, command_icon)| {
                        element.child(
                            div()
                                .id("sync-changes")
                                .h(px(20.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .cursor_default()
                                .track_focus(&focus)
                                .tab_index(0)
                                .focus_visible(|style| style.bg(theme.focus_highlight()))
                                .bg(theme.overlay)
                                .hover(|element| element.bg(theme.overlay_strong))
                                .active(|element| element.opacity(0.8))
                                .child(icon(action_icon, 11.0, theme.text_secondary))
                                .child(action.clone())
                                .tooltip(Tooltip::text(tr!(
                                    "sync.command_hint",
                                    command = script.clone()
                                )))
                                .on_click(cx.listener({
                                    let action = action.clone();
                                    let script = script.clone();
                                    move |this, _, _, cx| {
                                        this.sync_workspace(
                                            script.clone(),
                                            action.clone(),
                                            command_icon,
                                            cx,
                                        );
                                    }
                                }))
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, _, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            this.sync_workspace(
                                                script.clone(),
                                                action.clone(),
                                                command_icon,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }
                                    },
                                )),
                        )
                    },
                )
                .into_any_element(),
        )
    }

    /// Run the strip's sync command in a fresh terminal tab — the rebase
    /// pull by default, the merge form when the setting says so, a push or
    /// base fast-forward when the subject only leads upstream. The tab
    /// closes itself on success; a conflict or other failure stays open
    /// with its output visible.
    fn sync_workspace(
        &mut self,
        script: String,
        name: String,
        icon: CustomCommandIcon,
        cx: &mut Context<Self>,
    ) {
        let mut command = CustomCommand::new(script);
        command.name = Some(name);
        command.icon = icon;
        command.close_on_success = true;
        // The strip is a Git action wearing a terminal run — journal the
        // semantic move, not the mechanism.
        self.run_custom_command_journaled(
            command,
            action_predictions::JournalAction::GitSyncBase,
            cx,
        );
    }

    pub(super) fn render_workspace_footer(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::current(cx);
        let (subject_session_id, subject_project_id) = self.workspace_subject();
        let (
            subject_configurable,
            subject_movable,
            subject_moving,
            subject_switchable,
            subject_started,
            subject_owner,
            subject_projectless,
            project_name,
            subject_project_path,
            subject_planning,
        ) = {
            let subject_session = subject_session_id.and_then(|session_id| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
            });
            let subject_project = subject_project_id.and_then(|project_id| {
                self.state
                    .projects
                    .iter()
                    .find(|project| project.id == project_id)
            });
            (
                subject_session.is_some_and(|session| !session.has_started() && !session.is_busy()),
                subject_session
                    .is_some_and(|session| self.can_move_session_to_worktree(session.id)),
                subject_session
                    .is_some_and(|session| self.worktree_move_pending.contains(&session.id)),
                subject_session.is_some_and(|session| self.can_switch_session_project(session.id)),
                subject_session.is_some_and(AgentSession::has_started),
                subject_session_id.map(|session_id| self.daemons.session_owner(session_id)),
                subject_project.is_some_and(Project::is_projectless),
                subject_project
                    .map(|project| self.composer_project_label(project))
                    .unwrap_or_else(|| tr!("project.choose_project")),
                subject_project
                    .filter(|project| !project.is_projectless())
                    .map(|project| project.path.clone()),
                subject_session.is_some_and(AgentSession::is_planning),
            )
        };
        let projectless_selected = subject_projectless;
        // A checkout the daemon's branch probe already proved holds no Git
        // repository cannot fork worktrees — Local is the only workspace the
        // picker could ever offer.
        let project_gitless = subject_project_path
            .as_deref()
            .is_some_and(|path| self.workspace_path_confirmed_non_git(path));
        // The overlay's untargeted composer has no draft session to inspect
        // yet — its new task is configurable by definition.
        let can_configure_workspace =
            subject_configurable || (self.big_picture.is_open() && subject_project_id.is_some());
        // The Projects page always stands in for a real project — "No
        // project" has no page to point at, so its picker omits the row.
        let on_projects_page = self.projects_page.is_some();
        let big_picture_open = self.big_picture.is_open();
        // A started task can't reconfigure its workspace, but a local one
        // can still move into a worktree carrying its state — and any
        // started task can move to another project outright.
        let can_move_to_worktree = subject_movable;
        let can_pick_worktree = can_configure_workspace || can_move_to_worktree;
        let can_pick_project = can_configure_workspace || subject_switchable;
        let moving_to_worktree = subject_moving;

        let project_handle = self.project_picker_handle("workspace-project", cx);
        let project_trigger = MenuChip::new("workspace-project")
            .icon(
                if subject_project_id.is_some_and(|id| self.is_remote_project(id)) {
                    "icons/server.svg"
                } else {
                    "icons/folder.svg"
                },
                theme.text_tertiary,
            )
            .label(project_name)
            .caret(false)
            .disabled(!can_pick_project)
            .selected(can_pick_project && project_handle.is_open())
            .max_w(px(190.0))
            .when(can_pick_project, |chip| {
                chip.tooltip(tr!("project.choose"))
                    .shortcut_action(&SwitchProjectForward)
            });
        let project_selector = if can_pick_project {
            let projects = if project_handle.is_open() {
                self.state
                    .projects
                    .iter()
                    .filter(|project| !project.is_projectless())
                    .filter(|project| {
                        !subject_started
                            || Some(self.daemons.project_owner(project.id)) == subject_owner
                    })
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            let show_no_project = !on_projects_page && (!subject_started || big_picture_open);
            self.render_task_project_picker(
                project_trigger,
                &project_handle,
                MenuAlign::AboveLeft,
                ProjectPickerVariant::TaskProject,
                projects,
                subject_project_id,
                show_no_project,
                cx,
            )
        } else {
            project_trigger.into_any_element()
        };

        let workspace = self.workspace_subject_workspace().unwrap_or_default();
        let workspace_label = match &workspace {
            SessionWorkspace::Local => SharedString::from(tr!("workspace.local")),
            SessionWorkspace::NewWorktree { .. } => {
                SharedString::from(tr!("workspace.new_worktree"))
            }
            SessionWorkspace::Worktree { name, .. } => SharedString::from(name.clone()),
        };
        let workspace_icon = if workspace.is_local() {
            "icons/local.svg"
        } else {
            "icons/fork.svg"
        };
        let workspace_accented = workspace.is_local() && self.state.local_workspace_accent;
        let worktree_name_input = self.worktree_name_input.clone();
        let worktree_handle = {
            let toggle_weak = cx.entity().downgrade();
            let name_input = worktree_name_input.clone();
            let input_focus = worktree_name_input.read(cx).focus_handle(cx);
            self.menu_handle_with("workspace-worktree", cx, move |open, window, cx| {
                let _ = toggle_weak.update(cx, |this, cx| {
                    if open {
                        this.worktree_picker_highlight = None;
                        this.worktree_picker_existing = false;
                        this.worktree_picker_generation =
                            this.worktree_picker_generation.wrapping_add(1);
                        name_input.update(cx, |input, cx| input.clear(cx));
                        // Base entries describe the project checkout, which
                        // may differ from the draft's materialized worktree.
                        let subject_project_path = {
                            let (_, project_id) = this.workspace_subject();
                            project_id.and_then(|project_id| {
                                this.state
                                    .projects
                                    .iter()
                                    .find(|project| project.id == project_id)
                                    .map(|project| project.path.clone())
                            })
                        };
                        if let Some(path) = subject_project_path {
                            this.branch_snapshots.invalidate(&path);
                            this.invalidate_workspace_remote_files(&path);
                        }
                    } else {
                        let focus = this.composer_focus(cx);
                        window.focus(&focus, cx);
                    }
                    cx.notify();
                });
                if open {
                    let input_focus = input_focus.clone();
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| window.focus(&input_focus, cx));
                    });
                }
            })
        };
        // A boss-managed session with no catalog project — the boss
        // chat's daemon-owned workspace or a projectless employee — has
        // no project, workspace, or branch to pick, so the pickers' slot
        // shows who the session is instead. A planning session always
        // runs in its boss's workspace, so its resolved Boss project still
        // makes the same swap to the boss's own identity. An employee
        // working in a project keeps the same chips as any task.
        let counsel = subject_session_id.and_then(|id| self.counsel_state_for_session(id));
        let managed = if let Some((_, state)) = counsel {
            state.identity.clone()
        } else {
            subject_session_id
                .and_then(|id| self.boss_session_identity(id))
                .filter(|_| subject_project_path.is_none() || subject_planning)
        }
        .map(|identity| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl(px(2.0))
                .child(self.boss_avatar(&identity, 16.0, cx))
                .child(SharedString::from(identity.name))
        })
        .or_else(|| {
            (subject_session_id.is_some() && subject_session_id == self.duo.session_id())
                .then(|| div().flex().items_center().child("Duo"))
        });
        let counsel = counsel.is_some();
        // With no workspace choice to make, the selector follows the branch
        // chip and drops out entirely. A bound worktree keeps it — "Local"
        // remains a way back to the checkout — and an open menu stays mounted
        // until its own dismissal runs.
        let hide_workspace_selector = counsel
            || managed.is_some()
            || self.boss_chat_key().is_some()
            || (projectless_selected || project_gitless)
                && !matches!(workspace, SessionWorkspace::Worktree { .. })
                && !worktree_handle.is_open();
        let creating_worktree = self.worktree_creation_pending;
        let worktree_trigger = MenuChip::new("workspace-worktree")
            .icon(
                workspace_icon,
                if workspace_accented {
                    theme.accent
                } else {
                    theme.text_tertiary
                },
            )
            .label(if creating_worktree {
                SharedString::from(tr!("workspace.creating"))
            } else if moving_to_worktree {
                SharedString::from(tr!("workspace.moving"))
            } else {
                workspace_label
            })
            .caret(false)
            .disabled(!can_pick_worktree || creating_worktree || moving_to_worktree)
            .selected(can_pick_worktree && !creating_worktree && worktree_handle.is_open())
            .when(workspace_accented, |chip| chip.label_color(theme.accent))
            .max_w(px(180.0))
            .when(can_pick_worktree, |chip| {
                chip.tooltip(tr!("menu.toggle_workspace"))
                    .shortcut_action(&ToggleWorkspace)
            });
        let worktree_selector = if can_pick_worktree {
            // The base entries describe the project's ordinary checkout, so
            // the snapshot is read for the project path even when the draft
            // is already bound to a worktree. Only the create rows consume
            // it, so a started session — which can only move — skips the
            // fetch.
            let project_path = subject_project_path.clone();
            let project_snapshot = if worktree_handle.is_open() && can_configure_workspace {
                project_path.and_then(|path| self.branch_snapshot_for_workspace(&path, cx))
            } else {
                None
            };
            let mut actions = vec![];
            if let SessionWorkspace::Worktree { name, .. } = &workspace {
                actions.push(worktrees::WorktreePickerAction::Current { name: name.clone() });
            }
            actions.push(worktrees::WorktreePickerAction::Local);
            if can_configure_workspace && !projectless_selected && !project_gitless {
                actions.push(worktrees::WorktreePickerAction::BrowseExisting);
            }
            if can_move_to_worktree {
                actions.push(worktrees::WorktreePickerAction::Move);
            }
            if !projectless_selected && can_configure_workspace && !project_gitless {
                let current_ref = project_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.current.clone())
                    .or_else(|| {
                        project_snapshot
                            .as_ref()
                            .and_then(|snapshot| snapshot.detached_head.clone())
                    })
                    .unwrap_or_else(|| "HEAD".to_owned());
                let default_ref = project_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.default_branch.clone());
                actions.extend(worktrees::worktree_picker_create_actions(
                    &workspace,
                    &current_ref,
                    default_ref.as_deref(),
                ));
            }
            let actions = Rc::new(actions);
            let highlight = self
                .worktree_picker_highlight
                .filter(|index| *index < actions.len());
            let weak = cx.entity().downgrade();
            let existing_picker = self.existing_worktree_picker(cx);
            popover(
                worktree_trigger,
                &worktree_handle,
                MenuAlign::AboveLeft,
                move |popover, _window, _cx| {
                    let theme = Theme::current(_cx);
                    if let Some(picker) = &existing_picker {
                        return picker.render(popover, _cx);
                    }
                    let work_in_count = actions
                        .iter()
                        .take_while(|action| {
                            matches!(
                                action,
                                worktrees::WorktreePickerAction::Current { .. }
                                    | worktrees::WorktreePickerAction::Local
                                    | worktrees::WorktreePickerAction::BrowseExisting
                            )
                        })
                        .count();
                    let rows = |range: std::ops::Range<usize>| {
                        let start = range.start;
                        actions[range]
                            .iter()
                            .enumerate()
                            .map(move |(offset, action)| (start + offset, action))
                            .collect::<Vec<_>>()
                    };
                    let render_row =
                        |(index, action): (usize, &worktrees::WorktreePickerAction)| {
                            let (icon_path, label, selected) = match action {
                                worktrees::WorktreePickerAction::Current { name } => {
                                    ("icons/fork.svg", name.clone(), true)
                                }
                                worktrees::WorktreePickerAction::Local => (
                                    "icons/local.svg",
                                    tr!("workspace.local"),
                                    workspace.is_local(),
                                ),
                                worktrees::WorktreePickerAction::BrowseExisting => {
                                    ("icons/fork.svg", tr!("workspace.existing_worktree"), false)
                                }
                                worktrees::WorktreePickerAction::Existing { .. } => {
                                    unreachable!("existing rows use their own view")
                                }
                                worktrees::WorktreePickerAction::Move => {
                                    ("icons/fork.svg", tr!("workspace.move_to_worktree"), false)
                                }
                                worktrees::WorktreePickerAction::Create { base_ref } => {
                                    let label = match base_ref.as_deref() {
                                        Some(reference) => {
                                            tr!("workspace.from_ref", branch = reference)
                                        }
                                        None => tr!("workspace.from_default"),
                                    };
                                    ("icons/fork.svg", label, false)
                                }
                            };
                            let highlighted = highlight == Some(index);
                            let row = div()
                                .id(SharedString::from(format!("worktree-row-{index}")))
                                .w_full()
                                .h(px(PICKER_ROW_HEIGHT))
                                .px(px(8.0))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .cursor_default()
                                .when(highlighted, |element| element.bg(theme.overlay_strong))
                                .hover(|element| element.bg(theme.overlay))
                                .active(|element| element.opacity(0.85))
                                .child(icon(icon_path, 12.0, theme.text))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(sp(12.5))
                                        .line_height(sp(15.0))
                                        .text_color(theme.text)
                                        .child(SharedString::from(label)),
                                )
                                .when(
                                    matches!(
                                        action,
                                        worktrees::WorktreePickerAction::BrowseExisting
                                    ),
                                    |element| {
                                        element.child(icon(
                                            "icons/chevron-right.svg",
                                            11.0,
                                            theme.text_secondary,
                                        ))
                                    },
                                )
                                .when(selected, |element| {
                                    element.child(icon(
                                        "icons/check.svg",
                                        11.0,
                                        theme.text_secondary,
                                    ))
                                });
                            let action = action.clone();
                            let select_weak = weak.clone();
                            let select_popover = popover.clone();
                            row.on_click(move |_, window, cx| {
                                let should_close = select_weak
                                    .update(cx, |this, cx| {
                                        this.worktree_picker_highlight = Some(0);
                                        this.confirm_worktree_picker_action(
                                            &[action.clone()],
                                            window,
                                            cx,
                                        )
                                    })
                                    .unwrap_or(true);
                                if should_close {
                                    select_popover.close(window, cx);
                                    window.refresh();
                                }
                            })
                            .into_any_element()
                        };
                    let work_in_rows = rows(0..work_in_count)
                        .into_iter()
                        .map(&render_row)
                        .collect::<Vec<_>>();
                    let create_rows = rows(work_in_count..actions.len())
                        .into_iter()
                        .map(&render_row)
                        .collect::<Vec<_>>();
                    let next_actions = actions.clone();
                    let previous_actions = actions.clone();
                    let confirm_actions = actions.clone();
                    let next_weak = weak.clone();
                    let previous_weak = weak.clone();
                    let confirm_weak = weak.clone();
                    let confirm_popover = popover.clone();
                    div()
                        .w(px(320.0))
                        .rounded(px(16.0))
                        .overflow_hidden()
                        .border(hairline())
                        .border_color(theme.border_subtle)
                        .bg(theme.raised)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .on_action(move |_: &SelectNextEntry, _, cx| {
                            let _ = next_weak.update(cx, |this, cx| {
                                this.move_worktree_picker_highlight("down", &next_actions, cx);
                            });
                        })
                        .on_action(move |_: &SelectPreviousEntry, _, cx| {
                            let _ = previous_weak.update(cx, |this, cx| {
                                this.move_worktree_picker_highlight("up", &previous_actions, cx);
                            });
                        })
                        .on_action(move |_: &ConfirmEntry, window, cx| {
                            let should_close = confirm_weak
                                .update(cx, |this, cx| {
                                    this.confirm_worktree_picker_action(
                                        &confirm_actions,
                                        window,
                                        cx,
                                    )
                                })
                                .unwrap_or(false);
                            if should_close {
                                confirm_popover.close(window, cx);
                                window.refresh();
                            }
                        })
                        .child(
                            div()
                                .h(px(52.0))
                                .px(px(12.0))
                                .pt(px(10.0))
                                .pb(px(8.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(34.0))
                                        .px(px(10.0))
                                        .rounded(px(11.0))
                                        .bg(theme.surface)
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(icon("icons/fork.svg", 15.0, theme.text_secondary))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(worktree_name_input.clone()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(14.0))
                                .pt(px(3.0))
                                .pb(px(7.0))
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_tertiary)
                                .child(tr!("workspace.work_in")),
                        )
                        .child(div().px(px(4.0)).flex().flex_col().children(work_in_rows))
                        .when(!create_rows.is_empty(), |element| {
                            element
                                .child(
                                    div()
                                        .px(px(14.0))
                                        .pt(px(6.0))
                                        .pb(px(4.0))
                                        .text_size(sp(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_tertiary)
                                        .child(tr!("workspace.new_worktree")),
                                )
                                .child(
                                    div()
                                        .px(px(4.0))
                                        .pb(px(4.0))
                                        .flex()
                                        .flex_col()
                                        .children(create_rows),
                                )
                        })
                        .into_any_element()
                },
            )
        } else {
            worktree_trigger.into_any_element()
        };

        // The identity swap covers the branch too — the boss workspace's
        // branch is no more the session's to pick than its project.
        let branch_selector = if counsel || managed.is_some() {
            None
        } else {
            self.render_branch_selector(cx)
        };

        let usage_meter = self.render_usage_meter(cx);
        let briefing_controls = self.voice_briefing_playback_controls(&theme, cx);
        let boss_chat = self.boss_chat_key().is_some();
        let show_project = !counsel && managed.is_none() && !boss_chat;
        // A Boss identity alone repeats the header. Never reclaim space
        // from a selector, playback controls or the usage meter.
        if !show_project
            && (managed.is_none() || boss_chat)
            && hide_workspace_selector
            && branch_selector.is_none()
            && briefing_controls.is_none()
            && usage_meter.is_none()
        {
            return div().flex_none().h(px(18.));
        }
        div()
            .flex_none()
            .px(px(COMPOSER_GUTTER))
            .pb(px(8.0))
            .pt(px(4.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(COMPOSER_MAX_WIDTH))
                    .mx_auto()
                    .text_size(sp(12.5))
                    .line_height(sp(14.0))
                    .child(
                        div()
                            .h(px(28.0))
                            // The chip contributes 7px, lining its icon up with the
                            // composer's 10px padding plus the controls' 7px inset.
                            .pl(px(10.0))
                            .pr(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .tab_index(0)
                            .tab_group()
                            .tab_stop(false)
                            .when(show_project, |row| row.child(project_selector))
                            .when_some(managed, |row, chip| row.child(chip))
                            .when(!hide_workspace_selector, |row| row.child(worktree_selector))
                            .children(branch_selector)
                            .child(div().flex_1())
                            .children(briefing_controls)
                            .children(usage_meter),
                    ),
            )
    }

    /// The side chat shares its parent's workspace, so its footer is a
    /// read-only description rather than another set of workspace pickers.
    /// Keeping the session explicit is important: side chats are not the
    /// selected session, but their context meter still belongs to them.
    pub(super) fn render_side_chat_workspace_footer(
        &mut self,
        session_id: Uuid,
        expanded: bool,
        composer: Entity<ComposerInput>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::current(cx);
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            return div();
        };
        let project = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .cloned();
        let project_name = project
            .as_ref()
            .map(|project| self.composer_project_label(project))
            .unwrap_or_else(|| tr!("project.choose_project"));
        let project_chip = MenuChip::new(format!("side-chat-{session_id}-workspace-project"))
            .icon(
                if self.is_remote_project(session.project_id) {
                    "icons/server.svg"
                } else {
                    "icons/folder.svg"
                },
                theme.text_tertiary,
            )
            .label(project_name)
            .caret(false)
            .disabled(true)
            .max_w(px(190.0));

        let workspace = session.workspace.clone();
        let workspace_label = match &workspace {
            SessionWorkspace::Local => SharedString::from(tr!("workspace.local")),
            SessionWorkspace::NewWorktree { .. } => {
                SharedString::from(tr!("workspace.new_worktree"))
            }
            SessionWorkspace::Worktree { name, .. } => SharedString::from(name.clone()),
        };
        let workspace_icon = if workspace.is_local() {
            "icons/local.svg"
        } else {
            "icons/fork.svg"
        };
        let workspace_chip = MenuChip::new(format!("side-chat-{session_id}-workspace-worktree"))
            .icon(workspace_icon, theme.text_tertiary)
            .label(workspace_label)
            .caret(false)
            .disabled(true)
            .when(
                workspace.is_local() && self.state.local_workspace_accent,
                |chip| chip.label_color(theme.accent),
            )
            .max_w(px(180.0));

        let branch_label = self
            .workspace_branch_label(&session, cx)
            .unwrap_or_else(|| match &workspace {
                SessionWorkspace::NewWorktree { base_branch } => base_branch
                    .clone()
                    .unwrap_or_else(|| tr!("branches.detached_head")),
                SessionWorkspace::Worktree {
                    branch,
                    base_branch,
                    ..
                } => branch
                    .clone()
                    .or_else(|| base_branch.clone())
                    .unwrap_or_else(|| tr!("branches.detached_head")),
                SessionWorkspace::Local => tr!("branches.detached_head"),
            });
        let workspace_gitless = session
            .workspace
            .path()
            .or_else(|| project.as_ref().map(|project| project.path.as_path()))
            .is_some_and(|path| self.workspace_path_confirmed_non_git(path));
        let branch_chip = MenuChip::new(format!("side-chat-{session_id}-workspace-branch"))
            .icon("icons/git-branch.svg", theme.text_tertiary)
            .label(branch_label)
            .caret(false)
            .disabled(true)
            .max_w(px(210.0));
        let usage_meter = self.render_usage_meter_for(
            &session,
            format!("side-chat-{session_id}-usage-meter"),
            composer.read(cx).focus(),
            cx,
        );

        div()
            .flex_none()
            .px(px(if expanded { COMPOSER_GUTTER } else { 10.0 }))
            .pt(px(4.0))
            .pb(px(8.0))
            .text_size(sp(12.5))
            .line_height(sp(14.0))
            .child(
                div()
                    .when(expanded, |row| {
                        row.w_full().max_w(px(COMPOSER_MAX_WIDTH)).mx_auto()
                    })
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(project_chip)
                    .child(workspace_chip)
                    // A workspace that is not a Git repository has no branch
                    // to describe — the chip would otherwise read "Detached
                    // HEAD" as a fallback.
                    .when(!workspace_gitless, |row| row.child(branch_chip))
                    .child(div().flex_1())
                    .children(usage_meter),
            )
    }
}

fn workspace_selected_branch(
    snapshot: &BranchSnapshot,
    workspace: &SessionWorkspace,
    picks_base: bool,
) -> String {
    match workspace {
        SessionWorkspace::Local => snapshot.display_branch().map(str::to_owned),
        SessionWorkspace::NewWorktree { base_branch } => base_branch
            .clone()
            .or_else(|| snapshot.default_branch.clone())
            .or_else(|| snapshot.display_branch().map(str::to_owned)),
        SessionWorkspace::Worktree { base_branch, .. } if picks_base => snapshot
            .current
            .clone()
            .or_else(|| base_branch.clone())
            .or_else(|| snapshot.default_branch.clone())
            .or_else(|| snapshot.detached_head.clone()),
        SessionWorkspace::Worktree { branch, .. } => snapshot
            .current
            .clone()
            .or_else(|| branch.clone())
            .or_else(|| snapshot.detached_head.clone()),
    }
    .unwrap_or_else(|| tr!("branches.detached_head"))
}

fn format_workspace_branch_label(
    snapshot: &BranchSnapshot,
    workspace: &SessionWorkspace,
    picks_base: bool,
) -> String {
    let selected_branch = workspace_selected_branch(snapshot, workspace, picks_base);
    if snapshot.current.is_none() {
        let base = match workspace {
            SessionWorkspace::NewWorktree { base_branch }
            | SessionWorkspace::Worktree { base_branch, .. } => base_branch
                .clone()
                .or_else(|| snapshot.default_branch.clone()),
            SessionWorkspace::Local => snapshot.default_branch.clone(),
        };
        match base {
            Some(base) if base != selected_branch => format!("{selected_branch} ({base})"),
            _ => selected_branch,
        }
    } else {
        selected_branch
    }
}

/// Fit dominates recency: a branch only outranks a better match when its tip
/// commit is enough fresher to cover the match-quality gap.
const BRANCH_MATCH_WEIGHT: f64 = 0.7;
const BRANCH_RECENCY_WEIGHT: f64 = 0.3;
/// A branch's recency score halves every this-many seconds without a commit.
const BRANCH_RECENCY_HALF_LIFE_SECS: f64 = 30.0 * 24.0 * 60.0 * 60.0;

/// How well one query token fits a branch name, on a 0–1 scale. The filter
/// guarantees the token appears, so this only measures fit: prefix matches
/// approach 1.0 and the score decays the later the match lands in the name.
fn branch_token_match_score(lower_name: &str, token: &str) -> f64 {
    let Some(position) = lower_name.find(token) else {
        return 0.0;
    };
    1.0 - position as f64 / lower_name.len().max(1) as f64
}

/// The branch's recency on a 0–1 scale — exponential decay with a fixed
/// half-life, so scores stay comparable no matter how old the repo is.
fn branch_recency_score(last_commit_at: Option<u64>, now_unix_secs: u64) -> f64 {
    let Some(committed) = last_commit_at else {
        return 0.0;
    };
    let age = now_unix_secs.saturating_sub(committed) as f64;
    0.5_f64.powf(age / BRANCH_RECENCY_HALF_LIFE_SECS)
}

/// Branches matching the search, with an exact match first, then the
/// selected branch pinned, and every other row ranked by a blend of how
/// closely the name fits the query and how recently it was committed to.
/// With an empty query the blend reduces to recency order. Disabled
/// worktree-owned rows stay in the result; the UI needs to explain why Git
/// cannot switch to them.
pub(super) fn visible_branch_entries(
    branches: &[crate::git_branch::BranchEntry],
    selected_branch: &str,
    normalized_query: &str,
    now_unix_secs: u64,
) -> Vec<crate::git_branch::BranchEntry> {
    let normalized_query = normalized_query.to_ascii_lowercase();
    let tokens = normalized_query.split_whitespace().collect::<Vec<_>>();
    let mut visible = branches
        .iter()
        .filter(|branch| {
            tokens
                .iter()
                .all(|token| branch.name.to_ascii_lowercase().contains(token))
        })
        .cloned()
        .collect::<Vec<_>>();
    let rank = |branch: &crate::git_branch::BranchEntry| {
        let lower_name = branch.name.to_ascii_lowercase();
        let fit = if tokens.is_empty() {
            0.0
        } else {
            tokens
                .iter()
                .map(|token| branch_token_match_score(&lower_name, token))
                .sum::<f64>()
                / tokens.len() as f64
        };
        BRANCH_MATCH_WEIGHT * fit
            + BRANCH_RECENCY_WEIGHT * branch_recency_score(branch.last_commit_at, now_unix_secs)
    };
    visible.sort_by(|left, right| {
        let left_exact = left.name.eq_ignore_ascii_case(&normalized_query);
        let right_exact = right.name.eq_ignore_ascii_case(&normalized_query);
        let left_selected = left.name == selected_branch;
        let right_selected = right.name == selected_branch;
        right_exact
            .cmp(&left_exact)
            .then_with(|| right_selected.cmp(&left_selected))
            .then_with(|| rank(right).total_cmp(&rank(left)))
            .then_with(|| left.name.cmp(&right.name))
    });
    visible
}

/// Order the composer project picker's rows: starred projects pin to the
/// top as one group — no section, just their star — and each group ranks by
/// when a task was last created inside, the picker's definition of
/// "recently used", with never-used projects falling back to when they
/// were added. An unstarred current project still leads its tail like the
/// branch picker's selected row; a starred one just takes its recency
/// slot. Optional new-task usage scores precede recency within each tier.
/// Name breaks every tie.
pub(super) fn project_picker_order(
    projects: &mut [Project],
    sessions: &[AgentSession],
    subject_project_id: Option<Uuid>,
    usage_scores: Option<&HashMap<Uuid, f64>>,
) {
    let mut last_task_created = HashMap::with_capacity(projects.len());
    for session in sessions {
        let newest = last_task_created.entry(session.project_id).or_insert(0);
        *newest = (*newest).max(session.created_at);
    }
    projects.sort_by(|left, right| {
        let recency = |project: &Project| {
            last_task_created
                .get(&project.id)
                .copied()
                .unwrap_or(project.created_at)
        };
        right
            .starred
            .cmp(&left.starred)
            .then_with(|| {
                (!right.starred && Some(right.id) == subject_project_id)
                    .cmp(&(!left.starred && Some(left.id) == subject_project_id))
            })
            .then_with(|| {
                let score = |id| {
                    usage_scores
                        .and_then(|scores| scores.get(&id))
                        .copied()
                        .unwrap_or(0.0)
                };
                score(right.id).total_cmp(&score(left.id))
            })
            .then_with(|| recency(right).cmp(&recency(left)))
            .then_with(|| left.display_name().cmp(&right.display_name()))
    });
}

/// The mention a dropped file submits: relative to the project root when the
/// file is inside it, absolute otherwise, directories with a trailing slash —
/// the same form the `@` autocomplete inserts. Dropping the root itself keeps
/// the absolute path rather than producing an empty mention.
// Base64 keeps the authenticated JSON transport browser-compatible but adds
// one third of wire overhead. Stay comfortably below tungstenite's default
// message limit until uploads move to a streaming content endpoint.
const MAX_ATTACHMENT_BYTES: u64 = waku_client::attachments::MAX_ATTACHMENT_BYTES as u64;

/// Reads a client-local drop into an upload payload. This is the explicit
/// client/daemon boundary: none of these source paths are persisted or handed
/// to a provider.
fn attachment_upload_from_path(
    source: &Path,
) -> anyhow::Result<(
    String,
    waku_client::attachments::AttachmentUpload,
    Option<Vec<u8>>,
)> {
    let metadata = std::fs::symlink_metadata(source)
        .with_context(|| format!("could not read attachment {}", source.display()))?;
    if metadata.file_type().is_symlink() {
        anyhow::bail!(
            "symbolic-link attachments are not supported: {}",
            source.display()
        );
    }
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| anyhow::anyhow!("attachment has no file name: {}", source.display()))?
        .to_owned();
    if metadata.is_file() {
        if metadata.len() > MAX_ATTACHMENT_BYTES {
            anyhow::bail!("attachment is larger than 32 MB: {}", source.display());
        }
        let bytes = std::fs::read(source)
            .with_context(|| format!("could not read attachment {}", source.display()))?;
        let is_image = is_image_attachment_path(source);
        return Ok((
            name,
            waku_client::attachments::AttachmentUpload::File {
                data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            },
            is_image.then_some(bytes),
        ));
    }
    if !metadata.is_dir() {
        anyhow::bail!(
            "attachment is not a file or directory: {}",
            source.display()
        );
    }

    let mut pending = vec![source.to_path_buf()];
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).with_context(|| {
            format!(
                "could not read attachment directory {}",
                directory.display()
            )
        })? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                pending.push(path);
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            if entries.len() >= waku_client::attachments::MAX_ATTACHMENT_FILES {
                anyhow::bail!(
                    "attachment directory contains more than {} files",
                    waku_client::attachments::MAX_ATTACHMENT_FILES
                );
            }
            total_bytes = total_bytes.saturating_add(metadata.len());
            if total_bytes > MAX_ATTACHMENT_BYTES {
                anyhow::bail!("attachment directory is larger than 32 MB");
            }
            let relative_path = path
                .strip_prefix(source)
                .context("attachment entry escaped its source directory")?
                .to_path_buf();
            let bytes = std::fs::read(&path)
                .with_context(|| format!("could not read attachment {}", path.display()))?;
            entries.push(waku_client::attachments::AttachmentUploadEntry {
                relative_path,
                data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            });
        }
    }
    Ok((
        name,
        waku_client::attachments::AttachmentUpload::Directory { entries },
        None,
    ))
}

#[cfg(test)]
pub(super) fn dropped_file_mention(
    root: Option<&std::path::Path>,
    path: &std::path::Path,
    is_dir: bool,
) -> String {
    let mention = root
        .and_then(|root| path.strip_prefix(root).ok())
        .filter(|relative| !relative.as_os_str().is_empty())
        .unwrap_or(path)
        .display()
        .to_string();
    if is_dir && !mention.ends_with('/') {
        format!("{mention}/")
    } else {
        mention
    }
}

fn is_image_attachment_path(path: &Path) -> bool {
    waku_protocol::attachments::is_image_file_name(&path.to_string_lossy())
}

/// The snippet a "Pasted text" chip shows on hover: the paste's leading
/// characters, trimmed, with an ellipsis when there is more.
pub(super) fn pasted_text_preview(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let preview: String = chars.by_ref().take(PASTED_TEXT_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

/// The hover card both pasted-text surfaces share — the collapsed-block chip
/// and the stored `.txt` attachment. `.tooltip(..)` takes a view builder, so
/// the preview rides GPUI's usual hover timing and placement.
pub(super) fn pasted_text_tooltip(
    preview: SharedString,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        cx.new(|_| PastedTextPreview {
            preview: preview.clone(),
        })
        .into()
    }
}

/// `remap_inline_atoms`' core, kept pure for tests: the post-splice seat for
/// each owned marker, or `None` when the marker is gone. `markers` are the
/// atoms' recorded positions (pre-splice unless the splice itself seated
/// them — `insert_inline_marker` records the marker's post-splice offset);
/// `live` is the content's marker positions, sorted, after the splice;
/// `removed`/`inserted` describe the
/// splice in byte terms. Markers before `removed` keep their place, markers
/// after it shift, and markers inside it rebind to markers the inserted text
/// brought — a whole-content undo step carries them across — while the rest
/// lose their seat.
pub(super) fn remap_marker_seats(
    markers: &[usize],
    live: &[usize],
    removed: &Range<usize>,
    inserted: usize,
) -> Vec<Option<usize>> {
    let inserted_end = removed.start + inserted;
    let rebound = live
        .iter()
        .filter(|position| **position >= removed.start && **position < inserted_end)
        .count();
    let mut prefix = Vec::new();
    let mut seated = Vec::new();
    let mut dropped = Vec::new();
    let mut suffix = Vec::new();
    for (index, marker) in markers.iter().copied().enumerate() {
        if marker < removed.start {
            prefix.push(index);
        } else if marker < inserted_end && live.binary_search(&marker).is_ok() {
            seated.push(index);
        } else if marker >= removed.end {
            suffix.push(index);
        } else {
            dropped.push(index);
        }
    }
    let mut seats = vec![None; markers.len()];
    let mut positions = live.iter().copied();
    for index in prefix {
        seats[index] = positions.next();
    }
    // The next `rebound` positions are the markers the inserted text
    // brought: seated markers keep the one they already hold, dropped
    // markers rebind to what remains, and strays stay consumed so suffix
    // positions keep their alignment.
    let mut inserted_positions: Vec<usize> = positions.by_ref().take(rebound).collect();
    seated.sort_by_key(|index| markers[*index]);
    for index in seated {
        if let Some(position) = inserted_positions
            .iter()
            .position(|position| *position == markers[index])
        {
            inserted_positions.remove(position);
        }
        seats[index] = Some(markers[index]);
    }
    let mut inserted_positions = inserted_positions.into_iter();
    for index in dropped {
        seats[index] = inserted_positions.next();
    }
    for index in suffix {
        seats[index] = positions.next();
    }
    seats
}

/// The sessions that paint the planning compass — a session's
/// planning-ness is fixed at creation, so a set lookup is as true at
/// paint as it was when the row offered the glyph.
fn planning_session_ids(sessions: &[AgentSession]) -> HashSet<Uuid> {
    sessions
        .iter()
        .filter(|session| session.is_planning())
        .map(|session| session.id)
        .collect()
}

/// The painted labels one field shows for `atoms`, in marker order —
/// the shape every composer's `set_inline_atoms` wants. `planning`
/// names the sessions whose chips carry the compass instead of the
/// chat glyph; `avatars` swaps a session chip's icon for the managed
/// identity's seeded face while its raster is available.
fn inline_atom_paints(
    atoms: &[ComposerInlineAtom],
    planning: &HashSet<Uuid>,
    avatars: &HashMap<Uuid, Arc<gpui::RenderImage>>,
) -> Vec<crate::input::InlineAtom> {
    atoms
        .iter()
        .map(|atom| {
            let icon = match &atom.kind {
                ComposerAtomKind::SessionRef { session_id, .. }
                    if planning.contains(session_id) =>
                {
                    crate::input::ATOM_PLANNING_ICON
                }
                _ => atom.icon(),
            };
            let avatar = match &atom.kind {
                ComposerAtomKind::SessionRef { session_id, .. } => avatars.get(session_id).cloned(),
                _ => None,
            };
            crate::input::InlineAtom {
                label: SharedString::from(atom.label()),
                clipboard_atom: Some(atom.clipboard_atom()),
                copy_text: match &atom.kind {
                    ComposerAtomKind::PastedText(text) => {
                        Some(waku_protocol::model::pasted_text_blockquote(text).into())
                    }
                    _ => None,
                },
                icon: Some(icon),
                avatar,
                tooltip: match &atom.kind {
                    ComposerAtomKind::PastedText(text) => Some(Rc::new(pasted_text_tooltip(
                        pasted_text_preview(text).into(),
                    ))),
                    _ => None,
                },
            }
        })
        .collect()
}

/// The shared half of [`Waku::remap_inline_atoms`] and
/// [`Waku::remap_side_chat_atoms`]: after `splice`, re-seat each atom's
/// marker against `composer`'s content — see [`remap_marker_seats`] for the
/// seating rules — drop the atoms whose markers left the text, and push the
/// painted labels back into the field. Returns every input atom's new seat,
/// aligned with its pre-filter position, so a caller tracking one atom —
/// the open paste editor — can follow it.
fn remap_atoms_for_splice(
    composer: &Entity<ComposerInput>,
    atoms: &mut Vec<ComposerInlineAtom>,
    splice: &ComposerSplice,
    planning: &HashSet<Uuid>,
    avatars: &HashMap<Uuid, Arc<gpui::RenderImage>>,
    cx: &mut Context<Waku>,
) -> Vec<Option<usize>> {
    let positions: Vec<usize> = composer
        .read(cx)
        .content(cx)
        .match_indices(INLINE_ATOM_MARKER)
        .map(|(index, _)| index)
        .collect();
    let markers = atoms.iter().map(|atom| atom.marker).collect::<Vec<_>>();
    let seats = if splice.0.pasted_atoms.is_none() {
        remap_marker_seats(&markers, &positions, &splice.0.removed, splice.0.inserted)
    } else {
        // Replacement chips own the inserted markers. Never rebind deleted
        // atoms to them, even when the old and new offsets happen to match.
        markers
            .iter()
            .map(|marker| {
                if *marker < splice.0.removed.start {
                    Some(*marker)
                } else if *marker >= splice.0.removed.end {
                    Some(*marker - splice.0.removed.len() + splice.0.inserted)
                } else {
                    None
                }
            })
            .collect()
    };
    let mut live: Vec<ComposerInlineAtom> = std::mem::take(atoms)
        .into_iter()
        .zip(seats.iter())
        .filter_map(|(mut atom, seat)| {
            seat.map(|marker| {
                atom.marker = marker;
                atom
            })
        })
        .collect();
    live.extend(
        splice
            .0
            .pasted_atoms
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|(offset, atom)| {
                ComposerInlineAtom::from_clipboard(splice.0.removed.start + offset, atom)
            }),
    );
    live.sort_by_key(|atom| atom.marker);
    *atoms = live;
    let painted = inline_atom_paints(atoms, planning, avatars);
    composer.update(cx, |composer, cx| composer.set_inline_atoms(painted, cx));
    seats
}

/// Splice each [`INLINE_ATOM_MARKER`] in `content` back to its atom's
/// payload, in marker order — pasted text verbatim, a session atom's token.
/// The result is what the prompt would read had nothing folded. An
/// unclaimed marker (its atom is already gone) splices to nothing; an atom
/// without a marker folds onto the end, split off by a blank line the way
/// collapsed pastes used to join wholesale.
pub(super) fn splice_inline_atoms(content: &str, atoms: &[ComposerInlineAtom]) -> String {
    let mut body = String::with_capacity(content.len());
    let mut rest = content;
    let mut atoms = atoms.iter();
    let marker_len = INLINE_ATOM_MARKER.len_utf8();
    while let Some(index) = rest.find(INLINE_ATOM_MARKER) {
        body.push_str(&rest[..index]);
        if let Some(atom) = atoms.next() {
            body.push_str(&atom.payload());
        }
        rest = &rest[index + marker_len..];
    }
    body.push_str(rest);
    let mut body = body.trim().to_owned();
    for text in atoms
        .map(|atom| atom.payload())
        .filter(|text| !text.is_empty())
    {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&text);
    }
    body
}

/// Expand the composer's marker text for a draft while remembering where each
/// atom landed in the resulting plain text. Those ranges let a live draft
/// regain its chips after a project or workspace handoff.
pub(super) fn composer_draft_content(
    content: &str,
    atoms: &[ComposerInlineAtom],
) -> (String, Vec<crate::persistence::ComposerDraftInlineAtom>) {
    let mut body = String::with_capacity(content.len());
    let mut inline_atoms = Vec::new();
    let mut rest = content;
    let mut atoms = atoms.iter();
    let marker_len = INLINE_ATOM_MARKER.len_utf8();
    while let Some(index) = rest.find(INLINE_ATOM_MARKER) {
        body.push_str(&rest[..index]);
        if let Some(atom) = atoms.next() {
            let payload = atom.payload();
            if !payload.is_empty() {
                let offset = body.len();
                body.push_str(&payload);
                inline_atoms.push(draft_inline_atom(atom, offset, payload.len()));
            }
        }
        rest = &rest[index + marker_len..];
    }
    body.push_str(rest);

    let leading_trim = body.len() - body.trim_start().len();
    body = body.trim().to_owned();
    for atom in &mut inline_atoms {
        atom.offset = atom.offset.saturating_sub(leading_trim);
    }

    for atom in atoms {
        let payload = atom.payload();
        if payload.is_empty() {
            continue;
        }
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        let offset = body.len();
        body.push_str(&payload);
        inline_atoms.push(draft_inline_atom(atom, offset, payload.len()));
    }

    (body, inline_atoms)
}

fn draft_inline_atom(
    atom: &ComposerInlineAtom,
    offset: usize,
    length: usize,
) -> crate::persistence::ComposerDraftInlineAtom {
    use crate::persistence::{ComposerDraftInlineAtom, ComposerDraftInlineAtomKind};

    let kind = match &atom.kind {
        ComposerAtomKind::PastedText(text) => ComposerDraftInlineAtomKind::PastedText {
            text: text.clone(),
            paste_category: atom.paste_category.clone(),
        },
        ComposerAtomKind::SessionRef { session_id, title } => {
            ComposerDraftInlineAtomKind::SessionRef {
                session_id: *session_id,
                title: title.to_string(),
            }
        }
        ComposerAtomKind::Ref(reference) => ComposerDraftInlineAtomKind::Reference {
            kind: reference.kind,
            name: reference.name.to_string(),
            target: reference.target.to_string(),
        },
    };
    ComposerDraftInlineAtom {
        offset,
        length,
        revision: atom.revision,
        kind,
    }
}

/// Reinsert markers for ranges that still match the draft's text. A stale
/// range falls back to plain text, keeping edits safe if another path changed
/// the draft after the chip snapshot was taken.
pub(super) fn restore_inline_atoms(
    text: &str,
    atoms: &[crate::persistence::ComposerDraftInlineAtom],
) -> (String, Vec<ComposerInlineAtom>) {
    use crate::persistence::ComposerDraftInlineAtomKind;

    let mut ordered = atoms.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|atom| atom.offset);

    let mut content = String::with_capacity(text.len());
    let mut restored = Vec::new();
    let mut cursor = 0;
    for atom in ordered {
        let Some(end) = atom.offset.checked_add(atom.length) else {
            continue;
        };
        if atom.offset < cursor || atom.length == 0 {
            continue;
        }
        let Some(payload) = text.get(atom.offset..end) else {
            continue;
        };
        let (kind, paste_category) = match &atom.kind {
            ComposerDraftInlineAtomKind::PastedText {
                text: pasted_text,
                paste_category,
            } => {
                if payload != pasted_text.trim() {
                    continue;
                }
                (
                    ComposerAtomKind::PastedText(pasted_text.clone()),
                    paste_category.clone(),
                )
            }
            ComposerDraftInlineAtomKind::SessionRef { session_id, title } => {
                let expected = session_token(*session_id, title);
                if payload != expected {
                    continue;
                }
                (
                    ComposerAtomKind::SessionRef {
                        session_id: *session_id,
                        title: SharedString::from(title.clone()),
                    },
                    None,
                )
            }
            ComposerDraftInlineAtomKind::Reference { kind, name, target } => {
                let reference = ComposerRef {
                    kind: *kind,
                    name: SharedString::from(name.clone()),
                    target: SharedString::from(target.clone()),
                    // The row detail is pool-side chrome — a restored atom
                    // never lists again.
                    detail: SharedString::default(),
                };
                if payload != ref_token(&reference) {
                    continue;
                }
                (ComposerAtomKind::Ref(reference), None)
            }
        };

        content.push_str(&text[cursor..atom.offset]);
        let marker = content.len();
        content.push(INLINE_ATOM_MARKER);
        restored.push(ComposerInlineAtom {
            marker,
            kind,
            revision: atom.revision,
            paste_category,
        });
        cursor = end;
    }
    content.push_str(&text[cursor..]);
    (content, restored)
}

/// `content` minus its atom markers — the user's own typed words, for a
/// title or a restored draft where the atoms ride along separately.
pub(super) fn text_without_atom_markers(content: &str) -> String {
    content.replace(INLINE_ATOM_MARKER, "")
}

/// One piece of a queued row's preview — a wrapped text run or a
/// display-only chip for an annotation quote or a composer atom.
#[derive(Debug, PartialEq)]
pub(super) enum QueuedPreviewPart {
    Text(String),
    Chip {
        icon: Option<&'static str>,
        label: SharedString,
    },
}

/// A queued row's preview content: the message's visible text split into
/// plain runs and display-only chips. Annotation quote blocks lead the
/// display text, and the prompt's own "Annotation N" header — which a
/// queue entry still carries after a restart, unlike the parked
/// `queued_annotations` set — names each comment so a comment paragraph
/// never reads as typed text. Composer atoms — session references, pasted
/// text, named references — chip anywhere in the remaining text.
pub(super) fn queued_message_preview_parts(message: &QueuedMessage) -> Vec<QueuedPreviewPart> {
    let mut parts = Vec::new();
    let mut rest = message.visible_content();
    if let Some(comments) = queued_annotation_comments(&message.content)
        && let Some((labels, stripped)) = strip_queued_annotation_blocks(rest, &comments)
    {
        parts.extend(labels.into_iter().map(|label| QueuedPreviewPart::Chip {
            icon: Some("icons/compose.svg"),
            label: SharedString::from(label),
        }));
        rest = stripped;
    }
    push_queued_preview_text(rest, &mut parts);
    parts
}

/// The tail of [`annotation_prompt_prefix`] — its presence is what makes
/// "Annotation N:" headers trustworthy rather than typed text.
const QUEUED_ANNOTATION_TRAILER: &str =
    "When responding, refer to the annotations above by their label";

/// The comments a queued prompt's annotation header names, in block order.
/// `None` when the prefix deviates from [`annotation_prompt_prefix`]'s
/// grammar anywhere, so the row degrades to the flat text it shows for a
/// message without annotations.
fn queued_annotation_comments(content: &str) -> Option<Vec<String>> {
    let mut comments = Vec::new();
    let mut rest = content;
    let mut index = 1usize;
    while let Some(after_header) = rest.strip_prefix(format!("Annotation {index}:\n").as_str()) {
        rest = after_header;
        if !rest.starts_with("> ") {
            return None;
        }
        while let Some(line) = rest.strip_prefix("> ") {
            let end = line.find('\n').map(|i| i + 1).unwrap_or(line.len());
            rest = &line[end..];
        }
        rest = rest.strip_prefix("\nComment: ")?;
        // The comment and a history-sourced annotation's "Source:" line share
        // one paragraph block, ended by the blank line ahead of the next
        // header or the trailer.
        let end = rest.find("\n\n")?;
        let block = match rest[..end].rsplit_once("\nSource: ") {
            // Only a whole trailing line is provenance — a comment that
            // mentions "Source:" mid-text keeps its tail.
            Some((head, tail)) if !tail.contains('\n') => head,
            _ => &rest[..end],
        };
        comments.push(block.trim().to_owned());
        rest = &rest[end + 2..];
        index += 1;
    }
    (rest.starts_with(QUEUED_ANNOTATION_TRAILER) && !comments.is_empty()).then_some(comments)
}

/// Peel `visible`'s leading annotation blocks — each a `>`-quoted passage
/// plus an optional comment paragraph — into chip labels, returning them
/// with the remaining typed text. `None` on any deviation from
/// [`annotation_bubble_content`]'s shape: the row then shows the text
/// as-is rather than guessing where a quote ends.
fn strip_queued_annotation_blocks<'a>(
    visible: &'a str,
    comments: &[String],
) -> Option<(Vec<String>, &'a str)> {
    let mut labels = Vec::with_capacity(comments.len());
    let mut rest = visible;
    for comment in comments {
        if !rest.starts_with("> ") {
            return None;
        }
        let mut quote = "";
        while let Some(line) = rest.strip_prefix("> ") {
            let end = line.find('\n').map(|i| i + 1).unwrap_or(line.len());
            if quote.is_empty() {
                quote = line[..end].trim();
            }
            rest = &line[end..];
        }
        rest = rest.strip_prefix('\n')?;
        if !comment.is_empty() {
            rest = rest
                .strip_prefix(comment.as_str())
                .and_then(|rest| rest.strip_prefix("\n\n"))?;
        }
        let comment = comment.lines().next().map(str::trim).unwrap_or("");
        labels.push(if comment.is_empty() {
            quote.to_owned()
        } else {
            comment.to_owned()
        });
    }
    Some((labels, rest))
}

/// Split `text` into the preview's parts: plain runs stay text and each
/// composer atom's span becomes a chip carrying its unescaped label. A
/// malformed span degrades to label text, matching `atom_visible_text`.
fn push_queued_preview_text(text: &str, parts: &mut Vec<QueuedPreviewPart>) {
    use waku_protocol::model::{MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN};
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        push_queued_preview_segment(&rest[..start], parts);
        let after_open = &rest[start + OPEN.len_utf8()..];
        let Some(end) = after_open.find(END) else {
            push_queued_preview_segment(
                &waku_protocol::model::atom_visible_text(&rest[start..]),
                parts,
            );
            return;
        };
        let span = &rest[start..start + OPEN.len_utf8() + end + END.len_utf8()];
        parts.push(QueuedPreviewPart::Chip {
            icon: queued_atom_chip_icon(&after_open[..end]),
            label: SharedString::from(waku_protocol::model::atom_visible_text(span)),
        });
        rest = &after_open[end + END.len_utf8()..];
    }
    push_queued_preview_segment(rest, parts);
}

fn push_queued_preview_segment(text: &str, parts: &mut Vec<QueuedPreviewPart>) {
    if text.is_empty() {
        return;
    }
    if let Some(QueuedPreviewPart::Text(existing)) = parts.last_mut() {
        existing.push_str(text);
        return;
    }
    parts.push(QueuedPreviewPart::Text(text.to_owned()));
}

/// The chip glyph an atom span's invisible header names — a session id's
/// selector run picks the chat icon, a `REF` mark its kind's icon, and a
/// bare span the pasted-text icon. An unknown reference kind still chips,
/// just iconless.
fn queued_atom_chip_icon(inner: &str) -> Option<&'static str> {
    use waku_protocol::model::{AtomRefKind, MESSAGE_ATOM_REF as REF, decode_atom_session_id};
    if let Some(rest) = inner.strip_prefix(REF) {
        return rest
            .chars()
            .next()
            .and_then(AtomRefKind::from_mark)
            .map(crate::input::atom_ref_icon);
    }
    Some(if decode_atom_session_id(inner).0.is_some() {
        crate::input::ATOM_SESSION_ICON
    } else {
        crate::input::ATOM_PASTED_ICON
    })
}

/// A queued row's chip: the annotation or atom's icon and label in the
/// preview's own chrome — bordered and inert, so row clicks and key focus
/// still belong to the follow-up itself.
fn queued_preview_chip(
    id: SharedString,
    icon_path: Option<&'static str>,
    label: SharedString,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(18.0))
        .max_w(px(220.0))
        .mx(px(2.0))
        .pl(px(4.0))
        .pr(px(6.0))
        .rounded(px(6.0))
        .border(hairline())
        .border_color(theme.border_subtle)
        .bg(theme.inset)
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(sp(12.0))
        .text_color(theme.text_secondary)
        .children(icon_path.map(|path| icon(path, 10.0, theme.text_tertiary)))
        .child(div().min_w_0().truncate().child(label.clone()))
        .tooltip(Tooltip::text(label))
}

/// A queued row's preview body: one clamped text run until a chip appears,
/// then a wrapping flow of runs and chips under the same three-line
/// budget. Every item stands a line tall or a multiple of it, so the
/// overflow cut always lands on a line boundary.
fn queued_preview_body(message: &QueuedMessage, fallback: &str, theme: &Theme) -> Div {
    let parts = queued_message_preview_parts(message);
    if !parts
        .iter()
        .any(|part| matches!(part, QueuedPreviewPart::Chip { .. }))
    {
        return div()
            .flex_1()
            .min_w_0()
            .py(px(6.0))
            .line_height(sp(18.0))
            .line_clamp(3)
            .text_ellipsis()
            .text_size(sp(12.5))
            .text_color(theme.text)
            .child(SharedString::from(fallback.to_owned()));
    }
    div()
        .flex_1()
        .min_w_0()
        .py(px(6.0))
        .max_h(px(66.0))
        .overflow_hidden()
        .flex()
        .flex_wrap()
        .content_start()
        .items_center()
        .line_height(sp(18.0))
        .text_size(sp(12.5))
        .text_color(theme.text)
        .children(
            queued_preview_items(&parts)
                .into_iter()
                .enumerate()
                .map(|(index, item)| match item {
                    // Keep each word as its own flex item. A whole text run is
                    // measured as one item and can consume the row before a
                    // following chip gets a chance to flow beside it.
                    QueuedPreviewItem::Word(word) => div()
                        .flex_none()
                        .max_w_full()
                        .child(SharedString::from(word))
                        .into_any_element(),
                    // A source newline ends the row outright — a full-width
                    // item wraps the flow, and its zero height keeps the break
                    // from adding a blank row of its own.
                    QueuedPreviewItem::Break => div().w_full().h(px(0.0)).into_any_element(),
                    QueuedPreviewItem::Chip { icon, label } => queued_preview_chip(
                        SharedString::from(format!("queued-preview-chip-{}-{index}", message.id)),
                        icon,
                        label,
                        theme,
                    )
                    .into_any_element(),
                }),
        )
}

/// One laid-out item in a chip-bearing queued preview's flow: a word of
/// text, a chip, or a row break an explicit newline forces. Words never
/// contain a line break — each source newline is a full-width zero-height
/// item the wrap honors, so breaks stay flow-wide instead of hiding inside
/// a vertically centered child.
#[derive(Debug, PartialEq)]
pub(super) enum QueuedPreviewItem {
    Word(String),
    Chip {
        icon: Option<&'static str>,
        label: SharedString,
    },
    Break,
}

/// Flatten preview parts into flow items: chips pass through, text splits
/// into whitespace-bound words, and every line break becomes a
/// [`QueuedPreviewItem::Break`]. `\r\n` reads as one break; a lone `\r`
/// still ends the row. An empty line keeps a space word so the blank row
/// it stands for still measures a line tall.
pub(super) fn queued_preview_items(parts: &[QueuedPreviewPart]) -> Vec<QueuedPreviewItem> {
    let mut items = Vec::new();
    for part in parts {
        match part {
            QueuedPreviewPart::Chip { icon, label } => items.push(QueuedPreviewItem::Chip {
                icon: *icon,
                label: label.clone(),
            }),
            QueuedPreviewPart::Text(text) => {
                for (index, line) in text.replace("\r\n", "\n").split(['\n', '\r']).enumerate() {
                    if index > 0 {
                        items.push(QueuedPreviewItem::Break);
                    }
                    if line.is_empty() {
                        items.push(QueuedPreviewItem::Word(" ".to_owned()));
                        continue;
                    }
                    items.extend(
                        line.split_inclusive(char::is_whitespace)
                            .map(|word| QueuedPreviewItem::Word(word.to_owned())),
                    );
                }
            }
        }
    }
    items
}

/// `prompt` with each [`INLINE_ATOM_MARKER`] replaced by its transcript
/// atom span — `MESSAGE_ATOM_OPEN <session-id encoding> <label>
/// MESSAGE_ATOM_END` — so a sent bubble paints the chip instead of the
/// payload [`splice_inline_atoms`] produces. Like the splice, a marker
/// without an atom drops and an atom without a marker folds onto the end.
pub(super) fn atom_display_content(prompt: &str, atoms: &[ComposerInlineAtom]) -> String {
    let mut display = String::with_capacity(prompt.len());
    let mut rest = prompt;
    let mut atoms = atoms.iter();
    let marker_len = INLINE_ATOM_MARKER.len_utf8();
    while let Some(index) = rest.find(INLINE_ATOM_MARKER) {
        display.push_str(&rest[..index]);
        if let Some(atom) = atoms.next() {
            display.push_str(&atom_span(atom));
        }
        rest = &rest[index + marker_len..];
    }
    display.push_str(rest);
    let mut display = display.trim().to_owned();
    for span in atoms.map(atom_span) {
        if !display.is_empty() {
            display.push_str("\n\n");
        }
        display.push_str(&span);
    }
    display
}

/// One atom's transcript span: the open sentinel, a session reference's id
/// or a non-session reference's mark and kind nibble encoded invisibly, the
/// escaped chip label, and the close sentinel.
fn atom_span(atom: &ComposerInlineAtom) -> String {
    let mut span = String::new();
    span.push(waku_protocol::model::MESSAGE_ATOM_OPEN);
    match &atom.kind {
        ComposerAtomKind::SessionRef { session_id, .. } => {
            span.push_str(&waku_protocol::model::encode_atom_session_id(*session_id));
        }
        ComposerAtomKind::Ref(reference) => {
            span.push(waku_protocol::model::MESSAGE_ATOM_REF);
            span.push(reference.kind.mark());
        }
        ComposerAtomKind::PastedText(_) => {}
    }
    // A label can never legitimately carry the sentinels or the id
    // alphabet — scrub them so a stray one cannot truncate its own span.
    let label = atom
        .label()
        .chars()
        .filter(|ch| {
            *ch != waku_protocol::model::MESSAGE_ATOM_OPEN
                && *ch != waku_protocol::model::MESSAGE_ATOM_END
                && *ch != waku_protocol::model::MESSAGE_ATOM_REF
                && !('\u{FE00}'..='\u{FE0F}').contains(ch)
        })
        .collect::<String>();
    span.push_str(&waku_protocol::model::escape_atom_label(&label));
    span.push(waku_protocol::model::MESSAGE_ATOM_END);
    span
}

/// Splice each atom span in `display_content` back to its atom's payload —
/// the seed a message or queue edit starts from, where the atoms come back
/// as ordinary text. A span past the atom list keeps its label.
pub(super) fn atom_payload_content(
    display_content: &str,
    atoms: &[waku_protocol::model::MessageAtom],
) -> String {
    if !display_content.contains(waku_protocol::model::MESSAGE_ATOM_OPEN) {
        return display_content.to_owned();
    }
    let mut out = String::with_capacity(display_content.len());
    let mut rest = display_content;
    let mut atoms = atoms.iter();
    let open_len = waku_protocol::model::MESSAGE_ATOM_OPEN.len_utf8();
    let end_len = waku_protocol::model::MESSAGE_ATOM_END.len_utf8();
    while let Some(start) = rest.find(waku_protocol::model::MESSAGE_ATOM_OPEN) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open_len..];
        let Some(end) = after_open.find(waku_protocol::model::MESSAGE_ATOM_END) else {
            // An unterminated span is not markup — keep the rest verbatim.
            out.push_str(&rest[start..]);
            return out;
        };
        match atoms.next() {
            Some(atom) => out.push_str(&atom.payload),
            // A span without a recorded atom keeps its unescaped label.
            None => out.push_str(&waku_protocol::model::atom_visible_text(
                &rest[start..start + open_len + end + end_len],
            )),
        }
        rest = &after_open[end + end_len..];
    }
    out.push_str(rest);
    out
}

/// `display_content` with each atom span traded for an
/// [`INLINE_ATOM_MARKER`] seated where the span stood, plus the composer
/// atoms those spans described — the inverse of [`atom_display_content`]
/// for a draft that reopens with its chips rather than their spliced
/// payloads. A span whose atom cannot rebuild a chip splices its payload,
/// and one past the atom list keeps its label — the same fallbacks
/// [`atom_payload_content`] reaches.
pub(super) fn atom_marker_content(
    display_content: &str,
    atoms: &[waku_protocol::model::MessageAtom],
) -> (String, Vec<ComposerInlineAtom>) {
    use waku_protocol::model::{MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN};
    if !display_content.contains(OPEN) {
        return (display_content.to_owned(), Vec::new());
    }
    let mut content = String::with_capacity(display_content.len());
    let mut seated = Vec::new();
    let mut rest = display_content;
    let mut atoms = atoms.iter();
    let open_len = OPEN.len_utf8();
    let end_len = END.len_utf8();
    while let Some(start) = rest.find(OPEN) {
        content.push_str(&rest[..start]);
        let after_open = &rest[start + open_len..];
        let Some(end) = after_open.find(END) else {
            // An unterminated span is not markup — keep the rest verbatim.
            content.push_str(&rest[start..]);
            return (content, seated);
        };
        let text = match atoms.next() {
            Some(atom) => match queued_atom_chip(&after_open[..end], atom) {
                Some((kind, paste_category)) => {
                    let marker = content.len();
                    content.push(crate::input::INLINE_ATOM_MARKER);
                    seated.push(ComposerInlineAtom {
                        marker,
                        kind,
                        revision: Uuid::new_v4(),
                        paste_category,
                    });
                    rest = &after_open[end + end_len..];
                    continue;
                }
                // The payload still edits as text when its chip cannot be
                // rebuilt.
                None => atom.payload.clone(),
            },
            // A span without a recorded atom keeps its unescaped label.
            None => waku_protocol::model::atom_visible_text(
                &rest[start..start + open_len + end + end_len],
            ),
        };
        content.push_str(&text);
        rest = &after_open[end + end_len..];
    }
    content.push_str(rest);
    (content, seated)
}

/// Preserve sent chips when copying a whole message, with ordinary text for
/// applications that do not understand Goddard's clipboard metadata.
pub(super) fn message_clipboard_item(
    display: &str,
    atoms: &[waku_protocol::model::MessageAtom],
) -> gpui::ClipboardItem {
    let fallback = waku_protocol::model::message_copy_text(display, atoms);
    let (text, atoms) = atom_marker_content(display, atoms);
    waku_ui::clipboard::ChipContent {
        text,
        atoms: atoms
            .iter()
            .map(|atom| (atom.marker, atom.clipboard_atom()))
            .collect(),
    }
    .clipboard_item(fallback)
}

/// The composer atom a queued message's span restores: the span's own
/// header says what the chip was — a `REF` mark and kind nibble, a session
/// id's selector run, or nothing for a folded paste — and the paired
/// atom's payload holds the token or text it splices back. `None` when the
/// payload cannot regenerate its own token, leaving the splice to keep it
/// literal.
fn queued_atom_chip(
    span_inner: &str,
    atom: &waku_protocol::model::MessageAtom,
) -> Option<(ComposerAtomKind, Option<String>)> {
    use waku_protocol::model::{MESSAGE_ATOM_REF as REF, decode_atom_session_id};
    if let Some(inner) = span_inner.strip_prefix(REF) {
        let kind = waku_protocol::model::AtomRefKind::from_mark(inner.chars().next()?)?;
        let (tag, name, key, target) = parse_atom_token(&atom.payload)?;
        if tag != kind.tag() || key != kind.operand_key() {
            return None;
        }
        return Some((
            ComposerAtomKind::Ref(ComposerRef {
                kind,
                name: SharedString::from(name),
                target: SharedString::from(target),
                // The row detail is pool-side chrome; a restored atom never
                // lists again.
                detail: SharedString::default(),
            }),
            None,
        ));
    }
    if decode_atom_session_id(span_inner).0.is_some() {
        let (tag, name, key, target) = parse_atom_token(&atom.payload)?;
        if tag != "session" || key != "task_id" {
            return None;
        }
        return Some((
            ComposerAtomKind::SessionRef {
                session_id: Uuid::parse_str(target).ok()?,
                title: SharedString::from(name),
            },
            None,
        ));
    }
    Some((
        ComposerAtomKind::PastedText(atom.payload.clone()),
        pasted_atom_category(&atom.label),
    ))
}

/// Split a generated `[tag "name" (key: target)]` token back into parts —
/// the inverse of [`session_token`] and [`ref_token`]. The name is cut at
/// the last `" (` so an earlier quote inside it cannot truncate the
/// operand.
fn parse_atom_token(payload: &str) -> Option<(&str, &str, &str, &str)> {
    let inner = payload.strip_prefix('[')?.strip_suffix(")]")?;
    let (tag, rest) = inner.split_once(" \"")?;
    let (name, rest) = rest.rsplit_once("\" (")?;
    let (key, target) = rest.split_once(": ")?;
    Some((tag, name, key, target))
}

/// The category word a pasted atom's chip label opened with — a restored
/// atom keeps it so the chip reads as it did. The label's ` (N lines)`
/// tail is a count, not part of the name.
fn pasted_atom_category(label: &str) -> Option<String> {
    let category = label
        .rsplit_once(" (")
        .and_then(|(head, tail)| {
            tail.strip_suffix(')')
                .map(|count| count.trim_end_matches('s').ends_with(" line"))
                .and_then(|is_count| is_count.then_some(head))
        })
        .unwrap_or(label);
    (!category.is_empty()).then(|| category.to_owned())
}

/// The prompt a submission sends: the typed text plus one token per staged
/// attachment appended at the end the way T3 Code appends dropped files —
/// `@path` for files, a `session` reference carrying title and task id for
/// session chips. `None` means there is nothing to send.
pub(super) fn merged_submission(prompt: &str, attachments: &[MessageAttachment]) -> Option<String> {
    let mentions = attachments
        .iter()
        .map(|attachment| {
            session_attachment_token(attachment)
                .unwrap_or_else(|| format!("@{}", attachment.mention))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let prompt = prompt.trim();
    match (prompt.is_empty(), mentions.is_empty()) {
        (true, true) => None,
        (false, true) => Some(prompt.to_owned()),
        (true, false) => Some(mentions),
        (false, false) => Some(format!("{prompt} {mentions}")),
    }
}

/// Append the visible main-composer submission after Voice Pad's transcript,
/// preserving the composer serialization and presentation metadata.
pub(super) fn append_composer_to_voice_pad(
    mut voice: ComposerSubmission,
    composer: Option<ComposerSubmission>,
) -> ComposerSubmission {
    let Some(composer) = composer else {
        return voice;
    };

    let voice_text = voice.prompt.clone();
    let voice_display = voice.display_content.clone();
    let voice_human = voice.human_content.clone();
    voice.prompt = append_message_part(&voice.prompt, &composer.prompt);
    if let Some(display_content) = composer.display_content {
        voice.display_content = Some(append_message_part(
            voice_display.as_deref().unwrap_or(&voice_text),
            &display_content,
        ));
    }
    if let Some(human_content) = composer.human_content {
        voice.human_content = Some(append_message_part(
            voice_human.as_deref().unwrap_or(&voice_text),
            &human_content,
        ));
    }
    voice.attachments.extend(composer.attachments);
    voice.message_atoms.extend(composer.message_atoms);
    voice.atoms.extend(composer.atoms);
    voice.annotations.extend(composer.annotations);
    voice
}

fn append_message_part(prefix: &str, suffix: &str) -> String {
    match (prefix.trim_end().is_empty(), suffix.trim_start().is_empty()) {
        (true, true) => String::new(),
        (true, false) => suffix.trim_start().to_owned(),
        (false, true) => prefix.trim_end().to_owned(),
        (false, false) => format!("{}\n\n{}", prefix.trim_end(), suffix.trim_start()),
    }
}

fn composer_content_is_empty(
    text: &str,
    attachments_empty: bool,
    inline_atoms_empty: bool,
    annotations_empty: bool,
) -> bool {
    text.trim().is_empty() && attachments_empty && inline_atoms_empty && annotations_empty
}

#[cfg(test)]
mod composer_content_tests {
    use super::{composer_content_is_empty, paste_submit_parser};

    #[test]
    fn only_a_standalone_final_paste_marker_submits() {
        let parse = paste_submit_parser("bo");
        for marker in ["bo", "Bo.", "Bo"] {
            assert_eq!(parse(marker), Some(""));
            assert_eq!(
                parse(&format!("Review the changes.\n{marker}\r\n")),
                Some("Review the changes.")
            );
        }
        for text in ["", "combo", "review bo first", "review bo.", "review BO"] {
            assert_eq!(parse(text), None);
        }
    }

    #[test]
    fn comma_separated_paste_aliases_ignore_empty_entries_and_prefer_longer_matches() {
        let parse = paste_submit_parser(" now, , go! , send now, bow, ");
        assert_eq!(parse("Review this. Go!"), Some("Review this."));
        assert_eq!(parse("Review this. send now"), Some("Review this."));
        assert_eq!(parse("Review this. Send now."), Some("Review this."));
        assert_eq!(parse("Review this. Bow."), Some("Review this."));
        assert_eq!(parse("Review this. now"), Some("Review this."));
        assert_eq!(parse("Review this. Bo."), None);
        assert_eq!(parse("Review this."), None);
        assert_eq!(paste_submit_parser(" , , ")("Review this."), None);
    }

    #[test]
    fn suggestion_emptiness_includes_all_composer_content() {
        assert!(composer_content_is_empty(" \n ", true, true, true));
        assert!(!composer_content_is_empty("draft", true, true, true));
        assert!(!composer_content_is_empty("", false, true, true));
        assert!(!composer_content_is_empty("", true, false, true));
        assert!(!composer_content_is_empty("", true, true, false));
    }
}
