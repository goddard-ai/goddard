//! The composer's autocompletion popup: slash commands, `@` file mentions,
//! and `#` GitHub issue/pull-request references.
//!
//! The popup is a pure view over prefetched data. Command and file indexes are
//! discovered on the background executor into `QueryCache`s and mirrored into
//! plain fields the frame reads; the filter over them is memoized per
//! keystroke, so a caret blink re-renders the popup without re-fuzzy-matching
//! the workspace.
//!
//! Keys follow the model picker's split: the composer keeps real focus the
//! whole time and the popup's selection is only drawn. While the popup is
//! open the composer card declares the `ComposerAutocomplete` key context, and
//! `up`/`down`/`enter`/`tab`/`escape` reach it as actions that outrank the
//! field's own bindings; when it closes the context disappears and `enter`
//! submits again.

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use gpui::{
    Anchor, App, Bounds, Font, KeyBinding, Pixels, StyledText, TextRun, anchored, deferred,
};
use nucleo_matcher::Matcher;

use waku_client::boss::BossIdentity;
use waku_client::{DaemonKey, GitHubAvailability, GitHubRepoRef, WorkItemKind, WorkItemQueryState};
use waku_protocol::model::AtomRefKind;

use crate::composer_complete::{
    self, ComposerWorkItem, ComposerWorkItemState, FILE_INDEX_CAP, FileEntry, Scored, SlashCommand,
    Trigger, TriggerKind, highlight_byte_ranges,
};
use crate::ui::menu::{ConfirmEntry, DismissMenu, SelectNextEntry, SelectPreviousEntry};

use super::model_picker::next_picker_highlight;
use super::*;

/// Key context the composer card declares while the popup is open.
const AUTOCOMPLETE_CONTEXT: &str = "ComposerAutocomplete > TextInput";
const AUTOCOMPLETE_LOADING_CONTEXT: &str = "ComposerAutocompleteLoading > TextInput";

/// Bind the popup's keys. Must run after [`crate::input::init`]: `enter` and
/// the arrows tie with the field's own bindings at the `ComposerInput` depth,
/// and the tie goes to whichever was registered last.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", SelectNextEntry, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("up", SelectPreviousEntry, Some(AUTOCOMPLETE_CONTEXT)),
        // The field binds the emacs spelling of the arrows too; while the
        // popup owns them they must move the highlight, not the caret.
        KeyBinding::new("ctrl-n", SelectNextEntry, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("ctrl-p", SelectPreviousEntry, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("enter", ConfirmEntry, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("tab", ConfirmEntry, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("escape", DismissMenu, Some(AUTOCOMPLETE_CONTEXT)),
        KeyBinding::new("escape", DismissMenu, Some(AUTOCOMPLETE_LOADING_CONTEXT)),
    ]);
}

pub(super) enum AutocompleteRow {
    Command(Scored<SlashCommand>),
    /// A task mention under `@` — accepting splices an inline session atom.
    Session(Scored<ComposerSessionRef>),
    /// A project, persona, deliverable, memory bucket/file, or automation
    /// mention under `@` — accepting splices an inline reference atom.
    Ref(Scored<composer::ComposerRef>),
    File(Scored<FileEntry>),
    WorkItem(Scored<ComposerWorkItem>),
}

impl AutocompleteRow {
    fn mention_key(&self) -> Option<String> {
        match self {
            Self::File(row) => Some(format!("file:{}", row.item.path)),
            Self::Session(row) => Some(format!("session:{}", row.item.id)),
            Self::Ref(row) => Some(reference_usage_key(&row.item)),
            _ => None,
        }
    }
}

pub(super) fn rank_mentions_by_usage(rows: &mut [AutocompleteRow], uses: &HashMap<String, u64>) {
    // Stable sorting preserves the existing kind and match order on ties.
    rows.sort_by_cached_key(|row| row.mention_key().map(|key| usage_priority(uses, &key)));
}

fn reference_usage_key(reference: &composer::ComposerRef) -> String {
    format!("ref:{:?}:{}", reference.kind, reference.target)
}

fn usage_priority(uses: &HashMap<String, u64>, key: &str) -> std::cmp::Reverse<u64> {
    std::cmp::Reverse(uses.get(key).copied().unwrap_or(0))
}

/// What a session `@` row carries: the id the atom records, the title the
/// popup matches and the mention paints, the project for disambiguation,
/// and the row's glyph — the boss chat's seeded identity, or the planning
/// marker that swaps it for the compass.
#[derive(Clone)]
pub(super) struct ComposerSessionRef {
    pub id: Uuid,
    pub title: SharedString,
    pub project: SharedString,
    pub identity: Option<BossIdentity>,
    pub planning: bool,
}

/// Each non-file group has its own cap so later kinds remain reachable.
const SESSION_MENTION_CAP: usize = 8;

/// Each reference kind has a separate cap within the ordered mention list.
const REF_MENTION_CAP: usize = 8;

pub(super) fn rank_reference_mentions(
    projects: &[composer::ComposerRef],
    references: &[composer::ComposerRef],
    recent_project_targets: &[String],
    uses: &HashMap<String, u64>,
    query: &str,
    matcher: &mut Matcher,
) -> (
    Vec<Scored<composer::ComposerRef>>,
    Vec<Scored<composer::ComposerRef>>,
) {
    // Within equal usage counts, fuzzy score leads and recency breaks ties.
    let mut projects = projects.iter().collect::<Vec<_>>();
    projects.sort_by_cached_key(|item| {
        let recent_rank = recent_project_targets
            .iter()
            .position(|target| target == item.target.as_ref())
            .unwrap_or(usize::MAX);
        (
            recent_rank,
            item.name.to_lowercase(),
            item.target.to_string(),
        )
    });
    let project_names = projects
        .iter()
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>();
    let ranked = composer_complete::filter_mentions(
        &project_names,
        query,
        matcher,
        REF_MENTION_CAP,
        |index| usage_priority(uses, &reference_usage_key(projects[index])),
    )
    .into_iter()
    .map(|(index, positions)| Scored {
        item: (*projects[index]).clone(),
        positions,
    })
    .collect::<Vec<_>>();
    let mut other_ranked = Vec::new();
    for kind in [
        AtomRefKind::Persona,
        AtomRefKind::Deliverable,
        AtomRefKind::MemoryBucket,
        AtomRefKind::Automation,
    ] {
        let candidates = references
            .iter()
            .filter(|reference| reference.kind == kind)
            .collect::<Vec<_>>();
        let names = candidates
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>();
        other_ranked.extend(
            composer_complete::filter_mentions(&names, query, matcher, REF_MENTION_CAP, |index| {
                usage_priority(uses, &reference_usage_key(candidates[index]))
            })
            .into_iter()
            .map(|(index, positions)| Scored {
                item: (*candidates[index]).clone(),
                positions,
            }),
        );
    }
    (ranked, other_ranked)
}

/// Prefer frequent selections, then transcript mentions, before the file cap. Each
/// indexed path is visited once, so a mentioned file never produces a duplicate.
pub(super) fn rank_file_mentions(
    files: &[FileEntry],
    mentioned: &HashSet<String>,
    uses: &HashMap<String, u64>,
    query: &str,
    matcher: &mut Matcher,
) -> Vec<Scored<FileEntry>> {
    let paths = files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>();
    composer_complete::filter_mentions(
        &paths,
        query,
        matcher,
        composer_complete::FILTER_CAP,
        |index| {
            (
                usage_priority(uses, &format!("file:{}", files[index].path)),
                usize::from(!mentioned.contains(files[index].path.trim_end_matches('/'))),
            )
        },
    )
    .into_iter()
    .map(|(index, positions)| Scored {
        item: files[index].clone(),
        positions,
    })
    .collect()
}

#[derive(Clone, PartialEq, Eq)]
struct TranscriptMentionKey {
    session: Uuid,
    root: PathBuf,
    cursor: Option<waku_protocol::model::RuntimeEventCursor>,
    updated_at: u64,
    messages: usize,
    last_message: Option<(Uuid, usize)>,
    blocks: usize,
    last_activities: usize,
}

impl TranscriptMentionKey {
    fn new(session: &AgentSession, root: &Path) -> Self {
        Self {
            session: session.id,
            root: root.to_path_buf(),
            cursor: session.runtime_event_cursor,
            updated_at: session.updated_at,
            messages: session.messages.len(),
            last_message: session
                .messages
                .last()
                .map(|message| (message.id, message.content.len())),
            blocks: session.transcript_blocks.len(),
            last_activities: session
                .transcript_blocks
                .last()
                .map_or(0, |block| block.activities.len()),
        }
    }
}

/// Read the stable path from the exact project-reference token emitted by a chip.
pub(super) fn project_reference_target(payload: &str) -> Option<&str> {
    let token = payload.strip_prefix("[project \"")?.strip_suffix(")]")?;
    let (_, target) = token.rsplit_once("\" (path: ")?;
    (!target.is_empty()).then_some(target)
}

pub(super) fn recent_project_targets_in_messages(messages: &[Message]) -> Vec<String> {
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for message in messages
        .iter()
        .rev()
        .filter(|message| message.role == MessageRole::User)
    {
        for atom in message.atoms.iter().rev() {
            if let Some(target) = project_reference_target(&atom.payload)
                && seen.insert(target.to_owned())
            {
                targets.push(target.to_owned());
            }
        }
    }
    targets
}

pub(super) fn is_boss_reference_candidate(kind: AtomRefKind) -> bool {
    kind != AtomRefKind::MemoryFile
}

/// The `mentionable_sessions` pool minus the staged/target exclusions:
/// started, unarchived, not an employee or side chat, and in the composer's
/// own project when one is known — a cross-project reference is a sidebar
/// drag away, not worth the autocomplete noise. Shared with the fingerprint
/// so both watch the same pool.
pub(super) fn session_mention_candidate(
    session: &AgentSession,
    project: Option<Uuid>,
    is_employee: bool,
) -> bool {
    session.has_started()
        && session.archived_at.is_none()
        && !is_employee
        && !session.is_side_chat()
        && project.is_none_or(|project| session.project_id == project)
}

/// Keystroke pause before a `#` query goes to the daemon — each search is two
/// `gh` subprocesses, so typing waits for a settle the way the transcript
/// search does.
const WORK_ITEM_SEARCH_DEBOUNCE: Duration = Duration::from_millis(220);

/// One workspace's `#` mention state: the resolved repo, the newest landed
/// search, and every item ever seen (the `known` map feeds both the
/// provider-prompt expansion and the transcript's `#N` chips, which must keep
/// working after the query that found them is gone).
#[derive(Default)]
pub(super) struct WorkItemMentions {
    /// `None` until `ResolveGitHubRepo` answers; `Some((None, availability))`
    /// explains why `#` cannot be answered here.
    pub repo: Option<(Option<GitHubRepoRef>, GitHubAvailability)>,
    /// Merged issue/PR rows for `items_query`.
    pub items: Rc<Vec<ComposerWorkItem>>,
    pub items_query: String,
    /// Number → item for every landed row.
    pub known: HashMap<u64, ComposerWorkItem>,
    /// A remote search is in flight.
    pub loading: bool,
    /// The query the in-flight (or last) fetch was started for.
    pub requested_query: Option<String>,
    /// Bumped per fetch; replies from older generations drop.
    pub generation: u64,
}

/// Commands the popup offers that a side chat cannot run: `/side` cannot
/// nest, `/incognito` is draft-scoped, `/land` belongs to a task's own
/// workspace, and `/resume` answers a global picker, not a session.
pub(super) const SIDE_CHAT_HIDDEN_COMMANDS: &[&str] = &["side", "incognito", "land", "resume"];

/// The Waku-scope `/goal` entry injected into every composer command list
/// when the provider's own catalog doesn't claim the name.
fn waku_goal_command() -> SlashCommand {
    SlashCommand {
        name: "goal".to_owned(),
        description: tr!("goal.title"),
        scope: composer_complete::CommandScope::Waku,
        argument_hint: Some("<description>".to_owned()),
        template: None,
    }
}

/// Filter results for one (kind, query, source index) — the popup's rows are
/// recomputed on a keystroke, not on every frame the caret blinks.
struct ResultsMemo {
    kind: TriggerKind,
    query: String,
    /// `Rc::as_ptr` identity of the source index the rows were filtered from.
    source: usize,
    /// Skills share the @ picker, so command catalog refreshes invalidate it too.
    commands: usize,
    /// Whether `/incognito` was offered — the draft-only command is filtered
    /// out once the composer session has started, so it keys the memo too.
    incognito_offered: bool,
    command_usage_revision: u64,
    /// Which composer these rows belong to — a side chat's session id, or
    /// `None` for the session column's composer. Indexes differ per surface,
    /// so rows must never carry across.
    chat: Option<Uuid>,
    rows: Rc<Vec<AutocompleteRow>>,
}

/// Cross-frame state for the popup. All interior-mutable: the render path
/// reconciles it from `&self`, the same way the transcript anchors do.
pub(super) struct AutocompleteUi {
    /// The trigger as of the last frame, for detecting query/site changes.
    token: RefCell<Option<Trigger>>,
    /// Keyboard cursor over the filtered rows: the popup opens with the first
    /// row selected, and every token change snaps back to it so the best
    /// match is always the one `enter` takes. Clamped to the list at use.
    highlight: Cell<usize>,
    /// Escape pressed on the current token; cleared the moment it changes.
    dismissed: Cell<bool>,
    scroll: ScrollHandle,
    /// The composer card's bounds as of the last frame, recorded by a probe,
    /// so the popup can anchor above the card at the card's own width.
    card_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The queued-messages card's bounds as of the last frame, recorded the
    /// same way — while a queue is parked above the composer, floats clear
    /// it rather than covering its rows.
    queue_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    results: RefCell<Option<ResultsMemo>>,
    matcher: RefCell<Matcher>,
    /// The `#` query waiting out the debounce, and the generation of the
    /// newest scheduled fetch — a stale timer must not fire it.
    work_item_scheduled: RefCell<Option<(PathBuf, String)>>,
    work_item_debounce: Cell<u64>,
    transcript_mention_key: RefCell<Option<TranscriptMentionKey>>,
    transcript_mentions: RefCell<Rc<HashSet<String>>>,
    transcript_mentions_ready: Cell<bool>,
}

impl AutocompleteUi {
    pub(super) fn new() -> Self {
        Self {
            token: RefCell::new(None),
            highlight: Cell::new(0),
            dismissed: Cell::new(false),
            scroll: ScrollHandle::new(),
            card_bounds: Rc::new(Cell::new(None)),
            queue_bounds: Rc::new(Cell::new(None)),
            results: RefCell::new(None),
            matcher: RefCell::new(composer_complete::matcher()),
            work_item_scheduled: RefCell::new(None),
            work_item_debounce: Cell::new(0),
            transcript_mention_key: RefCell::new(None),
            transcript_mentions: RefCell::new(Rc::new(HashSet::new())),
            transcript_mentions_ready: Cell::new(true),
        }
    }

    /// The cell the composer card's bounds probe writes into.
    pub(super) fn card_bounds_cell(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.card_bounds.clone()
    }

    /// The cell the queue card's bounds probe writes into.
    pub(super) fn queue_bounds_cell(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.queue_bounds.clone()
    }

    /// The queue card's painted height this frame — zero while no card is
    /// parked. Floats anchored off the composer card's top edge shift up by
    /// this much so they rest above the queue instead of covering its rows.
    pub(super) fn queue_card_height(&self) -> f32 {
        self.queue_bounds
            .get()
            .map(|bounds| f32::from(bounds.size.height))
            .unwrap_or(0.0)
    }
}

impl Waku {
    /// The popup state `surface`'s composer draws from — the session column's
    /// one, or the per-chat copy stored with its composer.
    pub(super) fn surface_ui(&self, surface: &composer::ComposerCard) -> Option<&AutocompleteUi> {
        match surface {
            composer::ComposerCard::Main => Some(&self.composer_autocomplete),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .map(|chat| &chat.autocomplete),
        }
    }

    /// The field `surface` edits — the session column's composer or the
    /// chat's panel copy.
    pub(super) fn surface_composer(
        &self,
        surface: &composer::ComposerCard,
    ) -> Entity<ComposerInput> {
        match surface {
            composer::ComposerCard::Main => self.composer.clone(),
            composer::ComposerCard::SideChat { composer, .. } => composer.clone(),
        }
    }

    /// The project `surface`'s mention pool is scoped to.
    pub(super) fn surface_project_id(&self, surface: &composer::ComposerCard) -> Option<Uuid> {
        match surface {
            composer::ComposerCard::Main => self.composer_project_id(),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id)
                .map(|session| session.project_id),
        }
    }

    /// The workspace `surface`'s `@`/`#` indexes describe — the chat's own
    /// session's, never the selected task's.
    pub(super) fn surface_workspace(&self, surface: &composer::ComposerCard) -> Option<&Path> {
        match surface {
            composer::ComposerCard::Main => self.selected_workspace_path(),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id)
                .and_then(|session| self.workspace_path_for_session(session)),
        }
    }

    /// `surface`'s drawn `/` index — the selected session's mirror or the
    /// chat's own.
    pub(super) fn surface_commands(
        &self,
        surface: &composer::ComposerCard,
    ) -> Rc<Vec<SlashCommand>> {
        match surface {
            composer::ComposerCard::Main => self.slash_command_index.clone(),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .map(|chat| chat.commands.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn surface_files(&self, surface: &composer::ComposerCard) -> Rc<Vec<FileEntry>> {
        match surface {
            composer::ComposerCard::Main => self.mention_file_index.clone(),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .map(|chat| chat.files.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn surface_commands_loading(&self, surface: &composer::ComposerCard) -> bool {
        match surface {
            composer::ComposerCard::Main => self.slash_command_index_loading,
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .is_some_and(|chat| chat.commands_loading),
        }
    }

    pub(super) fn surface_files_loading(&self, surface: &composer::ComposerCard) -> bool {
        match surface {
            composer::ComposerCard::Main => self.mention_file_index_loading,
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .is_some_and(|chat| chat.files_loading),
        }
    }

    /// The atoms staged into `surface`'s field — session references and
    /// folded pastes awaiting the next submission.
    pub(super) fn surface_atoms(
        &self,
        surface: &composer::ComposerCard,
    ) -> &[composer::ComposerInlineAtom] {
        match surface {
            composer::ComposerCard::Main => &self.composer_inline_atoms,
            composer::ComposerCard::SideChat { session_id, .. } => self
                .side_chat_composers
                .get(session_id)
                .map_or(&[][..], |chat| chat.atoms.as_slice()),
        }
    }

    /// The dedupe/target guards every session-atom entry point shares —
    /// dropping the session the composer already addresses is a no-op, as
    /// is one already staged as an atom or (on the main composer) a legacy
    /// attachment.
    pub(super) fn surface_session_atom_allowed(
        &self,
        surface: &composer::ComposerCard,
        session_id: Uuid,
    ) -> bool {
        let target = match surface {
            composer::ComposerCard::Main => self.composer_target_session(),
            composer::ComposerCard::SideChat { session_id, .. } => Some(*session_id),
        };
        target != Some(session_id)
            && !self
                .surface_atoms(surface)
                .iter()
                .any(|atom| atom.session_id() == Some(session_id))
            && (matches!(surface, composer::ComposerCard::SideChat { .. })
                || !self
                    .composer_attachments
                    .iter()
                    .any(|attachment| attachment.session_id == Some(session_id)))
    }

    /// Refresh the drawn command and file indexes for the selected session.
    ///
    /// A cache hit lands immediately; a miss starts discovery on the
    /// background executor and re-runs this when it arrives. Nothing here may
    /// touch the filesystem directly.
    pub(super) fn refresh_composer_sources(&mut self, cx: &mut Context<Self>) {
        self.refresh_turn_land_suggestion(cx);
        let Some(files_key) = self
            .transcript_session()
            .and_then(|session| self.mention_files_key(session))
        else {
            self.slash_command_index = Rc::new(Vec::new());
            self.slash_command_index_key = None;
            self.slash_command_index_loading = false;
            self.mention_file_index = Rc::new(Vec::new());
            self.mention_file_index_key = None;
            self.mention_file_index_loading = false;
            return;
        };
        let project_path = files_key.0.clone();
        let provider = self
            .transcript_session()
            .map(|session| session.provider)
            .unwrap_or(self.state.last_provider);
        let reported = self
            .transcript_session()
            .map(|session| session.available_commands.clone())
            .unwrap_or_default();
        let binary_override = self.state.provider_binary_overrides.get(&provider).cloned();

        let command_key = (provider, project_path.clone(), binary_override.clone());
        match self.slash_commands.read(&command_key) {
            Query::Ready(commands) => {
                let mut merged = composer_complete::merge_reported_commands(&commands, &reported);
                if !merged.iter().any(|command| command.name == "goal") {
                    merged.push(waku_goal_command());
                }
                // Counsel is a separate conversation on the same daemon,
                // offered only while both experiment flags hold there.
                if self
                    .transcript_boss_chat_key()
                    .or_else(|| self.counsel_chat_key())
                    .is_some_and(|key| self.counsel_enabled_on(key))
                {
                    merged.retain(|command| command.name != "counsel");
                    merged.push(SlashCommand {
                        name: "counsel".to_owned(),
                        description: tr!("counsel.command_description"),
                        scope: composer_complete::CommandScope::Waku,
                        argument_hint: None,
                        template: None,
                    });
                }
                if let Some((_, counsel)) = self
                    .composer_session_id()
                    .and_then(|id| self.managed_chat_clear_target(id))
                {
                    merged.retain(|command| command.name != "clear");
                    merged.push(SlashCommand {
                        name: "clear".to_owned(),
                        description: if counsel {
                            tr!("commands.clear_counsel_description")
                        } else {
                            tr!("commands.clear_description")
                        },
                        scope: composer_complete::CommandScope::Waku,
                        argument_hint: None,
                        template: None,
                    });
                    merged.sort_by(|a, b| {
                        (a.scope.display_rank(), &a.name).cmp(&(b.scope.display_rank(), &b.name))
                    });
                }
                self.slash_command_index = Rc::new(merged);
                self.slash_command_index_key = Some(command_key);
                self.slash_command_index_loading = false;
            }
            Query::Pending => {
                self.slash_command_index_loading = true;
                // A scan for this exact key is in flight; anything drawn
                // meanwhile must not be another provider's list.
                if self.slash_command_index_key.as_ref() != Some(&command_key) {
                    self.slash_command_index = Rc::new(Vec::new());
                    self.slash_command_index_key = None;
                }
            }
            Query::Missing(token) => {
                self.slash_command_index_loading = true;
                if self.slash_command_index_key.as_ref() != Some(&command_key) {
                    self.slash_command_index = Rc::new(Vec::new());
                    self.slash_command_index_key = None;
                }
                if self.workspace_client_for_path(&project_path).is_none() {
                    self.slash_command_index_loading = false;
                    return;
                }
                self.fetch_slash_commands(
                    token,
                    provider,
                    project_path.clone(),
                    binary_override,
                    cx,
                );
            }
        }

        match self.mention_files.read(&files_key) {
            Query::Ready(files) => {
                self.mention_file_index = files.as_ref().clone().into();
                self.mention_file_index_key = Some(files_key);
                self.mention_file_index_loading = false;
            }
            Query::Pending => {
                self.mention_file_index_loading = true;
                if self.mention_file_index_key.as_ref() != Some(&files_key) {
                    self.mention_file_index = Rc::new(Vec::new());
                    self.mention_file_index_key = None;
                }
            }
            Query::Missing(token) => {
                self.mention_file_index_loading = true;
                if self.mention_file_index_key.as_ref() != Some(&files_key) {
                    self.mention_file_index = Rc::new(Vec::new());
                    self.mention_file_index_key = None;
                }
                if self.workspace_client_for_path(&project_path).is_none() {
                    self.mention_file_index_loading = false;
                    self.mention_files.abandon(token);
                    return;
                }
                self.fetch_mention_files(token, files_key, cx);
            }
        }

        // The `Cmd+P` finder reads the same mirrored index; refresh its rows
        // when the index lands or is swapped out from under an open modal.
        if self.file_finder.is_open() {
            self.refresh_file_finder_results(cx);
        }
        // So does the palette's Prompts section — keep an open palette's
        // results in step with late-arriving discovery.
        self.refresh_open_command_palette(cx);
    }

    /// Run the daemon's command discovery for `token`'s key on the
    /// background executor; the fulfill re-runs the selected session's
    /// mirror, and each side chat's refresh reads the cache on its next
    /// frame.
    fn fetch_slash_commands(
        &mut self,
        token: crate::query::FetchToken<(ProviderKind, PathBuf, Option<String>)>,
        provider: ProviderKind,
        project_path: PathBuf,
        binary_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace_client_for_path(&project_path) else {
            return;
        };
        cx.spawn(async move |waku, cx| {
            let commands = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(
                        waku_client::WorkspaceOperation::DiscoverSlashCommands {
                            provider,
                            project_root: project_path,
                            binary_override,
                        },
                    ) {
                        Ok(waku_client::WorkspaceResult::SlashCommands { commands }) => commands,
                        Ok(_) | Err(_) => Vec::new(),
                    }
                })
                .await;
            waku.update(cx, |waku, cx| {
                if waku.slash_commands.fulfill(token, commands) {
                    waku.refresh_composer_sources(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// `refresh_composer_sources` for a side chat's own provider and
    /// workspace: the lane's mirrors fill from the same caches and the same
    /// background fetches, keyed by the chat's session — never the selected
    /// task's.
    pub(super) fn refresh_side_chat_sources(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let provider = session.provider;
        let reported = session.available_commands.clone();
        let Some(files_key) = self.mention_files_key(session) else {
            if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                chat.commands = Rc::new(Vec::new());
                chat.command_key = None;
                chat.commands_loading = false;
                chat.files = Rc::new(Vec::new());
                chat.file_key = None;
                chat.files_loading = false;
            }
            return;
        };
        let project_path = files_key.0.clone();
        let binary_override = self.state.provider_binary_overrides.get(&provider).cloned();
        let command_key = (provider, project_path.clone(), binary_override.clone());
        match self.slash_commands.read(&command_key) {
            Query::Ready(commands) => {
                let mut merged = composer_complete::merge_reported_commands(&commands, &reported);
                if !merged.iter().any(|command| command.name == "goal") {
                    merged.push(waku_goal_command());
                }
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.commands = Rc::new(merged);
                    chat.command_key = Some(command_key);
                    chat.commands_loading = false;
                }
            }
            Query::Pending => {
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.commands_loading = true;
                    if chat.command_key.as_ref() != Some(&command_key) {
                        chat.commands = Rc::new(Vec::new());
                        chat.command_key = None;
                    }
                }
            }
            Query::Missing(token) => {
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.commands_loading = true;
                    // A scan for this exact key is in flight; anything drawn
                    // meanwhile must not be another provider's list.
                    if chat.command_key.as_ref() != Some(&command_key) {
                        chat.commands = Rc::new(Vec::new());
                        chat.command_key = None;
                    }
                }
                if self.workspace_client_for_path(&project_path).is_none() {
                    if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                        chat.commands_loading = false;
                    }
                } else {
                    self.fetch_slash_commands(
                        token,
                        provider,
                        project_path.clone(),
                        binary_override.clone(),
                        cx,
                    );
                }
            }
        }

        match self.mention_files.read(&files_key) {
            Query::Ready(files) => {
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.files = files.as_ref().clone().into();
                    chat.file_key = Some(files_key);
                    chat.files_loading = false;
                }
            }
            Query::Pending => {
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.files_loading = true;
                    if chat.file_key.as_ref() != Some(&files_key) {
                        chat.files = Rc::new(Vec::new());
                        chat.file_key = None;
                    }
                }
            }
            Query::Missing(token) => {
                if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                    chat.files_loading = true;
                    if chat.file_key.as_ref() != Some(&files_key) {
                        chat.files = Rc::new(Vec::new());
                        chat.file_key = None;
                    }
                }
                if self.workspace_client_for_path(&project_path).is_none() {
                    if let Some(chat) = self.side_chat_composers.get_mut(&session_id) {
                        chat.files_loading = false;
                    }
                    self.mention_files.abandon(token);
                    return;
                }
                self.fetch_mention_files(token, files_key, cx);
            }
        }
    }

    /// Run the daemon's file listing for `key`'s root and listing, claiming
    /// `token`'s fetch. The composer reads the workspace key; the `Cmd+P`
    /// finder reads whatever files root it resolved — both land in the same
    /// cache. The fulfill re-runs the composer mirror and an open finder's
    /// refresh so either consumer picks up the arrival.
    pub(super) fn fetch_mention_files(
        &mut self,
        token: crate::query::FetchToken<(PathBuf, waku_protocol::workspace::ProjectFilesListing)>,
        key: (PathBuf, waku_protocol::workspace::ProjectFilesListing),
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace_client_for_path(&key.0) else {
            self.mention_files.abandon(token);
            return;
        };
        cx.spawn(async move |waku, cx| {
            let files = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(waku_client::WorkspaceOperation::ListProjectFiles {
                        root: key.0,
                        cap: FILE_INDEX_CAP,
                        listing: key.1,
                    }) {
                        Ok(waku_client::WorkspaceResult::ProjectFiles { entries }) => entries,
                        Ok(_) | Err(_) => Vec::new(),
                    }
                })
                .await;
            waku.update(cx, |waku, cx| {
                if waku.mention_files.fulfill(token, files) {
                    waku.refresh_composer_sources(cx);
                    waku.refresh_file_finder_results(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Invalidate and re-request both indexes for the selected workspace.
    pub(super) fn invalidate_composer_sources(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self
            .selected_workspace_path()
            .map(std::path::Path::to_path_buf)
        {
            let provider = self
                .selected_session()
                .map(|session| session.provider)
                .unwrap_or(self.state.last_provider);
            let binary_override = self.state.provider_binary_overrides.get(&provider).cloned();
            self.slash_commands
                .invalidate(&(provider, path.clone(), binary_override));
            self.mention_files.invalidate_where(|key| key.0 == path);
        }
        self.refresh_composer_sources(cx);
    }

    /// The trigger under `surface`'s caret, reconciled with that composer's
    /// popup state. `None` while its field is unfocused, the token is
    /// dismissed, or there is nothing to complete.
    fn composer_trigger_for(
        &self,
        surface: &composer::ComposerCard,
        window: &Window,
        cx: &App,
    ) -> Option<Trigger> {
        let ui = self.surface_ui(surface)?;
        let input = self.surface_composer(surface).read(cx);
        let trigger = if input.focus().is_focused(window) {
            composer_complete::detect_trigger(input.content(cx), input.cursor(cx))
        } else {
            None
        };
        let trigger = trigger.filter(|trigger| {
            !matches!(trigger.kind, TriggerKind::WorkItem) || self.state.github.references_enabled
        });
        if *ui.token.borrow() != trigger {
            *ui.token.borrow_mut() = trigger.clone();
            // A different token renumbers the rows: the keyboard cursor and a
            // standing dismissal both describe the previous list.
            ui.highlight.set(0);
            ui.dismissed.set(false);
            ui.scroll.scroll_to_item(0);
        }
        if ui.dismissed.get() {
            return None;
        }
        trigger
    }

    /// The project the composer addresses: the target session's own for a
    /// live task, or the new-task draft's destination — which is also where
    /// Big Picture's unarmed composer lands. `None` when no draft slot is
    /// live leaves the pool unscoped.
    fn composer_project_id(&self) -> Option<Uuid> {
        match self.composer_draft_key()? {
            crate::persistence::ComposerDraftKey::NewSession(project_id) => Some(project_id),
            // The deliverable page's slot belongs to the boss chat it
            // covers — the selected session's project scopes the pool.
            crate::persistence::ComposerDraftKey::Deliverable(_) => {
                self.selected_session().map(|session| session.project_id)
            }
            crate::persistence::ComposerDraftKey::Session(session_id) => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .map(|session| session.project_id),
        }
    }

    /// The boss owning `surface`'s workspace — the surface's project is the
    /// boss-minted project id, so the boss chat, its planning sessions, and
    /// its deliverable page all resolve to the same daemon.
    pub(super) fn surface_boss_key(&self, surface: &composer::ComposerCard) -> Option<DaemonKey> {
        let project = self.surface_project_id(surface)?;
        self.boss_key_for_project(project)
    }

    /// Sessions the `@` popup can offer — started, unarchived, not employees
    /// or side chats, and in the composer's own project — minus the session
    /// the composer addresses and any already staged. Recent activity first.
    fn mentionable_sessions_for(
        &self,
        surface: &composer::ComposerCard,
    ) -> Vec<ComposerSessionRef> {
        let project = self.surface_project_id(surface);
        let project_name = |session: &AgentSession| {
            self.state
                .projects
                .iter()
                .find(|project| project.id == session.project_id)
                .map_or(SharedString::default(), |project| {
                    project.display_name().into()
                })
        };
        let mut sessions: Vec<&AgentSession> = self
            .state
            .sessions
            .iter()
            .filter(|session| {
                session_mention_candidate(session, project, self.session_is_employee(session))
                    && self.surface_session_atom_allowed(surface, session.id)
            })
            .collect();
        sessions.sort_by_key(|session| {
            std::cmp::Reverse(session.last_reply_at.unwrap_or(session.updated_at))
        });
        sessions
            .into_iter()
            .map(|session| ComposerSessionRef {
                id: session.id,
                title: SharedString::from(session.display_title().to_owned()),
                project: project_name(session),
                // A planning session's row paints the compass — the boss
                // identity it would otherwise inherit is the wrong glyph.
                planning: session.is_planning(),
                identity: if session.is_planning() {
                    None
                } else {
                    self.boss_session_identity(session.id)
                },
            })
            .collect()
    }

    /// Whether a `(kind, target)` reference is not already staged in
    /// `surface`'s field — the ref half of `surface_session_atom_allowed`'s
    /// dedupe rule.
    pub(super) fn surface_ref_atom_allowed(
        &self,
        surface: &composer::ComposerCard,
        kind: AtomRefKind,
        target: &str,
    ) -> bool {
        !self.surface_atoms(surface).iter().any(|atom| {
            matches!(
                &atom.kind,
                composer::ComposerAtomKind::Ref(reference)
                    if reference.kind == kind && reference.target == target
            )
        })
    }

    /// Actual project-reference chips in this Boss conversation, newest first.
    /// Only already-loaded rotations are considered; autocomplete never fetches history.
    fn recent_boss_project_targets(&self, surface: &composer::ComposerCard) -> Vec<String> {
        if !matches!(surface, composer::ComposerCard::Main)
            || self.surface_boss_key(surface).is_none()
        {
            return Vec::new();
        }
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let mut collect = |session: &AgentSession| {
            for target in recent_project_targets_in_messages(&session.messages) {
                if seen.insert(target.clone()) {
                    targets.push(target);
                }
            }
        };
        if let Some(live) = self.selected_session() {
            collect(live);
            let (history_ids, _) = self.boss_history_chain();
            if let Some(history) = self
                .surface_boss_key(surface)
                .and_then(|key| self.boss_ui.chat_history.get(&key))
            {
                for id in history_ids {
                    if let Some(entry) = history.sessions.get(&id) {
                        collect(&entry.session);
                    }
                }
            }
        }
        targets
    }

    /// The `@` pool's project references — registered, durable projects the
    /// CLI takes by path, including the current project. Special and
    /// Boss-minted workspaces are not ordinary project targets.
    fn mentionable_projects(&self, surface: &composer::ComposerCard) -> Vec<composer::ComposerRef> {
        self.state
            .projects
            .iter()
            .filter(|project| self.is_composer_project_reference(project))
            .filter_map(|project| {
                let target = project.path.display().to_string();
                self.surface_ref_atom_allowed(surface, AtomRefKind::Project, &target)
                    .then(|| self.composer_project_reference(project, target))
            })
            .collect()
    }

    pub(super) fn is_composer_project_reference(&self, project: &Project) -> bool {
        !project.temporary
            && !project.is_projectless()
            && !project.is_friends()
            && !self.boss_ui.projects.contains_key(&project.id)
    }

    pub(super) fn composer_project_reference(
        &self,
        project: &Project,
        target: String,
    ) -> composer::ComposerRef {
        composer::ComposerRef {
            kind: AtomRefKind::Project,
            name: SharedString::from(project.display_name()),
            target: SharedString::from(target),
            detail: SharedString::from(settings::abbreviate_home_path(
                &project.path,
                self.home_directory.as_deref(),
            )),
        }
    }

    /// The boss-domain references a boss surface's `@` pool offers: the
    /// personas `summon` casts employees from, the published deliverables a
    /// reply can correct, the memory buckets a hint can grant or consult,
    /// the `memory/` documents an ask can read or correct, and the
    /// daemon's automations an ask can pause, resume, or rework. `None`
    /// off boss surfaces — the tokens mean nothing to a plain provider
    /// session.
    fn mentionable_boss_refs(
        &self,
        surface: &composer::ComposerCard,
    ) -> Vec<composer::ComposerRef> {
        let Some(key) = self.surface_boss_key(surface) else {
            return Vec::new();
        };
        let Some(state) = self.boss_ui.states.get(&key) else {
            return Vec::new();
        };
        let personas = state.personas.iter().map(|persona| composer::ComposerRef {
            kind: AtomRefKind::Persona,
            name: SharedString::from(persona.name.clone()),
            target: SharedString::from(persona.id.to_string()),
            detail: SharedString::default(),
        });
        let deliverables = state
            .deliverables
            .iter()
            .filter(|deliverable| deliverable.archived_at.is_none())
            .map(|deliverable| {
                let file_name = Path::new(&deliverable.path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                composer::ComposerRef {
                    kind: AtomRefKind::Deliverable,
                    name: SharedString::from(deliverable.name.clone()),
                    target: SharedString::from(deliverable.id.to_string()),
                    detail: SharedString::from(file_name),
                }
            });
        let buckets = self
            .boss_ui
            .buckets
            .get(&key)
            .into_iter()
            .flat_map(|buckets| buckets.iter())
            .map(|bucket| composer::ComposerRef {
                kind: AtomRefKind::MemoryBucket,
                name: SharedString::from(bucket.name.clone()),
                target: SharedString::from(bucket.id.clone()),
                detail: SharedString::from(bucket.purpose.clone()),
            });
        let home = self.home_directory.as_deref();
        let automations = self
            .automations
            .get(&key)
            .into_iter()
            .flat_map(|state| state.automations.iter())
            .map(|automation| composer::ComposerRef {
                kind: AtomRefKind::Automation,
                name: SharedString::from(automation.name.clone()),
                target: SharedString::from(automation.id.to_string()),
                detail: SharedString::from(settings::abbreviate_home_path(
                    &automation.project_path,
                    home,
                )),
            });
        personas
            .chain(deliverables)
            .chain(buckets)
            .chain(automations)
            .filter(|reference| {
                is_boss_reference_candidate(reference.kind)
                    && self.surface_ref_atom_allowed(surface, reference.kind, &reference.target)
            })
            .collect()
    }

    /// A cheap fingerprint of what the `@` mention rows derive from — the
    /// offerable sets and the exclusions — so a session title edit, a
    /// roster or project change, or a freshly staged atom invalidates the
    /// memo the way a new file index does.
    fn session_mention_fingerprint_for(&self, surface: &composer::ComposerCard) -> usize {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let target = match surface {
            composer::ComposerCard::Main => self.composer_target_session(),
            composer::ComposerCard::SideChat { session_id, .. } => Some(*session_id),
        };
        target.hash(&mut hasher);
        self.state.mention_uses_revision.hash(&mut hasher);
        let project = self.surface_project_id(surface);
        project.hash(&mut hasher);
        for atom in self.surface_atoms(surface) {
            atom.session_id().hash(&mut hasher);
            if let composer::ComposerAtomKind::Ref(reference) = &atom.kind {
                reference.kind.hash(&mut hasher);
                reference.target.hash(&mut hasher);
            }
        }
        if matches!(surface, composer::ComposerCard::Main) {
            for attachment in &self.composer_attachments {
                attachment.session_id.hash(&mut hasher);
            }
        }
        let boss = self.surface_boss_key(surface);
        for session in &self.state.sessions {
            if session_mention_candidate(session, project, self.session_is_employee(session)) {
                session.id.hash(&mut hasher);
                session.display_title().hash(&mut hasher);
                session.is_planning().hash(&mut hasher);
                if let Some(identity) = self.boss_session_identity(session.id) {
                    identity.name.hash(&mut hasher);
                    identity.avatar_seed.hash(&mut hasher);
                    identity.avatar_style.hash(&mut hasher);
                }
            }
        }
        for project in &self.state.projects {
            project.id.hash(&mut hasher);
            project.name.hash(&mut hasher);
            project.resolved_name.hash(&mut hasher);
        }
        if let Some(session) = self.selected_session() {
            session.id.hash(&mut hasher);
            session.updated_at.hash(&mut hasher);
            session.messages.len().hash(&mut hasher);
        }
        if let Some(history) = boss.and_then(|key| self.boss_ui.chat_history.get(&key)) {
            history.revision.hash(&mut hasher);
        }
        if let Some(state) = boss.and_then(|key| self.boss_ui.states.get(&key)) {
            for persona in &state.personas {
                persona.id.hash(&mut hasher);
                persona.name.hash(&mut hasher);
            }
            for deliverable in &state.deliverables {
                deliverable.id.hash(&mut hasher);
                deliverable.name.hash(&mut hasher);
                deliverable.archived_at.is_some().hash(&mut hasher);
            }
        }
        if let Some(buckets) = boss.and_then(|key| self.boss_ui.buckets.get(&key)) {
            for bucket in buckets.iter() {
                bucket.id.hash(&mut hasher);
                bucket.name.hash(&mut hasher);
            }
        }
        if let Some(files) = boss.and_then(|key| self.boss_ui.memory_files.get(&key)) {
            for file in files.iter() {
                file.path.hash(&mut hasher);
            }
        }
        if let Some(state) = boss.and_then(|key| self.automations.get(&key)) {
            for automation in &state.automations {
                automation.id.hash(&mut hasher);
                automation.name.hash(&mut hasher);
            }
        }
        hasher.finish() as usize
    }

    /// The filtered rows for `trigger`, shared by the popup body, the keyboard
    /// cursor and `enter` so an index always means the same row everywhere.
    fn autocomplete_rows_for(
        &self,
        surface: &composer::ComposerCard,
        trigger: &Trigger,
    ) -> Rc<Vec<AutocompleteRow>> {
        let chat = match surface {
            composer::ComposerCard::Main => None,
            composer::ComposerCard::SideChat { session_id, .. } => Some(*session_id),
        };
        let work_item_items = match trigger.kind {
            TriggerKind::WorkItem => self
                .surface_workspace(surface)
                .and_then(|path| self.work_item_mentions.get(path))
                .map(|state| state.items.clone()),
            _ => None,
        };
        let commands = self.surface_commands(surface);
        let files = self.surface_files(surface);
        let source = match trigger.kind {
            TriggerKind::Command => Rc::as_ptr(&commands) as usize,
            TriggerKind::File => {
                Rc::as_ptr(&files) as usize ^ self.session_mention_fingerprint_for(surface)
            }
            // `0` while no fetch has landed — a fresh `Rc` per call would
            // defeat the memo.
            TriggerKind::WorkItem => work_item_items
                .as_ref()
                .map(|items| Rc::as_ptr(items) as usize)
                .unwrap_or(0),
        };
        // `/incognito` only exists on drafts — a started session's boundary
        // is fixed at creation. Side chats never offer it: the command is
        // draft-scoped and the chat is already a session.
        let incognito_offered = matches!(surface, composer::ComposerCard::Main)
            && self
                .composer_session()
                .is_none_or(|session| !session.has_started());
        let command_usage_revision = self.state.slash_command_uses_revision;
        let Some(ui) = self.surface_ui(surface) else {
            return Rc::new(Vec::new());
        };
        if trigger.kind == TriggerKind::File && !ui.transcript_mentions_ready.get() {
            return Rc::new(Vec::new());
        }
        {
            let memo = ui.results.borrow();
            if let Some(memo) = memo.as_ref().filter(|memo| {
                memo.kind == trigger.kind
                    && memo.query == trigger.query
                    && memo.source == source
                    && memo.commands == Rc::as_ptr(&commands) as usize
                    && memo.incognito_offered == incognito_offered
                    && memo.command_usage_revision == command_usage_revision
                    && memo.chat == chat
            }) {
                return memo.rows.clone();
            }
        }
        let mut matcher = ui.matcher.borrow_mut();
        let rows = match trigger.kind {
            TriggerKind::Command => {
                let mut eligible = commands
                    .iter()
                    .filter(|command| incognito_offered || command.name != "incognito")
                    .filter(|command| {
                        chat.is_none()
                            || !SIDE_CHAT_HIDDEN_COMMANDS.contains(&command.name.as_str())
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                // The fuzzy matcher uses input order for equal match scores.
                let now = waku_protocol::model::unix_time();
                eligible.sort_by_cached_key(|command| {
                    self.state
                        .slash_command_uses
                        .get(&command.name)
                        .map(|usage| usage.rank_key(now))
                        .unwrap_or_default()
                });
                composer_complete::filter_commands(&eligible, &trigger.query, &mut matcher)
                    .into_iter()
                    .map(AutocompleteRow::Command)
                    .collect::<Vec<_>>()
            }
            TriggerKind::File => {
                let empty_uses = HashMap::new();
                let uses = self
                    .surface_project_id(surface)
                    .and_then(|project| self.state.mention_uses.get(&project))
                    .unwrap_or(&empty_uses);
                // Usage leads; ties retain files, projects, tasks, then
                // each Boss reference kind in its explicit precedence.
                let sessions = self.mentionable_sessions_for(surface);
                let titles = sessions
                    .iter()
                    .map(|session| session.title.as_str())
                    .collect::<Vec<_>>();
                let projects = self.mentionable_projects(surface);
                let recent_project_targets = self.recent_boss_project_targets(surface);
                let references = self.mentionable_boss_refs(surface);
                let (project_rows, reference_rows) = rank_reference_mentions(
                    &projects,
                    &references,
                    &recent_project_targets,
                    uses,
                    &trigger.query,
                    &mut matcher,
                );
                let mut rows = rank_file_mentions(
                    &files,
                    &ui.transcript_mentions.borrow(),
                    uses,
                    &trigger.query,
                    &mut matcher,
                )
                .into_iter()
                .map(AutocompleteRow::File)
                .chain(project_rows.into_iter().map(AutocompleteRow::Ref))
                .chain(
                    composer_complete::filter_mentions(
                        &titles,
                        &trigger.query,
                        &mut matcher,
                        SESSION_MENTION_CAP,
                        |index| usage_priority(uses, &format!("session:{}", sessions[index].id)),
                    )
                    .into_iter()
                    .map(|(index, positions)| {
                        AutocompleteRow::Session(Scored {
                            item: sessions[index].clone(),
                            positions,
                        })
                    }),
                )
                .chain(reference_rows.into_iter().map(AutocompleteRow::Ref))
                .collect::<Vec<_>>();
                let skills = commands
                    .iter()
                    .filter(|command| command.scope == composer_complete::CommandScope::Skill)
                    .collect::<Vec<_>>();
                let names = skills
                    .iter()
                    .map(|command| command.name.as_str())
                    .collect::<Vec<_>>();
                rows.extend(
                    composer_complete::filter_mentions(
                        &names,
                        &trigger.query,
                        &mut matcher,
                        REF_MENTION_CAP,
                        |index| usage_priority(uses, &format!("ref:Skill:{}", skills[index].name)),
                    )
                    .into_iter()
                    .map(|(index, positions)| {
                        let skill = skills[index];
                        AutocompleteRow::Ref(Scored {
                            item: composer::ComposerRef {
                                kind: AtomRefKind::Skill,
                                name: skill.name.clone().into(),
                                target: skill.name.clone().into(),
                                detail: format!("{} · {}", skill.scope.label(), skill.description)
                                    .into(),
                            },
                            positions,
                        })
                    }),
                );
                rank_mentions_by_usage(&mut rows, uses);
                rows
            }
            // The remote search already narrowed `items` to the query; the
            // local pass only re-ranks so digits hit the number and text hits
            // the title, and so a still-in-flight query keeps the stale list
            // useful while it types ahead of `gh`.
            TriggerKind::WorkItem => composer_complete::filter_work_items(
                work_item_items.as_deref().map_or(&[][..], Vec::as_slice),
                &trigger.query,
                &mut matcher,
            )
            .into_iter()
            .map(AutocompleteRow::WorkItem)
            .collect(),
        };
        let rows = Rc::new(rows);
        *ui.results.borrow_mut() = Some(ResultsMemo {
            kind: trigger.kind,
            query: trigger.query.clone(),
            source,
            commands: Rc::as_ptr(&commands) as usize,
            incognito_offered,
            command_usage_revision,
            chat,
            rows: rows.clone(),
        });
        rows
    }

    pub(super) fn move_autocomplete_highlight(
        &mut self,
        surface: &composer::ComposerCard,
        key: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(trigger) = self.composer_trigger_for(surface, window, cx) else {
            return;
        };
        let rows = self.autocomplete_rows_for(surface, &trigger);
        let Some(ui) = self.surface_ui(surface) else {
            return;
        };
        let current = ui.highlight.get().min(rows.len().saturating_sub(1));
        let Some(next) = next_picker_highlight(Some(current), rows.len(), key) else {
            return;
        };
        ui.highlight.set(next);
        ui.scroll.scroll_to_item(next);
        cx.notify();
    }

    /// Insert the chosen row over the trigger token. `index` comes from a
    /// click; `None` is the keyboard path, which takes the drawn cursor and
    /// defaults to the first row so `enter` works the moment the popup opens.
    pub(super) fn accept_autocomplete(
        &mut self,
        surface: &composer::ComposerCard,
        index: Option<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(trigger) = self.composer_trigger_for(surface, window, cx) else {
            return;
        };
        let rows = self.autocomplete_rows_for(surface, &trigger);
        let index = index.unwrap_or_else(|| {
            self.surface_ui(surface)
                .map(|ui| ui.highlight.get().min(rows.len().saturating_sub(1)))
                .unwrap_or(0)
        });
        let Some(row) = rows.get(index) else {
            return;
        };
        let composer = self.surface_composer(surface);
        // A session row splices the marker over the trigger token directly —
        // one splice, so the atom's recorded seat is the post-splice position
        // the remap keeps.
        if let AutocompleteRow::Session(scored) = row {
            let session = scored.item.clone();
            if self.surface_session_atom_allowed(surface, session.id) {
                let marker = composer.update(cx, |input, cx| {
                    input.insert_inline_marker_at(trigger.range.clone(), cx)
                });
                self.record_session_atom_for(surface, session.id, &session.title, marker, cx);
                self.record_mention_selection(surface, row);
            }
            cx.notify();
            return;
        }
        // A reference row splices its marker the same way — the atom
        // carries the kind's token instead of a session reference.
        if let AutocompleteRow::Ref(scored) = row {
            let reference = scored.item.clone();
            if self.surface_ref_atom_allowed(surface, reference.kind, &reference.target) {
                let marker = composer.update(cx, |input, cx| {
                    input.insert_inline_marker_at(trigger.range.clone(), cx)
                });
                self.record_ref_atom_for(surface, reference, marker, cx);
                self.record_mention_selection(surface, row);
            }
            cx.notify();
            return;
        }
        let insert = match row {
            AutocompleteRow::Command(scored) => {
                let composer_text = composer_complete::command_composer_text(&scored.item);
                format!("{composer_text} ")
            }
            AutocompleteRow::File(scored) => format!("@{} ", scored.item.path),
            // The plain-text token is the durable mention — expansion to a
            // titled link happens at the transport boundary, like a command
            // template.
            AutocompleteRow::WorkItem(scored) => format!("#{} ", scored.item.number),
            AutocompleteRow::Session(_) | AutocompleteRow::Ref(_) => unreachable!(),
        };
        if let AutocompleteRow::Command(scored) = row {
            self.state
                .slash_command_uses
                .entry(scored.item.name.clone())
                .or_default()
                .record(waku_protocol::model::unix_time());
            self.state.slash_command_uses_revision =
                self.state.slash_command_uses_revision.wrapping_add(1);
            self.save();
            let mut submission = composer.read(cx).content(cx).to_owned();
            submission.replace_range(trigger.range.clone(), &insert);
            if self.execute_composer_command_for(surface, &submission, cx) {
                return;
            }
        }
        composer.update(cx, |input, cx| {
            input.replace_range(trigger.range.clone(), &insert, cx);
        });
        self.record_mention_selection(surface, row);
        cx.notify();
    }

    fn record_mention_selection(
        &mut self,
        surface: &composer::ComposerCard,
        row: &AutocompleteRow,
    ) {
        if let Some((project, key)) = self.surface_project_id(surface).zip(row.mention_key()) {
            self.state.record_mention_use(project, key);
            self.save();
        }
    }

    /// Record the atom a freshly seated `marker` stands for, in `surface`'s
    /// staged set — painted order follows the marker offsets.
    pub(super) fn record_session_atom_for(
        &mut self,
        surface: &composer::ComposerCard,
        session_id: Uuid,
        title: &str,
        marker: usize,
        cx: &mut Context<Self>,
    ) {
        self.record_atom_for(
            surface,
            composer::ComposerAtomKind::SessionRef {
                session_id,
                title: SharedString::from(title.to_owned()),
            },
            marker,
            cx,
        );
    }

    /// The reference half of [`Self::record_session_atom_for`].
    pub(super) fn record_ref_atom_for(
        &mut self,
        surface: &composer::ComposerCard,
        reference: composer::ComposerRef,
        marker: usize,
        cx: &mut Context<Self>,
    ) {
        self.record_atom_for(
            surface,
            composer::ComposerAtomKind::Ref(reference),
            marker,
            cx,
        );
    }

    fn record_atom_for(
        &mut self,
        surface: &composer::ComposerCard,
        kind: composer::ComposerAtomKind,
        marker: usize,
        cx: &mut Context<Self>,
    ) {
        let atom = composer::ComposerInlineAtom {
            marker,
            revision: Uuid::new_v4(),
            paste_category: None,
            kind,
        };
        match surface {
            composer::ComposerCard::Main => {
                self.composer_inline_atoms.push(atom);
                self.composer_inline_atoms.sort_by_key(|atom| atom.marker);
                self.sync_inline_atoms(cx);
                self.schedule_composer_draft_save(cx);
            }
            composer::ComposerCard::SideChat {
                session_id: chat, ..
            } => {
                if let Some(state) = self.side_chat_composers.get_mut(chat) {
                    state.atoms.push(atom);
                    state.atoms.sort_by_key(|atom| atom.marker);
                }
                self.sync_side_chat_atoms(*chat, cx);
            }
        }
    }

    /// The reserved-command executor for `surface`'s accepted `/` row or a
    /// typed submission: the session column's full set, or the side chat's
    /// session-scoped subset.
    fn execute_composer_command_for(
        &mut self,
        surface: &composer::ComposerCard,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        match surface {
            composer::ComposerCard::Main => self.execute_local_composer_command(prompt, cx),
            composer::ComposerCard::SideChat { session_id, .. } => {
                self.execute_side_chat_composer_command(*session_id, prompt, cx)
            }
        }
    }

    pub(super) fn dismiss_autocomplete(
        &mut self,
        surface: &composer::ComposerCard,
        cx: &mut Context<Self>,
    ) {
        if let Some(ui) = self.surface_ui(surface) {
            ui.dismissed.set(true);
        }
        cx.notify();
    }

    /// Prepare transcript preference once per revision, outside rendering.
    fn schedule_transcript_mentions(
        &self,
        surface: &composer::ComposerCard,
        cx: &mut Context<Self>,
    ) {
        let session = match surface {
            composer::ComposerCard::Main => self.composer_session(),
            composer::ComposerCard::SideChat { session_id, .. } => self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id),
        };
        let Some(ui) = self.surface_ui(surface) else {
            return;
        };
        let Some((session, root)) = session.zip(self.surface_workspace(surface)) else {
            if ui.transcript_mention_key.borrow_mut().take().is_some() {
                *ui.transcript_mentions.borrow_mut() = Rc::new(HashSet::new());
                ui.transcript_mentions_ready.set(true);
                *ui.results.borrow_mut() = None;
            }
            return;
        };
        let key = TranscriptMentionKey::new(session, root);
        if ui.transcript_mention_key.borrow().as_ref() == Some(&key) {
            return;
        }
        let same_context = ui
            .transcript_mention_key
            .borrow()
            .as_ref()
            .is_some_and(|old| old.session == key.session && old.root == key.root);
        if !same_context {
            ui.transcript_mentions_ready.set(false);
            *ui.transcript_mentions.borrow_mut() = Rc::new(HashSet::new());
            *ui.results.borrow_mut() = None;
        }
        *ui.transcript_mention_key.borrow_mut() = Some(key.clone());
        let surface = surface.clone();
        // Snapshot after the render lease is released. Parse on the background
        // executor, and discard results if the task or transcript has changed.
        cx.spawn(async move |waku, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let snapshot = waku
                .update(cx, |waku, _| {
                    let ui = waku.surface_ui(&surface)?;
                    if ui.transcript_mention_key.borrow().as_ref() != Some(&key) {
                        return None;
                    }
                    let session = waku
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == key.session)?;
                    Some((session.messages.clone(), session.transcript_blocks.clone()))
                })
                .ok()
                .flatten();
            let Some((messages, blocks)) = snapshot else {
                return;
            };
            let root = key.root.clone();
            let paths = cx
                .background_executor()
                .spawn(async move {
                    super::file_finder::transcript_mention_paths(&messages, &blocks, &root, true)
                        .into_iter()
                        .collect::<HashSet<_>>()
                })
                .await;
            waku.update(cx, |waku, cx| {
                let Some(ui) = waku.surface_ui(&surface) else {
                    return;
                };
                if ui.transcript_mention_key.borrow().as_ref() != Some(&key) {
                    return;
                }
                *ui.transcript_mentions.borrow_mut() = Rc::new(paths);
                ui.transcript_mentions_ready.set(true);
                *ui.results.borrow_mut() = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Schedule the remote `gh` search behind a `#` trigger, debounced so a
    /// keystroke burst is one search rather than one per character. Safe to
    /// call from the render path: the timer only arms work that lands through
    /// `start_work_item_search` on the background executor.
    fn schedule_work_item_search(
        &self,
        surface: &composer::ComposerCard,
        trigger: &Trigger,
        cx: &mut Context<Self>,
    ) {
        if trigger.kind != TriggerKind::WorkItem {
            return;
        }
        let Some(path) = self
            .surface_workspace(surface)
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        if self.work_item_mentions.get(&path).is_some_and(|state| {
            state.items_query == trigger.query
                || state.requested_query.as_deref() == Some(trigger.query.as_str())
        }) {
            return;
        }
        let Some(ui) = self.surface_ui(surface) else {
            return;
        };
        let pending = (path.clone(), trigger.query.clone());
        if ui.work_item_scheduled.borrow().as_ref() == Some(&pending) {
            return;
        }
        *ui.work_item_scheduled.borrow_mut() = Some(pending);
        let debounce = ui.work_item_debounce.get().wrapping_add(1);
        ui.work_item_debounce.set(debounce);
        let query = trigger.query.clone();
        let surface = surface.clone();
        cx.spawn(async move |waku, cx| {
            cx.background_executor()
                .timer(WORK_ITEM_SEARCH_DEBOUNCE)
                .await;
            waku.update(cx, |waku, cx| {
                let Some(ui) = waku.surface_ui(&surface) else {
                    return;
                };
                if ui.work_item_debounce.get() != debounce {
                    return;
                }
                *ui.work_item_scheduled.borrow_mut() = None;
                waku.start_work_item_search(path, query, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Fire one `#` search: resolve the repo when unknown, query issues and
    /// pull requests in parallel, and — for an all-digit query — fill in the
    /// exact item `list --search` can miss. Everything runs on the background
    /// executor through the daemon; only the landing touches `self`.
    fn start_work_item_search(&mut self, path: PathBuf, query: String, cx: &mut Context<Self>) {
        let state = self.work_item_mentions.entry(path.clone()).or_default();
        let need_repo = !matches!(
            state.repo.as_ref(),
            Some((Some(_), _)) | Some((None, GitHubAvailability::Ready))
        );
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.requested_query = Some(query.clone());
        state.loading = true;
        cx.notify();
        let search = Some(query.trim().to_owned()).filter(|query| !query.is_empty());
        let number = query.trim().parse::<u64>().ok();
        let issues_client = waku_client::WorkspaceClient::new(self.daemon.client());
        let pulls_client = waku_client::WorkspaceClient::new(self.daemon.client());
        let repo_client = waku_client::WorkspaceClient::new(self.daemon.client());
        let issue_detail_client = waku_client::WorkspaceClient::new(self.daemon.client());
        let pr_detail_client = waku_client::WorkspaceClient::new(self.daemon.client());
        let cwd = path.clone();
        cx.spawn(async move |waku, cx| {
            let issues = {
                let cwd = cwd.clone();
                let search = search.clone();
                cx.background_executor().spawn(async move {
                    match issues_client.request(waku_client::WorkspaceOperation::ListIssues {
                        cwd,
                        state: WorkItemQueryState::All,
                        query: search,
                    }) {
                        Ok(waku_client::WorkspaceResult::Issues { entries }) => entries,
                        _ => None,
                    }
                })
            };
            let pull_requests = {
                let cwd = cwd.clone();
                let search = search.clone();
                cx.background_executor().spawn(async move {
                    match pulls_client.request(
                        waku_client::WorkspaceOperation::ListRepoPullRequests {
                            cwd,
                            state: WorkItemQueryState::All,
                            query: search,
                        },
                    ) {
                        Ok(waku_client::WorkspaceResult::PullRequests { entries }) => entries,
                        _ => None,
                    }
                })
            };
            let repo = need_repo.then(|| {
                let cwd = cwd.clone();
                cx.background_executor().spawn(async move {
                    match repo_client
                        .request(waku_client::WorkspaceOperation::ResolveGitHubRepo { cwd })
                    {
                        Ok(waku_client::WorkspaceResult::GitHubRepo { repo, availability }) => {
                            (repo, availability)
                        }
                        _ => (None, GitHubAvailability::Unavailable),
                    }
                })
            });
            let issues = issues.await;
            let pull_requests = pull_requests.await;
            let repo = match repo {
                Some(task) => Some(task.await),
                None => None,
            };
            // A digit query names a number, not a search term: `gh list
            // --search` does not promise a number match, so read the item
            // directly when neither list surfaced it.
            let mut exact = Vec::new();
            if let Some(number) = number {
                let listed = issues.iter().flatten().any(|issue| issue.number == number)
                    || pull_requests.iter().flatten().any(|pr| pr.number == number);
                if !listed {
                    let issue_task = {
                        let cwd = cwd.clone();
                        cx.background_executor().spawn(async move {
                            match issue_detail_client
                                .request(waku_client::WorkspaceOperation::GetIssue { cwd, number })
                            {
                                Ok(waku_client::WorkspaceResult::Issue {
                                    detail: Some(detail),
                                }) => Some(ComposerWorkItem::from_issue(detail.summary)),
                                _ => None,
                            }
                        })
                    };
                    let pr_task = {
                        let cwd = cwd.clone();
                        cx.background_executor().spawn(async move {
                            match pr_detail_client.request(
                                waku_client::WorkspaceOperation::GetPullRequest { cwd, number },
                            ) {
                                Ok(waku_client::WorkspaceResult::PullRequest {
                                    detail: Some(detail),
                                }) => Some(ComposerWorkItem::from_pull_request(detail.summary)),
                                _ => None,
                            }
                        })
                    };
                    exact.extend(issue_task.await);
                    exact.extend(pr_task.await);
                }
            }
            let merged = composer_complete::merge_work_items(
                issues.unwrap_or_default(),
                pull_requests.unwrap_or_default(),
                exact,
            );
            waku.update(cx, |waku, cx| {
                let Some(state) = waku.work_item_mentions.get_mut(&path) else {
                    return;
                };
                if state.generation != generation {
                    return;
                }
                if let Some(repo) = repo {
                    state.repo = Some(repo);
                }
                // A resolved non-GitHub repo keeps nothing — the rows would
                // be another host's items.
                let merged = match &state.repo {
                    Some((None, _)) => Vec::new(),
                    _ => merged,
                };
                for item in &merged {
                    state.known.insert(item.number, item.clone());
                }
                state.items = Rc::new(merged);
                state.items_query = query;
                state.loading = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The `#N` mentions in `content` resolved against the workspace's store —
    /// the chips a sent user bubble draws. Numbers the store never saw stay
    /// plain text; a chip promises a title and URL it cannot invent.
    pub(super) fn work_item_refs_for_content(
        &self,
        workspace: Option<&Path>,
        content: &str,
    ) -> Vec<ComposerWorkItem> {
        if !self.state.github.references_enabled || !content.contains('#') {
            return Vec::new();
        }
        let Some(state) = workspace.and_then(|path| self.work_item_mentions.get(path)) else {
            return Vec::new();
        };
        composer_complete::work_item_reference_numbers(content)
            .into_iter()
            .filter_map(|number| state.known.get(&number).cloned())
            .collect()
    }

    /// The popup, anchored above `surface`'s composer card, or `None` when
    /// idle.
    ///
    /// Reads only the prefetched indexes — discovery never runs on a frame.
    pub(super) fn render_composer_autocomplete_for(
        &self,
        surface: &composer::ComposerCard,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, bool)> {
        let ui = self.surface_ui(surface)?;
        let trigger = self.composer_trigger_for(surface, window, cx)?;
        self.schedule_work_item_search(surface, &trigger, cx);
        if trigger.kind == TriggerKind::File {
            self.schedule_transcript_mentions(surface, cx);
        }
        // The bucket and memory-file pools are lazily fetched: one pull
        // each per boss the first time a boss surface's mention list draws.
        if trigger.kind == TriggerKind::File
            && let Some(key) = self.surface_boss_key(surface)
        {
            self.ensure_boss_buckets(key, cx);
            self.ensure_boss_memory_files(key, cx);
        }
        let rows = self.autocomplete_rows_for(surface, &trigger);
        let (loading, hint) = match trigger.kind {
            TriggerKind::Command => (self.surface_commands_loading(surface), None),
            TriggerKind::File => (
                self.surface_files_loading(surface)
                    || self.surface_commands_loading(surface)
                    || !ui.transcript_mentions_ready.get(),
                None,
            ),
            TriggerKind::WorkItem => {
                let workspace = self.surface_workspace(surface);
                let state = workspace.and_then(|path| self.work_item_mentions.get(path));
                let hint = if workspace.is_none() {
                    // A projectless session has no remote to search.
                    Some(tr!("github.not_a_repo"))
                } else {
                    state.and_then(|state| match &state.repo {
                        Some((None, availability)) => Some(match availability {
                            GitHubAvailability::MissingCli => tr!("github.install_gh"),
                            GitHubAvailability::Unauthenticated => tr!("github.auth_gh"),
                            GitHubAvailability::Ready => tr!("github.not_a_repo"),
                            GitHubAvailability::Unavailable => tr!("github.unavailable"),
                        }),
                        _ => None,
                    })
                };
                // No state yet means the first search has not landed; the
                // popup reads as loading until it (or the hint) does.
                (
                    hint.is_none() && state.map_or(true, |state| state.loading),
                    hint,
                )
            }
        };
        if rows.is_empty() && !loading && hint.is_none() {
            return None;
        }
        // The probe records during paint, so the first frame a composer ever
        // draws has no bounds yet; the popup appears one frame later.
        let card_bounds = ui.card_bounds.get()?;
        let theme = Theme::current(cx);
        let highlight = ui.highlight.get().min(rows.len().saturating_sub(1));

        let mut list = div()
            .id("composer-autocomplete-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&ui.scroll)
            .p(px(4.0));
        if rows.is_empty() {
            let row = div()
                .h(px(30.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(sp(12.5))
                .text_color(theme.text_tertiary);
            list = list.child(match hint {
                // Not a GitHub repo (or no working `gh`): say why instead of
                // spinning forever.
                Some(hint) => row
                    .child(icon("icons/github.svg", 12.0, theme.text_tertiary))
                    .child(hint),
                None => row
                    .child(crate::ui::motion::spin(icon(
                        "icons/loader-circle.svg",
                        12.0,
                        theme.text_tertiary,
                    )))
                    .child(tr!("composer.loading_suggestions")),
            });
        } else {
            for (index, row) in rows.iter().enumerate() {
                list =
                    list.child(self.render_autocomplete_row(
                        surface, index, row, highlight, &theme, window, cx,
                    ));
            }
        }

        // A parked queue card sits flush on the composer card's top edge —
        // anchor above it so the popup clears the queued rows instead of
        // covering them. Big Picture remounts the composer without a queue
        // card, and the probe's last write stays parked in the cell, so the
        // overlay reads the composer card alone.
        let anchor_top = if self.big_picture.is_open() {
            None
        } else {
            ui.queue_bounds.get().map(|bounds| bounds.origin.y)
        };
        let anchor = point(
            card_bounds.origin.x,
            anchor_top.unwrap_or(card_bounds.origin.y) - px(6.0),
        );
        let dismiss_surface = surface.clone();
        Some((
            deferred(
                anchored()
                    .position(anchor)
                    .anchor(Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(8.0))
                    .child(motion::surface_enter(
                        "composer-autocomplete-enter",
                        div()
                            .occlude()
                            .w(card_bounds.size.width)
                            .max_h(px(302.0))
                            .rounded(px(13.0))
                            .border(hairline())
                            .border_color(theme.border_subtle)
                            .bg(theme.raised)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                this.dismiss_autocomplete(&dismiss_surface, cx);
                            }))
                            .child(list),
                    )),
            )
            .with_priority(crate::ui::menu::MENU_PAINT_PRIORITY)
            .into_any_element(),
            !rows.is_empty(),
        ))
    }

    fn render_autocomplete_row(
        &self,
        surface: &composer::ComposerCard,
        index: usize,
        row: &AutocompleteRow,
        highlight: usize,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let highlighted = highlight == index;
        let font = window.text_style().font();
        let surface = surface.clone();
        let base = div()
            .id(index)
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_default()
            .when(highlighted, |element| element.bg(theme.overlay_strong))
            .hover(|element| element.bg(theme.overlay))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.accept_autocomplete(&surface, Some(index), window, cx);
                }),
            );
        match row {
            AutocompleteRow::Command(scored) => {
                let command = &scored.item;
                let composer_text = composer_complete::command_composer_text(command);
                let icon_path = if command.scope == composer_complete::CommandScope::Skill {
                    "icons/sparkle.svg"
                } else {
                    "icons/command.svg"
                };
                // Positions index the bare name; the drawn sigil shifts every
                // byte range right by one.
                let name_ranges = highlight_byte_ranges(&command.name, &scored.positions, 0)
                    .into_iter()
                    .map(|range| range.start + 1..range.end + 1)
                    .collect();
                let mut name_font = font.clone();
                name_font.weight = FontWeight::MEDIUM;
                base.child(icon(icon_path, 12.0, theme.text_tertiary))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(260.0))
                            .truncate()
                            .text_size(sp(12.5))
                            .child(matched_text(
                                composer_text,
                                name_ranges,
                                theme.text,
                                theme.accent,
                                name_font,
                            )),
                    )
                    .when_some(command.argument_hint.clone(), |element, hint| {
                        element.child(
                            div()
                                .flex_none()
                                .text_size(sp(12.5))
                                .text_color(theme.text_ghost)
                                .child(hint),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text_tertiary)
                            .child(SharedString::from(command.description.clone())),
                    )
                    .child(
                        div()
                            .h(px(18.0))
                            .px(px(5.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .border(hairline())
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .text_size(sp(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_tertiary)
                            .child(command.scope.label()),
                    )
                    .into_any_element()
            }
            AutocompleteRow::Session(scored) => {
                let session = &scored.item;
                // The row's face matches the sidebar's: the seeded avatar a
                // boss-owned session wears, the planning session's compass,
                // a plain task's chat glyph.
                let glyph: AnyElement = if session.planning {
                    icon(crate::input::ATOM_PLANNING_ICON, 14.0, theme.text_tertiary)
                        .into_any_element()
                } else if let Some(identity) = session.identity.as_ref() {
                    self.boss_avatar(identity, 16.0, cx)
                } else {
                    icon("icons/chat.svg", 14.0, theme.text_tertiary).into_any_element()
                };
                base.gap(px(10.0))
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(glyph),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(300.0))
                            .truncate()
                            .text_size(sp(12.5))
                            .child(matched_text(
                                session.title.to_string(),
                                highlight_byte_ranges(&session.title, &scored.positions, 0),
                                theme.text,
                                theme.accent,
                                font.clone(),
                            )),
                    )
                    .when(!session.project.is_empty(), |element| {
                        element.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(sp(12.5))
                                .text_color(theme.text_ghost)
                                .child(session.project.clone()),
                        )
                    })
                    .into_any_element()
            }
            AutocompleteRow::Ref(scored) => {
                let reference = &scored.item;
                base.gap(px(10.0))
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(
                                crate::input::atom_ref_icon(reference.kind),
                                14.0,
                                theme.text_tertiary,
                            )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(300.0))
                            .truncate()
                            .text_size(sp(12.5))
                            .child(matched_text(
                                reference.name.to_string(),
                                highlight_byte_ranges(&reference.name, &scored.positions, 0),
                                theme.text,
                                theme.accent,
                                font.clone(),
                            )),
                    )
                    .when(!reference.detail.is_empty(), |element| {
                        element.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(sp(12.5))
                                .text_color(theme.text_ghost)
                                .child(reference.detail.clone()),
                        )
                    })
                    .into_any_element()
            }
            AutocompleteRow::File(scored) => {
                let file = &scored.item;
                // The row draws basename then directory, but the positions
                // index the full path — each segment recovers its own ranges.
                // A directory's trailing slash stays with the basename, so a
                // match on it still paints.
                let trimmed_len = file.path.trim_end_matches('/').len();
                let name_start = file.path[..trimmed_len]
                    .rfind('/')
                    .map_or(0, |index| index + 1);
                let name = &file.path[name_start..];
                let parent = &file.path[..name_start.saturating_sub(1)];
                let name_char_offset = file.path[..name_start].chars().count();
                let icon_path = if file.is_dir {
                    "icons/folder.svg"
                } else {
                    super::right_panel::file_icon_for_path(&file.path)
                };
                base.child(icon(icon_path, 13.0, theme.text_tertiary))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(300.0))
                            .truncate()
                            .text_size(sp(12.5))
                            .child(matched_text(
                                name.to_owned(),
                                highlight_byte_ranges(name, &scored.positions, name_char_offset),
                                theme.text,
                                theme.accent,
                                font.clone(),
                            )),
                    )
                    .when(!parent.is_empty(), |element| {
                        element.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(sp(12.5))
                                .child(matched_text(
                                    parent.to_owned(),
                                    highlight_byte_ranges(parent, &scored.positions, 0),
                                    theme.text_ghost,
                                    theme.accent,
                                    font,
                                )),
                        )
                    })
                    .into_any_element()
            }
            AutocompleteRow::WorkItem(scored) => {
                let item = &scored.item;
                // The glyph pair distinguishes issue from pull request and
                // state — color only reinforces it, matching the sidebar
                // badge's accessibility rule.
                let (icon_path, icon_color, state_label) = match item.kind {
                    WorkItemKind::Issue => {
                        let state = match item.state {
                            ComposerWorkItemState::Closed => sidebar::SidebarIssueState::Closed,
                            ComposerWorkItemState::NotPlanned => {
                                sidebar::SidebarIssueState::NotPlanned
                            }
                            _ => sidebar::SidebarIssueState::Open,
                        };
                        (
                            sidebar::sidebar_issue_icon(state),
                            sidebar::sidebar_issue_color(theme, state),
                            sidebar::sidebar_issue_state_label(state),
                        )
                    }
                    WorkItemKind::PullRequest => {
                        let state = match item.state {
                            ComposerWorkItemState::Open | ComposerWorkItemState::NotPlanned => {
                                sidebar::SidebarPullRequestState::Open
                            }
                            ComposerWorkItemState::Draft => sidebar::SidebarPullRequestState::Draft,
                            ComposerWorkItemState::Merged => {
                                sidebar::SidebarPullRequestState::Merged
                            }
                            ComposerWorkItemState::Closed => {
                                sidebar::SidebarPullRequestState::Closed
                            }
                        };
                        (
                            sidebar::sidebar_pull_request_icon(state),
                            sidebar::sidebar_pull_request_color(theme, state),
                            sidebar::sidebar_pull_request_state_label(state),
                        )
                    }
                };
                let number_text = format!("#{}", item.number);
                let title_char_offset = item.candidate_title_offset();
                let mut number_font = font.clone();
                number_font.weight = FontWeight::MEDIUM;
                base.child(icon(icon_path, 12.0, icon_color))
                    .child(
                        div().flex_none().text_size(sp(12.5)).child(matched_text(
                            number_text,
                            highlight_byte_ranges(&item.candidate(), &scored.positions, 0)
                                .into_iter()
                                .filter(|range| range.start <= item.candidate_title_offset())
                                .collect(),
                            theme.text,
                            theme.accent,
                            number_font,
                        )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(sp(12.5))
                            .text_color(theme.text_secondary)
                            .child(matched_text(
                                item.title.clone(),
                                highlight_byte_ranges(
                                    &item.title,
                                    &scored.positions,
                                    title_char_offset,
                                ),
                                theme.text_secondary,
                                theme.accent,
                                font.clone(),
                            )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(sp(12.5))
                            .text_color(theme.text_ghost)
                            .child(item.author.clone().unwrap_or_else(|| state_label)),
                    )
                    .into_any_element()
            }
        }
    }
}

/// Text with the fuzzy-matched byte ranges lifted to the accent colour and a
/// semibold weight, the runs tiling the string exactly. `ranges` are sorted
/// and non-overlapping, as [`highlight_byte_ranges`] returns them.
pub(super) fn matched_text(
    text: String,
    ranges: Vec<std::ops::Range<usize>>,
    base_color: Hsla,
    accent: Hsla,
    font: Font,
) -> StyledText {
    // A step above either base weight in these rows — regular file paths and
    // medium command names both read as "a bit bolder", not shouting.
    let mut accent_font = font.clone();
    accent_font.weight = FontWeight::SEMIBOLD;
    let run = |len: usize, font: Font, color: Hsla| TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut cursor = 0;
    for range in ranges {
        if range.start > cursor {
            runs.push(run(range.start - cursor, font.clone(), base_color));
        }
        runs.push(run(range.len(), accent_font.clone(), accent));
        cursor = range.end;
    }
    if cursor < text.len() {
        runs.push(run(text.len() - cursor, font.clone(), base_color));
    }
    StyledText::new(text).with_runs(runs)
}

/// The probe recording the composer card's bounds for the popup's anchor.
/// `inset_0` so it reports the border box, not the padded content box.
pub(super) fn composer_card_bounds_probe(
    cell: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> impl IntoElement {
    canvas(
        move |bounds: Bounds<Pixels>, _, _| cell.set(Some(bounds)),
        |_, _, _, _| (),
    )
    .absolute()
    .inset_0()
}
