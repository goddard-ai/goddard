//! Daemon-owned task storage plus desktop preference/state serialization.
//!
//! Sessions and projects live in SQLite (`app.db`), app-managed UI state in
//! `state.json`, desktop preferences in `temp/app.json` for Debug or
//! `~/.goddard/app.json` for Release, daemon preferences in
//! `~/.goddard/settings.json`, and binary payloads in [`crate::blob_store`].
//! Of the configuration documents, only the desktop file is written here;
//! daemon settings cross the RPC boundary and are persisted by `goddard-daemon`.
//!
//! A save writes only the rows whose contents changed, so a streaming turn
//! costs a few kilobytes no matter how much history exists. Fields the sidebar
//! sorts on are promoted to columns so listing sessions never has to
//! deserialize a transcript. The schema is defined in `db/schema.ts` and
//! applied by [`apply_migrations`].

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};
use waku_base::persistence_metrics::WriteMeasurement;

use parking_lot::Mutex;
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::blob_store::BlobStore;
use crate::i18n::AppLanguage;
use crate::identity::DATA_DIRECTORY_NAME;
use crate::model::{
    AgentSession, Checkpoint, CheckpointStatus, ConfigActivation, FavoriteModel, Message,
    MessageAtom, MessageAttachment, MessageRole, Project, ProviderKind, ReportTrigger,
    RuntimeEventCursor, RuntimeMode, SessionPlanning, SessionWorkspace, TaskWorkActivity,
    TranscriptBlock, TranscriptNotice,
};
use crate::theme::ThemeSettings;
use crate::transcript_index::{
    ACTIVITY_FINGERPRINT_CACHE_BYTES, ActivityFingerprints, FlatEntry, StoredTranscriptIndex,
    ToolTextComparison, flatten_transcript, write_transcript_index,
};
use waku_protocol::TurnCheckpointIdentity;
use waku_protocol::computer_use::ComputerAppGrant;
use waku_protocol::custom_commands::CustomCommand;
pub use waku_protocol::persistence::{
    ComposerDraft, ComposerDraftAttachment, ComposerDraftChange, ComposerDraftKey,
    ComposerDraftTarget, ComposerDrafts, HistoryMessageMatch, SessionMessageMatch,
    SessionMessageSearchScope,
};
use waku_protocol::persistence::{SessionMessageSearchQuery, parse_session_message_search};
use waku_protocol::transcript::{
    TranscriptFindRequest, TranscriptFindResult, TranscriptPayload, TranscriptPayloadField,
    TranscriptWindow, TranscriptWindowTarget,
};

const STATE_VERSION: u32 = 5;
const APP_STATE_VERSION: u32 = 1;
const COMPOSER_DRAFTS_FILENAME: &str = "composer-drafts.json";
/// Uploading a blob and committing the reference are separate operations. A
/// sweep may reclaim abandoned payloads, but never ones a client could still
/// be handing off to a draft or task save.
const ASSET_SWEEP_GRACE_PERIOD: Duration = Duration::from_secs(60 * 60);

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 252.0;
pub const DEFAULT_RIGHT_PANEL_WIDTH: f32 = 460.0;

fn default_sidebar_visibility() -> bool {
    true
}

fn default_right_panel_visibility() -> bool {
    false
}

fn default_computer_use_enabled() -> bool {
    false
}

/// Experiments default on in development builds (`bun run dev`); release
/// builds keep them opt-in. An explicit `false` in the file wins either way.
fn default_experiment_enabled() -> bool {
    cfg!(debug_assertions)
}

fn default_boss_rotation_threshold() -> f64 {
    0.75
}

fn default_employee_chat_search_days() -> u32 {
    waku_protocol::settings::DEFAULT_EMPLOYEE_CHAT_SEARCH_DAYS
}

fn default_analytics_enabled() -> bool {
    true
}

fn default_agent_settings_enabled() -> bool {
    true
}

fn default_provider() -> ProviderKind {
    ProviderKind::Codex
}

fn default_sidebar_width() -> f32 {
    DEFAULT_SIDEBAR_WIDTH
}

fn default_right_panel_width() -> f32 {
    DEFAULT_RIGHT_PANEL_WIDTH
}

/// Explicit trait choices remembered for one provider model.
///
/// Reasoning effort and service tier are model capabilities, so their option
/// ids must not leak into another provider merely because that provider uses
/// the same strings. Keeping the key beside the values lets the model picker
/// restore them when the user returns to the model that owns them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RememberedModelTraits {
    provider: ProviderKind,
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window: Option<String>,
}

/// A model+effort selection a session was actually started with, most recent
/// first. The model picker reads list position as the recency rank.
///
/// `fast` is a remembered flag, not part of the entry's identity: starting a
/// session with `model-effort` and later `model-effort-fast` updates the same
/// slot rather than occupying two, so only the most recently used variant of
/// an effort ever carries the rank.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RecentModelUse {
    pub provider: ProviderKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub fast: bool,
    pub used_at: u64,
}

/// How many selections the picker keeps in its recent section.
const RECENT_MODEL_USES_LIMIT: usize = 32;

/// Small, independently persisted composer state.
///
/// Session storage intentionally excludes blank sessions. Keeping drafts in a
/// separate atomic JSON document preserves that lifecycle and also lets the
/// app debounce writes onto the background executor without cloning the
/// transcript database state.
#[derive(Clone)]
pub struct ComposerDraftStore {
    path: PathBuf,
    latest_write: Arc<Mutex<u64>>,
}

impl ComposerDraftStore {
    pub fn for_state_path(state_path: &Path) -> Self {
        let directory = state_path.parent().unwrap_or_else(|| Path::new("."));
        Self {
            path: directory.join(COMPOSER_DRAFTS_FILENAME),
            latest_write: Arc::new(Mutex::new(0)),
        }
    }

    pub fn load(&self) -> io::Result<ComposerDrafts> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ComposerDrafts::default());
            }
            Err(error) => return Err(error),
        };
        serde_json::from_slice(&bytes).map_err(to_io_error)
    }

    /// Write a complete snapshot atomically. Older background jobs become
    /// no-ops if a newer generation reached the store first.
    pub fn save(&self, drafts: ComposerDrafts, generation: u64) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(&drafts).map_err(to_io_error)?;
        let mut latest_write = self.latest_write.lock();
        if generation < *latest_write {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, &self.path)?;
        *latest_write = generation;
        Ok(())
    }

    /// Apply only the drafts a client actually changed. The mutation and
    /// atomic file replacement share the same lock as legacy snapshot writes,
    /// so concurrent clients cannot clobber unrelated draft keys.
    pub fn apply_changes(&self, changes: Vec<ComposerDraftChange>) -> io::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let mut latest_write = self.latest_write.lock();
        let mut drafts = self.load()?;
        let mut changed = false;
        for change in changes {
            let key = ComposerDraftKey::from(change.target);
            changed |= match change.draft {
                Some(draft) => drafts.set(key, draft),
                None => drafts.remove(key),
            };
        }
        if !changed {
            return Ok(());
        }
        let data = serde_json::to_vec_pretty(&drafts).map_err(to_io_error)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, &self.path)?;
        *latest_write = latest_write.saturating_add(1);
        Ok(())
    }

    /// Re-key one draft under the same mutation lock `apply_changes` uses.
    /// Boss rotation retires a chat's session id; its unsent draft belongs
    /// to the replacement session, not the archived row. An occupied
    /// destination keeps its own draft and the source stays parked, matching
    /// [`ComposerDrafts::move_to_empty`].
    pub fn move_draft(
        &self,
        source: ComposerDraftKey,
        destination: ComposerDraftKey,
    ) -> io::Result<()> {
        let mut latest_write = self.latest_write.lock();
        let mut drafts = self.load()?;
        if !drafts.move_to_empty(source, destination) {
            return Ok(());
        }
        let data = serde_json::to_vec_pretty(&drafts).map_err(to_io_error)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, &self.path)?;
        *latest_write = latest_write.saturating_add(1);
        Ok(())
    }
}

/// Desktop-owned, user-editable configuration.
///
/// This deliberately excludes navigation, panel geometry, and other values
/// that the app changes as a side effect of ordinary use. Both builds keep it
/// at `~/.goddard/app.json` without exposing app-managed state or daemon-owned
/// provider policy.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct AppSettings {
    pub analytics_enabled: bool,
    pub favorite_models: Vec<FavoriteModel>,
    pub theme: ThemeSettings,
    pub language: AppLanguage,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            analytics_enabled: default_analytics_enabled(),
            favorite_models: Vec::new(),
            theme: ThemeSettings::default(),
            language: AppLanguage::default(),
        }
    }
}

/// App-managed state that should never appear in the user settings file.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct AppState {
    app_state_version: u32,
    /// Random installation-scoped analytics identity. It is deliberately
    /// unrelated to provider accounts, projects, or session content.
    #[serde(default = "Uuid::new_v4")]
    analytics_id: Uuid,
    #[serde(default)]
    selected_project: Option<Uuid>,
    #[serde(default)]
    selected_session: Option<Uuid>,
    #[serde(default = "default_provider")]
    last_provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_context_window: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remembered_model_traits: Vec<RememberedModelTraits>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_model_uses: Vec<RecentModelUse>,
    #[serde(default = "default_sidebar_visibility")]
    sidebar_visible: bool,
    #[serde(default = "default_right_panel_visibility")]
    right_panel_visible: bool,
    #[serde(default = "default_sidebar_width")]
    sidebar_width: f32,
    #[serde(default = "default_right_panel_width")]
    right_panel_width: f32,
}

/// The complete in-memory model hydrated from settings, app state, and SQLite.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PersistedState {
    pub version: u32,
    /// Random installation-scoped analytics identity. See [`AppState`].
    #[serde(default = "Uuid::new_v4")]
    pub analytics_id: Uuid,
    #[serde(default = "default_analytics_enabled")]
    pub analytics_enabled: bool,
    pub projects: Vec<Project>,
    pub sessions: Vec<AgentSession>,
    pub selected_project: Option<Uuid>,
    pub selected_session: Option<Uuid>,
    pub last_provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_context_window: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remembered_model_traits: Vec<RememberedModelTraits>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_model_uses: Vec<RecentModelUse>,
    #[serde(default)]
    pub favorite_models: Vec<FavoriteModel>,
    #[serde(default)]
    pub theme: ThemeSettings,
    #[serde(default)]
    pub language: AppLanguage,
    #[serde(default = "default_sidebar_visibility")]
    pub sidebar_visible: bool,
    #[serde(default = "default_right_panel_visibility")]
    pub right_panel_visible: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_right_panel_width")]
    pub right_panel_width: f32,
    #[serde(default = "default_computer_use_enabled")]
    pub computer_use_enabled: bool,
    /// Experimental opt-in gating Computer Use entirely, mirrored from the
    /// settings document. Off in release builds unless the user turns it on.
    #[serde(default = "default_experiment_enabled")]
    pub computer_use_experiment_enabled: bool,
    #[serde(default)]
    pub computer_use_allowed_apps: Vec<ComputerAppGrant>,
    /// Providers switched off for new sessions in the Providers settings.
    #[serde(default)]
    pub disabled_providers: Vec<ProviderKind>,
    /// Per-provider binary overrides from the Providers settings; empty means
    /// detect from PATH.
    #[serde(default)]
    pub provider_binary_overrides: HashMap<ProviderKind, String>,
    /// Whether agent harnesses may create and prompt other tasks through
    /// their scoped credentials. Defaults off.
    #[serde(default)]
    pub agent_tools_enabled: bool,
    /// Whether agent harnesses may write the user-facing settings surface —
    /// custom commands — through their scoped credentials. Defaults on.
    #[serde(default = "default_agent_settings_enabled")]
    pub agent_settings_enabled: bool,
    /// Whether the daemon's host refuses sleep so remote clients stay
    /// reachable, mirrored from the settings document.
    #[serde(default)]
    pub keep_awake: bool,
    /// Daemon-owned custom commands mirrored from the settings document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_commands: Vec<CustomCommand>,
    /// Experimental: whether sessions get named subagents injected, mirrored
    /// from the settings document.
    #[serde(default = "default_experiment_enabled")]
    pub subagents_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub boss_experiment_enabled: bool,
    /// Counsel experiment flag mirrored from daemon settings. Counsel rides
    /// on the Boss experiment — both flags must be on — and unlike Boss it
    /// defaults off in every build, development included.
    #[serde(default)]
    pub counsel_experiment_enabled: bool,
    /// Boss rotation policy mirrored from daemon settings.
    #[serde(default)]
    pub boss_rotation_disabled: bool,
    #[serde(default = "default_boss_rotation_threshold")]
    pub boss_rotation_context_threshold: f64,
    /// Employee-chat search window (days) mirrored from daemon settings.
    #[serde(default = "default_employee_chat_search_days")]
    pub employee_chat_search_days: u32,
    /// Experimental cross-session composer draft setting mirrored from daemon
    /// settings.
    #[serde(default = "default_experiment_enabled")]
    pub composer_drafts_experiment_enabled: bool,
    /// Per-provider model for background title rewrites, mirrored from daemon settings.
    #[serde(skip)]
    pub title_models: BTreeMap<ProviderKind, String>,
    /// Hosted evaluation-model settings mirrored from the settings document.
    /// Kept out of the on-disk state deliberately: the credential-bearing
    /// document is the daemon's `settings.json`, and this copy exists so the
    /// settings surface can read and edit it without duplicating secrets.
    #[serde(skip)]
    pub eval: Option<waku_protocol::eval::EvalSettings>,
    /// The inference-provider section mirrored from the settings document —
    /// credential flags and non-secret config; credentials themselves live
    /// in the daemon's secret store.
    #[serde(skip)]
    pub inference: std::collections::BTreeMap<
        waku_protocol::inference::InferenceProvider,
        waku_protocol::inference::InferenceProviderSettings,
    >,
    /// The user's class-level routing map (provider/model/effort per task
    /// class), mirrored from the settings document.
    #[serde(skip)]
    pub route_classes: waku_protocol::routing::RouteClassMap,
    /// Per-provider class maps bounding mid-session model moves, mirrored
    /// from the settings document.
    #[serde(skip)]
    pub provider_route_classes: waku_protocol::routing::ProviderRouteClassMap,
    /// Unknown daemon settings survive edits made by this desktop version.
    #[serde(skip)]
    daemon_settings_extra: BTreeMap<String, serde_json::Value>,
    /// Sessions changed since the last save.
    ///
    /// The app knows what it touched, so it says so rather than making the
    /// store rediscover it. Every `&mut AgentSession` is handed out by
    /// [`Self::session_mut`], which records the id here; a save then writes
    /// exactly these rows instead of re-serializing the whole history to work
    /// out what moved.
    #[serde(skip)]
    dirty_sessions: HashSet<Uuid>,
}

impl PersistedState {
    /// The only way to get a mutable session. Marks it for the next save.
    pub fn session_mut(&mut self, id: Uuid) -> Option<&mut AgentSession> {
        let session = self.sessions.iter_mut().find(|session| session.id == id)?;
        self.dirty_sessions.insert(id);
        Some(session)
    }

    /// Records a session as changed without borrowing it, for the few paths
    /// that mutate through a slice or add a session outright.
    pub fn mark_session_dirty(&mut self, id: Uuid) {
        self.dirty_sessions.insert(id);
    }

    /// Drops the given dirty marks, for a save that claimed them into a
    /// snapshot. A session re-dirtied afterwards keeps its flag.
    pub fn unmark_sessions_dirty(&mut self, ids: &HashSet<Uuid>) {
        self.dirty_sessions.retain(|id| !ids.contains(id));
    }

    /// Whether the next save batch will include this session's changes.
    pub fn is_session_dirty(&self, id: Uuid) -> bool {
        self.dirty_sessions.contains(&id)
    }

    pub fn push_session(&mut self, session: AgentSession) {
        self.dirty_sessions.insert(session.id);
        self.sessions.push(session);
    }

    /// Frees the resident transcripts of hydrated sessions that are persisted,
    /// unmodified, and not among the newest `keep` by `updated_at`.
    ///
    /// A daemon serving a long-lived agent session may otherwise adopt the
    /// full transcript of every session its clients have ever touched and hold
    /// them all in memory until it restarts. Hydration is a pure cache — every
    /// consumer reloads from the store when `detail_loaded` is false — so the
    /// daemon keeps only a small recency window resident. Pinned sessions
    /// (live runtimes) and dirty sessions (unsaved work) are never released.
    /// Incognito sessions are never released either: nothing on disk could
    /// restore them, so a release would silently drop the live transcript.
    ///
    /// Returns the number of transcripts released.
    pub fn trim_idle_transcripts(&mut self, pinned: &HashSet<Uuid>, keep: usize) -> usize {
        let mut candidates = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let has_transcript = !(session.messages.is_empty()
                    && session.transcript_blocks.is_empty()
                    && session.turns.is_empty()
                    && session.queued_messages.is_empty());
                if session.detail_loaded
                    && has_transcript
                    && !session.incognito
                    && !self.dirty_sessions.contains(&session.id)
                    && !pinned.contains(&session.id)
                {
                    Some((index, session.updated_at))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if candidates.len() <= keep {
            return 0;
        }
        // Newest by `updated_at` first; stable order keeps ties deterministic.
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut released = 0;
        for (index, _) in candidates.into_iter().skip(keep) {
            self.sessions[index].release_transcript();
            released += 1;
        }
        released
    }

    pub fn empty() -> Self {
        Self {
            version: STATE_VERSION,
            analytics_id: Uuid::new_v4(),
            analytics_enabled: true,
            projects: Vec::new(),
            sessions: Vec::new(),
            selected_project: None,
            selected_session: None,
            last_provider: ProviderKind::Codex,
            last_model: None,
            last_reasoning_effort: None,
            last_service_tier: None,
            last_context_window: None,
            remembered_model_traits: Vec::new(),
            recent_model_uses: Vec::new(),
            favorite_models: Vec::new(),
            theme: ThemeSettings::default(),
            language: AppLanguage::default(),
            sidebar_visible: true,
            right_panel_visible: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            right_panel_width: DEFAULT_RIGHT_PANEL_WIDTH,
            computer_use_enabled: false,
            computer_use_experiment_enabled: default_experiment_enabled(),
            computer_use_allowed_apps: Vec::new(),
            disabled_providers: Vec::new(),
            provider_binary_overrides: HashMap::new(),
            agent_tools_enabled: false,
            agent_settings_enabled: true,
            keep_awake: false,
            custom_commands: Vec::new(),
            subagents_enabled: default_experiment_enabled(),
            boss_experiment_enabled: default_experiment_enabled(),
            counsel_experiment_enabled: false,
            boss_rotation_disabled: false,
            boss_rotation_context_threshold: 0.75,
            employee_chat_search_days: default_employee_chat_search_days(),
            composer_drafts_experiment_enabled: default_experiment_enabled(),
            title_models: Default::default(),
            eval: None,
            inference: Default::default(),
            route_classes: Default::default(),
            provider_route_classes: Default::default(),
            daemon_settings_extra: BTreeMap::new(),
            dirty_sessions: HashSet::new(),
        }
    }

    pub fn fresh(cwd: PathBuf) -> Self {
        let project = Project::from_path(cwd);
        let session = AgentSession::new(project.id, ProviderKind::Codex);
        Self {
            selected_project: Some(project.id),
            selected_session: Some(session.id),
            projects: vec![project],
            sessions: vec![session],
            ..Self::empty()
        }
    }

    pub fn new_session(&self, project_id: Uuid, provider: ProviderKind) -> AgentSession {
        let mut session = AgentSession::new(project_id, provider);
        if provider == self.last_provider {
            session.model.clone_from(&self.last_model);
            session
                .reasoning_effort
                .clone_from(&self.last_reasoning_effort);
            session.service_tier.clone_from(&self.last_service_tier);
            session.context_window.clone_from(&self.last_context_window);
        }
        session
    }

    pub fn remember_model_traits(
        &mut self,
        provider: ProviderKind,
        model: &str,
        reasoning_effort: Option<String>,
        service_tier: Option<String>,
        context_window: Option<String>,
    ) {
        let existing = self
            .remembered_model_traits
            .iter()
            .position(|traits| traits.provider == provider && traits.model == model);
        if reasoning_effort.is_none() && service_tier.is_none() && context_window.is_none() {
            if let Some(index) = existing {
                self.remembered_model_traits.remove(index);
            }
            return;
        }
        if let Some(index) = existing {
            let traits = &mut self.remembered_model_traits[index];
            traits.reasoning_effort = reasoning_effort;
            traits.service_tier = service_tier;
            traits.context_window = context_window;
        } else {
            self.remembered_model_traits.push(RememberedModelTraits {
                provider,
                model: model.to_owned(),
                reasoning_effort,
                service_tier,
                context_window,
            });
        }
    }

    pub fn model_traits_for(
        &self,
        provider: ProviderKind,
        model: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        self.remembered_model_traits
            .iter()
            .find(|traits| traits.provider == provider && traits.model == model)
            .map(|traits| {
                (
                    traits.reasoning_effort.clone(),
                    traits.service_tier.clone(),
                    traits.context_window.clone(),
                )
            })
            .unwrap_or_default()
    }

    /// Moves `provider`/`model`/`effort` to the front of the recent list. The
    /// fast flag keys nothing — a rerun of the same selection on the other
    /// tier replaces the entry in place, so one effort slot ever holds rank.
    pub fn record_model_use(
        &mut self,
        provider: ProviderKind,
        model: &str,
        effort: Option<String>,
        fast: bool,
    ) {
        if let Some(index) = self.recent_model_uses.iter().position(|use_| {
            use_.provider == provider && use_.model == model && use_.effort == effort
        }) {
            self.recent_model_uses.remove(index);
        }
        self.recent_model_uses.insert(
            0,
            RecentModelUse {
                provider,
                model: model.to_owned(),
                effort,
                fast,
                used_at: crate::model::unix_time(),
            },
        );
        self.recent_model_uses.truncate(RECENT_MODEL_USES_LIMIT);
    }

    /// The row's recency rank, when this exact selection — fast flag included —
    /// is the variant last started. The sibling tier carries no rank, so only
    /// one of `effort` and `effort-fast` ever sorts into the recent section.
    pub fn recent_model_rank(
        &self,
        provider: ProviderKind,
        model: &str,
        effort: Option<&str>,
        fast: bool,
    ) -> Option<usize> {
        self.recent_model_uses.iter().position(|use_| {
            use_.provider == provider
                && use_.model == model
                && use_.effort.as_deref() == effort
                && use_.fast == fast
        })
    }

    fn app_settings(&self) -> AppSettings {
        AppSettings {
            analytics_enabled: self.analytics_enabled,
            favorite_models: self.favorite_models.clone(),
            theme: self.theme,
            language: self.language,
        }
    }

    pub fn daemon_settings(&self) -> crate::DaemonSettings {
        crate::DaemonSettings {
            computer_use_enabled: self.computer_use_enabled,
            computer_use_experiment_enabled: self.computer_use_experiment_enabled,
            computer_use_allowed_apps: self.computer_use_allowed_apps.clone(),
            disabled_providers: self.disabled_providers.clone(),
            provider_binary_overrides: self.provider_binary_overrides.clone(),
            agent_tools_enabled: self.agent_tools_enabled,
            agent_settings_enabled: self.agent_settings_enabled,
            keep_awake: self.keep_awake,
            custom_commands: self.custom_commands.clone(),
            subagents_enabled: self.subagents_enabled,
            boss_experiment_enabled: self.boss_experiment_enabled,
            counsel_experiment_enabled: self.counsel_experiment_enabled,
            boss_rotation_disabled: self.boss_rotation_disabled,
            boss_rotation_context_threshold: self.boss_rotation_context_threshold,
            employee_chat_search_days: self.employee_chat_search_days,
            composer_drafts_experiment_enabled: self.composer_drafts_experiment_enabled,
            title_models: self.title_models.clone(),
            eval: self.eval.clone(),
            inference: self.inference.clone(),
            route_classes: self.route_classes.clone(),
            provider_route_classes: self.provider_route_classes.clone(),
            auto_prompts: Vec::new(),
            // Integrations postdate the legacy combined document; defaults
            // are the correct migration (on in dev builds, opt-in in release).
            integrations_enabled: cfg!(debug_assertions),
            integrations: Vec::new(),
            integrations_proxy_token: String::new(),
            mcp_servers: Vec::new(),
            // The sandbox experiment postdates the document the same way.
            sandbox_experiment_enabled: cfg!(debug_assertions),
            sandbox_default_enabled: false,
            // The wireframes experiment postdates it too.
            wireframes_experiment_enabled: cfg!(debug_assertions),
            // Idle eviction postdates it too; absent means the default.
            runtime_idle_timeout_secs: None,
            agent_memory_limit_mb: None,
            // So does the review-train branch name — `qa` is the
            // migration.
            qa_branch: waku_protocol::settings::DEFAULT_QA_BRANCH.to_owned(),
            extra: self.daemon_settings_extra.clone(),
        }
    }

    fn app_state(&self) -> AppState {
        AppState {
            app_state_version: APP_STATE_VERSION,
            analytics_id: self.analytics_id,
            selected_project: self.selected_project,
            selected_session: self.persistable_selected_session(),
            last_provider: self.last_provider,
            last_model: self.last_model.clone(),
            last_reasoning_effort: self.last_reasoning_effort.clone(),
            last_service_tier: self.last_service_tier.clone(),
            last_context_window: self.last_context_window.clone(),
            remembered_model_traits: self.remembered_model_traits.clone(),
            recent_model_uses: self.recent_model_uses.clone(),
            sidebar_visible: self.sidebar_visible,
            right_panel_visible: self.right_panel_visible,
            sidebar_width: self.sidebar_width,
            right_panel_width: self.right_panel_width,
        }
    }

    fn apply_app_settings(&mut self, settings: AppSettings) {
        self.analytics_enabled = settings.analytics_enabled;
        self.favorite_models = settings.favorite_models;
        self.theme = settings.theme;
        self.language = settings.language;
    }

    pub fn apply_daemon_settings(&mut self, settings: crate::DaemonSettings) {
        self.computer_use_enabled = settings.computer_use_enabled;
        self.computer_use_experiment_enabled = settings.computer_use_experiment_enabled;
        self.computer_use_allowed_apps = settings.computer_use_allowed_apps;
        self.disabled_providers = settings.disabled_providers;
        self.provider_binary_overrides = settings.provider_binary_overrides;
        self.agent_tools_enabled = settings.agent_tools_enabled;
        self.agent_settings_enabled = settings.agent_settings_enabled;
        self.keep_awake = settings.keep_awake;
        self.custom_commands = settings.custom_commands;
        self.subagents_enabled = settings.subagents_enabled;
        self.boss_experiment_enabled = settings.boss_experiment_enabled;
        self.counsel_experiment_enabled = settings.counsel_experiment_enabled;
        self.boss_rotation_disabled = settings.boss_rotation_disabled;
        self.boss_rotation_context_threshold = settings.boss_rotation_context_threshold;
        self.employee_chat_search_days = settings.employee_chat_search_days;
        self.composer_drafts_experiment_enabled = settings.composer_drafts_experiment_enabled;
        self.title_models = settings.title_models;
        self.eval = settings.eval;
        self.route_classes = settings.route_classes;
        self.provider_route_classes = settings.provider_route_classes;
        self.daemon_settings_extra = settings.extra;
    }

    fn apply_app_state(&mut self, app_state: AppState) {
        self.analytics_id = app_state.analytics_id;
        self.selected_project = app_state.selected_project;
        self.selected_session = app_state.selected_session;
        self.last_provider = app_state.last_provider;
        self.last_model = app_state.last_model;
        self.last_reasoning_effort = app_state.last_reasoning_effort;
        self.last_service_tier = app_state.last_service_tier;
        self.last_context_window = app_state.last_context_window;
        self.remembered_model_traits = app_state.remembered_model_traits;
        self.recent_model_uses = app_state.recent_model_uses;
        self.sidebar_visible = app_state.sidebar_visible;
        self.right_panel_visible = app_state.right_panel_visible;
        self.sidebar_width = app_state.sidebar_width;
        self.right_panel_width = app_state.right_panel_width;
    }

    /// A session only earns a row once it has started; drafts stay in memory.
    /// A draft selection is stored as no selection at all, so relaunching
    /// recreates a draft and lands on the new-session page the user quit from.
    fn persistable_selected_session(&self) -> Option<Uuid> {
        self.selected_session.filter(|selected| {
            self.sessions
                .iter()
                .any(|session| session.id == *selected && session.has_started())
        })
    }

    fn ensure_runtime_session(&mut self) {
        if self.selected_session.is_some_and(|selected_session| {
            self.sessions
                .iter()
                .any(|session| session.id == selected_session)
        }) {
            return;
        }
        self.selected_session = None;
        let Some(project_id) = self.selected_project.filter(|selected_project| {
            self.projects
                .iter()
                .any(|project| project.id == *selected_project)
        }) else {
            return;
        };
        let session = self.new_session(project_id, self.last_provider);
        self.selected_session = Some(session.id);
        self.sessions.push(session);
    }

    fn migrate_loaded(&mut self) {
        for session in &mut self.sessions {
            let checkpoint_totals_current = session.turns.iter().all(|turn| {
                turn.checkpoint
                    .as_ref()
                    .is_none_or(crate::model::Checkpoint::totals_are_current)
            });
            let before = (
                session.turns.len(),
                session.last_reply_at,
                session.provider_cursor.is_some(),
            );
            session.migrate_legacy_state();
            session.backfill_last_reply_at();
            // Migration rewrote this session, so the stored row is stale.
            if !checkpoint_totals_current
                || before
                    != (
                        session.turns.len(),
                        session.last_reply_at,
                        session.provider_cursor.is_some(),
                    )
            {
                self.dirty_sessions.insert(session.id);
            }
        }
        self.version = STATE_VERSION;
        normalize_computer_app_grants(&mut self.computer_use_allowed_apps);
        self.backfill_remembered_selection();
    }

    fn backfill_remembered_selection(&mut self) {
        let Some(session) = self
            .selected_session
            .and_then(|selected| self.sessions.iter().find(|session| session.id == selected))
            .cloned()
        else {
            return;
        };
        if self.last_model.is_none() {
            self.last_model = session.model;
        }
        if self.last_reasoning_effort.is_none() {
            self.last_reasoning_effort = session.reasoning_effort;
        }
        if self.last_service_tier.is_none() {
            self.last_service_tier = session.service_tier;
        }
        if self.last_context_window.is_none() {
            self.last_context_window = session.context_window;
        }
    }
}

/// Rewrites inline `data:` payloads into blob references, in place.
///
/// Done on the way to disk so a screenshot is written once and then dropped
/// from memory: the transcript keeps a short reference, and rendering loads the
/// file through GPUI's image cache instead of base64-decoding on every frame.
fn externalize_blobs<'a>(
    sessions: impl IntoIterator<Item = &'a mut AgentSession>,
    blobs: &BlobStore,
) {
    for session in sessions {
        for block in &mut session.transcript_blocks {
            for activity in &mut block.activities {
                for image in &mut activity.image_urls {
                    if crate::blob_store::is_blob_reference(image) {
                        continue;
                    }
                    let stored = blobs.store_data_url(image);
                    if stored.len() < image.len() {
                        *image = stored;
                    }
                }
            }
        }
    }
}

/// Every blob reference named by any stored session.
///
/// Read from the database rather than from memory: a session that has not been
/// hydrated has an empty transcript in memory, and treating that as "owns no
/// images" would delete screenshots that are still in use.
fn live_blob_references(connection: &Connection) -> io::Result<HashSet<String>> {
    live_references(connection, crate::blob_store::BLOB_SCHEME)
}

fn live_attachment_references(connection: &Connection) -> io::Result<HashSet<String>> {
    live_references(connection, crate::attachments::ATTACHMENT_SCHEME)
}

fn live_references(connection: &Connection, scheme: &str) -> io::Result<HashSet<String>> {
    let mut statement = connection
        .prepare(
            "SELECT data FROM session_details
             UNION ALL
             SELECT attachments FROM messages WHERE attachments != '[]'
             UNION ALL
             SELECT json_quote(CAST(p.content AS TEXT)) FROM transcript_payloads p
                JOIN session_details d ON d.session_id = p.session_id
              WHERE d.tool_text_fields > 0 AND p.field IN ('detail', 'arguments', 'output')
                AND instr(CAST(p.content AS TEXT), ?1) > 0",
        )
        .map_err(to_io_error)?;
    let mut references = HashSet::new();
    let rows = statement
        .query_map([scheme], |row| row.get::<_, String>(0))
        .map_err(to_io_error)?;
    for data in rows.filter_map(Result::ok) {
        collect_references(&data, scheme, &mut references);
    }
    Ok(references)
}

/// Scanning raw JSON keeps blob retention independent of how deeply a
/// reference is nested in transcript or composer-draft metadata.
fn collect_blob_references(data: &str, references: &mut HashSet<String>) {
    collect_references(data, crate::blob_store::BLOB_SCHEME, references);
}

fn collect_attachment_references(data: &str, references: &mut HashSet<String>) {
    collect_references(data, crate::attachments::ATTACHMENT_SCHEME, references);
}

fn collect_references(data: &str, scheme: &str, references: &mut HashSet<String>) {
    let mut rest = data;
    while let Some(start) = rest.find(scheme) {
        rest = &rest[start..];
        let end = rest.find('"').unwrap_or(rest.len());
        references.insert(rest[..end].to_owned());
        rest = &rest[end..];
    }
}

pub(crate) fn fingerprint(value: &str) -> u64 {
    fingerprint_bytes(value.as_bytes())
}

pub(crate) fn fingerprint_bytes(value: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn to_io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

const SESSION_SEARCH_SNIPPET_CHARS: usize = 240;
const SESSION_SEARCH_CONTEXT_BEFORE_CHARS: usize = 72;
// Larger than the maximum combined phrase and proximity score (2,100,000).
const SESSION_SEARCH_WHOLE_WORD_BONUS: u32 = 3_000_000;

fn whole_term_start(text: &str, term: &str) -> Option<usize> {
    debug_assert!(!term.is_empty());
    let is_word_char = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut offset = 0;
    while let Some(found) = text[offset..].find(term) {
        let start = offset + found;
        let end = start + term.len();
        if !text[..start].chars().next_back().is_some_and(is_word_char)
            && !text[end..].chars().next().is_some_and(is_word_char)
        {
            return Some(start);
        }
        // A rejected occurrence can overlap a later, bounded occurrence.
        offset = start + text[start..].chars().next()?.len_utf8();
    }
    None
}

fn build_session_search_snippet(
    text: &str,
    query: &SessionMessageSearchQuery,
    whole_words: bool,
) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = normalized.to_ascii_lowercase();
    let phrase = query.text.to_ascii_lowercase();
    let whole_word_start = whole_words
        .then(|| {
            whole_term_start(&lowered, &phrase).or_else(|| {
                query
                    .terms
                    .iter()
                    .filter_map(|term| whole_term_start(&lowered, term))
                    .min()
            })
        })
        .flatten();
    let match_byte = whole_word_start
        .or_else(|| lowered.find(&phrase))
        .or_else(|| {
            query
                .terms
                .iter()
                .filter_map(|term| lowered.find(term))
                .min()
        })
        .unwrap_or(0);
    session_search_snippet(normalized, match_byte)
}

/// `history search` excerpts center on the earliest-occurring matched term.
fn build_history_snippet(text: &str, terms: &[String]) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = normalized.to_lowercase();
    let match_byte = terms
        .iter()
        .filter_map(|term| lowered.find(term.as_str()))
        .min()
        .unwrap_or(0);
    session_search_snippet(normalized, match_byte)
}

fn session_search_snippet(normalized: String, match_byte: usize) -> String {
    let char_count = normalized.chars().count();
    if char_count <= SESSION_SEARCH_SNIPPET_CHARS {
        return normalized;
    }
    let match_char = normalized[..match_byte].chars().count();
    let body_chars = SESSION_SEARCH_SNIPPET_CHARS.saturating_sub(4);
    let ideal_start = match_char.saturating_sub(SESSION_SEARCH_CONTEXT_BEFORE_CHARS);
    let start = ideal_start.min(char_count.saturating_sub(body_chars));
    let end = (start + body_chars).min(char_count);
    let body = normalized
        .chars()
        .skip(start)
        .take(end - start)
        .collect::<String>();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        body,
        if end < char_count { "…" } else { "" }
    )
}

fn search_session_messages(
    path: &Path,
    query: &str,
    limit: usize,
    scope: SessionMessageSearchScope,
    session_ids: Option<Vec<Uuid>>,
    last_turns: Option<usize>,
) -> io::Result<Vec<SessionMessageMatch>> {
    let parsed = parse_session_message_search(query.trim());
    let terms_json = serde_json::to_string(&parsed.terms).map_err(to_io_error)?;
    // An empty needle still scans when a session-id allowlist narrows the
    // corpus — the daemon sends that for filter-only queries like
    // `status:idle` — and each session's newest user message becomes the
    // excerpt. Callers guard truly blank queries.
    if limit == 0 || session_ids.as_ref().is_some_and(Vec::is_empty) {
        return Ok(Vec::new());
    }

    // The writer uses WAL, so an independent read-only connection can scan
    // history without taking the StateStore mutex or delaying a streaming save.
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(to_io_error)?;
    // SQLite filters loose matches before scoring, so only those candidates
    // need boundary checks. The bonus travels with the existing relevance.
    let terms = parsed.terms.clone();
    connection
        .create_scalar_function(
            "session_search_whole_word_bonus",
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            move |context| {
                let lowered = context.get_raw(0).as_str()?;
                let all_whole = terms
                    .iter()
                    .all(|term| whole_term_start(lowered, term).is_some());
                Ok(if all_whole {
                    SESSION_SEARCH_WHOLE_WORD_BONUS
                } else {
                    0
                })
            },
        )
        .map_err(to_io_error)?;
    // The two surfaces are complementary: the palette scans active tasks, the
    // Archived settings page scans the archive. `archived:any` lifts that
    // partition for filtered queries.
    let archive_clause = match scope {
        SessionMessageSearchScope::Active => "sessions.archived_at IS NULL",
        SessionMessageSearchScope::Archived => "sessions.archived_at IS NOT NULL",
        SessionMessageSearchScope::Any => "1",
    };
    // Allowlist values are validated Uuids — their Display form is hex and
    // dashes only, so inlining them cannot inject SQL.
    let session_id_list = session_ids.map(|ids| {
        ids.iter()
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(",")
    });
    let session_clause = session_id_list
        .as_deref()
        .map(|ids| format!("sessions.id IN ({ids})"))
        .unwrap_or_else(|| "1".to_owned());
    // `last_turns` confines the scan to each session's N most recent turns:
    // rank the session's stored turn ids by their latest message position
    // and join the survivors, so messages belonging to no turn never match.
    let (turn_cte, turn_join) = match last_turns {
        Some(_) => (
            format!(
                "recent_turns AS (
                     SELECT session_id, turn_id
                       FROM (
                           SELECT session_id,
                                  turn_id,
                                  ROW_NUMBER() OVER (
                                      PARTITION BY session_id
                                      ORDER BY MAX(position) DESC
                                  ) AS turn_rank
                             FROM messages
                            WHERE turn_id IS NOT NULL{turn_filter}
                            GROUP BY session_id, turn_id
                       )
                      WHERE turn_rank <= ?3
                 ), ",
                turn_filter = session_id_list
                    .as_deref()
                    .map(|ids| format!(" AND session_id IN ({ids})"))
                    .unwrap_or_default(),
            ),
            "INNER JOIN recent_turns
                    ON recent_turns.session_id = messages.session_id
                   AND recent_turns.turn_id = messages.turn_id"
                .to_owned(),
        ),
        None => (String::new(), String::new()),
    };
    let mut statement = connection
        .prepare(&format!(
            "WITH {turn_cte}matched AS MATERIALIZED (
                 SELECT messages.session_id,
                        messages.id,
                        messages.role,
                        messages.created_at,
                        messages.position,
                        sessions.updated_at AS session_updated_at,
                        CASE messages.role WHEN 'user' THEN 0 ELSE 1 END AS source_rank,
                        CASE WHEN ?4 = '' THEN 0 ELSE
                            session_search_whole_word_bonus(lower(messages.content))
                            + CASE WHEN lower(trim(messages.content)) = lower(?4) THEN 2000000
                                 WHEN instr(lower(messages.content), lower(?4)) > 0 THEN 1000000
                                 ELSE 0 END
                            + COALESCE((
                                SELECT 100000 / (1 +
                                    MAX(instr(lower(messages.content), lower(term.value)) + length(term.value))
                                    - MIN(instr(lower(messages.content), lower(term.value))))
                                  FROM json_each(?1) AS term
                            ), 0)
                        END AS relevance
                   FROM messages
                   INNER JOIN sessions ON sessions.id = messages.session_id
                   {turn_join}
                  WHERE messages.streaming = 0
                    AND {archive_clause}
                    AND {session_clause}
                    AND messages.role IN ('user', 'assistant')
                    AND messages.hidden = 0
                    AND messages.notice IS NULL
                    AND NOT EXISTS (
                        SELECT 1 FROM json_each(?1) AS term
                         WHERE instr(lower(messages.content), lower(term.value)) = 0
                    )
             ), ranked AS (
                 SELECT *, ROW_NUMBER() OVER (
                     PARTITION BY session_id
                     ORDER BY relevance DESC, source_rank, created_at DESC, position DESC
                 ) AS session_match_rank
                   FROM matched
             ), winners AS MATERIALIZED (
                 SELECT session_id, id, role, relevance, session_updated_at, source_rank
                   FROM ranked
                  WHERE session_match_rank = 1
                  ORDER BY relevance DESC, source_rank, session_updated_at DESC, session_id
                  LIMIT ?2
             )
             SELECT w.session_id, w.id, w.role, m.content, w.relevance, w.session_updated_at
               FROM winners w INNER JOIN messages m ON m.id = w.id
              ORDER BY w.relevance DESC, w.source_rank, w.session_updated_at DESC, w.session_id",
        ))
        .map_err(to_io_error)?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let read_row = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, u32>(4)?,
            row.get::<_, u64>(5)?,
        ))
    };
    let turns = last_turns
        .map(|turns| i64::try_from(turns).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let rows = statement
        .query_map(params![terms_json, limit, turns, parsed.text], read_row)
        .map_err(to_io_error)?;

    let mut matches = Vec::new();
    for row in rows {
        let (session_id, message_id, role, content, relevance, session_updated_at) =
            row.map_err(to_io_error)?;
        let (Ok(session_id), Ok(message_id)) =
            (Uuid::parse_str(&session_id), Uuid::parse_str(&message_id))
        else {
            continue;
        };
        let source = match role.as_str() {
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            _ => continue,
        };
        matches.push(SessionMessageMatch {
            session_id,
            message_id,
            source,
            snippet: build_session_search_snippet(
                &content,
                &parsed,
                relevance >= SESSION_SEARCH_WHOLE_WORD_BONUS,
            ),
            relevance: Some(relevance),
            session_updated_at: Some(session_updated_at),
        });
    }
    Ok(matches)
}

/// The `history search` scan behind
/// [`StateStore::history_message_search`]. Every kept message term is a
/// case-insensitive substring over the message text and the session's
/// `title`/`auto_title`, OR'd together; each source contributes its
/// highest-scoring message — most distinct content terms, user prompts
/// first, then newest — and the outer ranking puts the broadest term
/// coverage ahead of recency. The second return value is the matching-source
/// total before `offset`/`limit`, so callers can report honest coverage and
/// page the rest.
fn search_history_messages(
    path: &Path,
    terms: &[String],
    after: Option<u64>,
    before: Option<u64>,
    limit: usize,
    offset: usize,
    session_ids: Option<Vec<Uuid>>,
) -> io::Result<(Vec<HistoryMessageMatch>, u64)> {
    if limit == 0 || session_ids.as_ref().is_some_and(Vec::is_empty) {
        return Ok((Vec::new(), 0));
    }
    // The writer uses WAL, so an independent read-only connection can scan
    // history without taking the StateStore mutex or delaying a streaming save.
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(to_io_error)?;

    // Positional binds: terms take ?1..=terms.len() and are reused by the
    // content and title expressions; dates and paging follow in order.
    let mut values: Vec<rusqlite::types::Value> = terms
        .iter()
        .map(|term| rusqlite::types::Value::from(term.clone()))
        .collect();
    let after_param = after.map(|bound| {
        values.push((bound as i64).into());
        values.len()
    });
    let before_param = before.map(|bound| {
        values.push((bound as i64).into());
        values.len()
    });
    values.push(i64::try_from(limit).unwrap_or(i64::MAX).into());
    let limit_param = values.len();
    values.push(i64::try_from(offset).unwrap_or(i64::MAX).into());
    let offset_param = values.len();

    let content_score = if terms.is_empty() {
        "0".to_owned()
    } else {
        (1..=terms.len())
            .map(|index| format!("(instr(lower(messages.content), lower(?{index})) > 0)"))
            .collect::<Vec<_>>()
            .join(" + ")
    };
    let title_score = if terms.is_empty() {
        "0".to_owned()
    } else {
        (1..=terms.len())
            .map(|index| {
                format!(
                    "((instr(lower(sessions.title), lower(?{index})) > 0) OR \
                     (instr(lower(COALESCE(sessions.auto_title, '')), lower(?{index})) > 0))"
                )
            })
            .collect::<Vec<_>>()
            .join(" + ")
    };
    let match_clause = if terms.is_empty() {
        // A termless query lists every in-scope source; the newest user
        // message still stands in as the excerpt.
        "1".to_owned()
    } else {
        "(content_score > 0 OR title_score > 0)".to_owned()
    };
    // Allowlist values are validated Uuids — their Display form is hex and
    // dashes only, so inlining them cannot inject SQL.
    let session_clause = session_ids
        .map(|ids| {
            ids.iter()
                .map(|id| format!("'{id}'"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .map(|ids| format!("messages.session_id IN ({ids})"))
        .unwrap_or_else(|| "1".to_owned());
    let date_clause = format!(
        "{}{}",
        after_param
            .map(|param| format!(" AND messages.created_at >= ?{param}"))
            .unwrap_or_default(),
        before_param
            .map(|param| format!(" AND messages.created_at < ?{param}"))
            .unwrap_or_default(),
    );

    // The match filter and both window functions reuse these scores. With
    // terms present, compute them once without carrying message bodies.
    let score_materialization = if terms.is_empty() { "" } else { "MATERIALIZED" };
    let mut statement = connection
        .prepare(&format!(
            "WITH scored AS {score_materialization} ( \
                     SELECT messages.session_id AS session_id, \
                            messages.id AS message_id, \
                            messages.role AS role, \
                            messages.created_at AS created_at, \
                            messages.position AS position, \
                            messages.sent_by_task AS sent_by_task, \
                            sessions.title AS title, \
                            sessions.auto_title AS auto_title, \
                            sessions.updated_at AS session_updated_at, \
                            {content_score} AS content_score, \
                            {title_score} AS title_score \
                     FROM messages \
                     INNER JOIN sessions ON sessions.id = messages.session_id \
                     WHERE messages.streaming = 0 \
                       AND messages.role IN ('user', 'assistant') \
                       AND messages.hidden = 0 \
                       AND messages.notice IS NULL \
                       AND {session_clause} \
                       {date_clause} \
             ), winners AS MATERIALIZED ( \
                 SELECT session_id, message_id, role, created_at, sent_by_task, \
                    title, auto_title, content_score, title_score, matched_messages, \
                    COUNT(*) OVER () AS total_sources, session_updated_at \
             FROM ( \
                 SELECT scored.*, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY scored.session_id \
                            ORDER BY scored.content_score DESC, \
                                     CASE scored.role WHEN 'user' THEN 0 ELSE 1 END, \
                                     scored.created_at DESC, \
                                     scored.position DESC \
                        ) AS pick, \
                        SUM(CASE WHEN scored.content_score > 0 THEN 1 ELSE 0 END) \
                            OVER (PARTITION BY scored.session_id) AS matched_messages \
                 FROM scored \
                 WHERE {match_clause} \
             ) AS ranked \
             WHERE pick = 1 \
             ORDER BY (content_score + title_score) DESC, content_score DESC, \
                      session_updated_at DESC, session_id \
             LIMIT ?{limit_param} OFFSET ?{offset_param} \
             ) \
             SELECT w.session_id, w.message_id, w.role, m.content, w.created_at, w.sent_by_task, \
                    w.title, w.auto_title, w.content_score, w.title_score, w.matched_messages, \
                    w.total_sources \
               FROM winners w INNER JOIN messages m ON m.id = w.message_id \
              ORDER BY (w.content_score + w.title_score) DESC, w.content_score DESC, \
                       w.session_updated_at DESC, w.session_id",
        ))
        .map_err(to_io_error)?;

    let rows = statement
        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
            ))
        })
        .map_err(to_io_error)?;

    let mut matches = Vec::new();
    let mut total = 0u64;
    for row in rows {
        let (
            session_id,
            message_id,
            role,
            content,
            created_at,
            sent_by_task,
            title,
            auto_title,
            content_score,
            title_score,
            matched_messages,
            total_sources,
        ) = row.map_err(to_io_error)?;
        let (Ok(session_id), Ok(message_id)) =
            (Uuid::parse_str(&session_id), Uuid::parse_str(&message_id))
        else {
            continue;
        };
        total = total_sources.max(0) as u64;
        let Some(source) = (match role.as_str() {
            "user" => Some(MessageRole::User),
            "assistant" => Some(MessageRole::Assistant),
            _ => None,
        }) else {
            continue;
        };
        let excerpt_matched = content_score > 0;
        let matched_terms = if excerpt_matched {
            let lowered = content.to_lowercase();
            terms
                .iter()
                .filter(|term| lowered.contains(term.as_str()))
                .cloned()
                .collect()
        } else {
            let lowered = format!("{} {}", title, auto_title.unwrap_or_default()).to_lowercase();
            terms
                .iter()
                .filter(|term| lowered.contains(term.as_str()))
                .cloned()
                .collect()
        };
        matches.push(HistoryMessageMatch {
            session_id,
            message_id,
            source,
            created_at: created_at.max(0) as u64,
            sent_by_task: sent_by_task.and_then(|id| Uuid::parse_str(&id).ok()),
            excerpt: build_history_snippet(&content, terms),
            excerpt_matched,
            matched_terms,
            matched_messages: matched_messages.max(0) as u64,
            title_matched: title_score > 0,
            score: content_score.max(0) as u32 + title_score.max(0) as u32,
        });
    }
    Ok((matches, total))
}

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

const MIGRATIONS_TABLE: &str = "CREATE TABLE IF NOT EXISTS migrations (
         tag        TEXT PRIMARY KEY,
         applied_at INTEGER NOT NULL
     )";

/// Brings a database up to the latest schema.
///
/// Migrations are authored in `db/schema.ts` and generated by
/// `bun run db:generate`; `build.rs` embeds the resulting SQL in filename
/// order. Each one that is not already named in `migrations` runs in its own
/// transaction and is recorded, so applying is idempotent.
pub fn apply_migrations(connection: &Connection) -> io::Result<usize> {
    connection
        .execute_batch(MIGRATIONS_TABLE)
        .map_err(to_io_error)?;
    let known_tags = connection
        .prepare("SELECT tag FROM migrations")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()
        })
        .map_err(to_io_error)?;
    let mut applied = 0;
    for (tag, sql) in MIGRATIONS {
        if known_tags.contains(*tag) {
            continue;
        }
        let transaction = rusqlite::Transaction::new_unchecked(
            connection,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(to_io_error)?;
        // A different connection may have applied a missing migration
        // before this one acquired the writer.
        let already_applied: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM migrations WHERE tag = ?1)",
                params![tag],
                |row| row.get(0),
            )
            .map_err(to_io_error)?;
        if already_applied {
            continue;
        }
        transaction
            .execute_batch(sql)
            .map_err(|error| io::Error::other(format!("migration {tag} failed: {error}")))?;
        transaction
            .execute(
                "INSERT INTO migrations(tag, applied_at) VALUES(?1, ?2)",
                params![tag, crate::model::unix_time() as i64],
            )
            .map_err(to_io_error)?;
        transaction.commit().map_err(to_io_error)?;
        applied += 1;
    }
    Ok(applied)
}

struct Storage {
    connection: Connection,
    transcript_indexes: TranscriptWriteCache,
    /// Per session, the fingerprint of each message row as this connection last
    /// wrote it, so a save only touches the messages that actually changed.
    /// See [`write_messages`].
    written_messages: HashMap<Uuid, Vec<(Uuid, u64)>>,
    /// A scoped receipt write and a catalog save can reach the writer in
    /// either order. Keep the newer detail snapshot for each task.
    detail_write_versions: HashMap<Uuid, u64>,
    /// Canonical terminal checkpoints are merged into full-session writes so
    /// an older queued batch cannot erase a checkpoint saved independently.
    terminal_checkpoints: HashMap<Uuid, HashMap<usize, Checkpoint>>,
    saved_projects: u64,
    saved_app_settings: u64,
    saved_app_state: u64,
}

#[derive(Default)]
struct TranscriptWriteCache {
    data_version: Option<i64>,
    recent: VecDeque<(Uuid, StoredTranscriptIndex)>,
}

impl TranscriptWriteCache {
    fn invalidate_external_writes(&mut self, transaction: &Connection) -> io::Result<()> {
        // Read this after BEGIN IMMEDIATE. Another connection cannot replace
        // rows between the check and the write. Our own commits leave it alone.
        let version = transaction
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .map_err(to_io_error)?;
        if self.data_version != Some(version) {
            self.recent.clear();
            self.data_version = Some(version);
        }
        Ok(())
    }

    fn get(&self, id: Uuid) -> Option<&StoredTranscriptIndex> {
        self.recent
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, index)| index)
    }

    fn remove(&mut self, id: Uuid) {
        self.recent.retain(|(key, _)| *key != id);
    }

    fn remember(&mut self, id: Uuid, index: StoredTranscriptIndex) {
        const TOTAL_CACHE_BYTES: usize = 8 * 1024 * 1024;
        self.remove(id);
        let bytes = index.cache_size();
        if bytes > TOTAL_CACHE_BYTES {
            return;
        }
        while self.recent.len() >= 4
            || self
                .recent
                .iter()
                .map(|(_, entry)| entry.cache_size())
                .sum::<usize>()
                + bytes
                > TOTAL_CACHE_BYTES
        {
            self.recent.pop_front();
        }
        self.recent.push_back((id, index));
    }
}

pub struct StateStore {
    path: PathBuf,
    /// Client-local navigation and layout state stored beside the preview
    /// cache. It is never read by the daemon.
    app_state_path: PathBuf,
    /// Desktop-owned preferences. Debug stays isolated in the checkout while
    /// Release uses the explicit cross-client Goddard configuration directory.
    app_settings_path: PathBuf,
    /// Read-only migration sources for the former combined settings document.
    legacy_settings_paths: Vec<PathBuf>,
    storage: Mutex<Option<Storage>>,
    activity_fingerprints: Mutex<VecDeque<(Uuid, Arc<ActivityFingerprints>)>>,
    /// The committed row IDs can be snapshotted while a write is in flight.
    /// Writers update this under the storage lock after the transaction commits.
    persisted_sessions: Mutex<HashSet<Uuid>>,
    next_save_version: AtomicU64,
    /// Last prepared metadata, including writes still in flight. Direct daemon
    /// mutations must advance the same version as explicit client edits.
    metadata_versions: Mutex<HashMap<Uuid, (u64, waku_protocol::task_metadata::TaskMetadata)>>,
    blobs: Arc<BlobStore>,
    desktop_files: bool,
    schema_ready: Mutex<bool>,
    idle_readers: Mutex<Vec<Connection>>,
}

struct SessionBatchCommit<'a> {
    store: &'a StateStore,
    batch: &'a SaveBatch,
}
impl waku_boss::SessionCommit for SessionBatchCommit<'_> {
    fn database_path(&self) -> &Path {
        self.store.path()
    }
    fn commit(
        &mut self,
        write: &mut dyn FnMut(&rusqlite::Transaction<'_>) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.store
            .write_batch_joint(self.batch, None, Some(write))?;
        Ok(())
    }
}

// Restore the connection's normal streaming durability policy on success and rollback.
struct FullSync<'a> {
    connection: &'a Connection,
    previous: i64,
}
impl<'a> FullSync<'a> {
    fn new(connection: &'a Connection) -> io::Result<Self> {
        let previous = connection
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .map_err(to_io_error)?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(to_io_error)?;
        Ok(Self {
            connection,
            previous,
        })
    }
}
impl Drop for FullSync<'_> {
    fn drop(&mut self) {
        if self
            .connection
            .pragma_update(None, "synchronous", self.previous)
            .is_err()
        {
            eprintln!("could not restore SQLite synchronous policy after shared Boss commit");
        }
    }
}

impl StateStore {
    /// Where the database lives.
    ///
    /// Debug builds keep it in the checkout's gitignored `temp/`, so
    /// development never touches the installed app's data and a bad state is
    /// thrown away by deleting one directory. Release builds use the usual
    /// per-user application support directory unless the development watcher
    /// supplies `GODDARD_DEV_DATA_DIR` for its release-profile daemon.
    pub fn default_path() -> PathBuf {
        let variable = if cfg!(debug_assertions) {
            "GODDARD_DATA_DIR"
        } else {
            "GODDARD_DEV_DATA_DIR"
        };
        if let Some(dir) = std::env::var_os(variable).filter(|dir| !dir.is_empty()) {
            return PathBuf::from(dir).join("app.db");
        }
        if cfg!(debug_assertions) {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")))
                .join("temp")
                .join("app.db")
        } else {
            dirs::data_local_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join(DATA_DIRECTORY_NAME)
                .join("app.db")
        }
    }

    pub fn new(path: PathBuf) -> Self {
        let directory = path.parent().unwrap_or_else(|| Path::new(".")).to_owned();
        let configuration_directory = dirs::home_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(crate::identity::HOME_DIRECTORY_NAME);
        let (app_settings_path, legacy_settings_paths) = if cfg!(debug_assertions) {
            (
                directory.join("app.json"),
                vec![directory.join("settings.json")],
            )
        } else {
            (
                configuration_directory.join("app.json"),
                vec![configuration_directory.join("settings.json")],
            )
        };
        Self::with_settings_paths(path, app_settings_path, legacy_settings_paths)
    }

    /// Local database owner used inside `goddard-daemon`. It never reads or
    /// writes desktop-only `app.json` or client navigation state.
    pub fn daemon(path: PathBuf) -> Self {
        let mut store = Self::new(path);
        store.desktop_files = false;
        store
    }

    fn with_settings_paths(
        path: PathBuf,
        app_settings_path: PathBuf,
        legacy_settings_paths: Vec<PathBuf>,
    ) -> Self {
        let directory = path.parent().unwrap_or_else(|| Path::new(".")).to_owned();
        let root = directory.join("blobs");
        let blobs = Arc::new(BlobStore::new(root));
        Self {
            app_state_path: directory.join("state.json"),
            app_settings_path,
            legacy_settings_paths,
            path,
            storage: Mutex::new(None),
            activity_fingerprints: Mutex::new(VecDeque::new()),
            persisted_sessions: Mutex::new(HashSet::new()),
            next_save_version: AtomicU64::new(1),
            metadata_versions: Mutex::new(HashMap::new()),
            blobs,
            desktop_files: true,
            schema_ready: Mutex::new(false),
            idle_readers: Mutex::new(Vec::new()),
        }
    }

    /// Builds a transcript-search job for the background executor.
    ///
    /// Constructing the job only clones the database path; opening SQLite and
    /// scanning message text happen when the returned closure runs off-thread.
    /// `session_ids` is the caller-resolved allowlist behind `project:` and
    /// `status:` filters — `None` scans every session in `scope`.
    /// `last_turns` confines the scan to each session's N most recent turns.
    pub fn session_message_search(
        &self,
        query: String,
        limit: usize,
        scope: SessionMessageSearchScope,
        session_ids: Option<Vec<Uuid>>,
        last_turns: Option<usize>,
    ) -> impl FnOnce() -> io::Result<Vec<SessionMessageMatch>> + Send + 'static {
        let path = self.path.clone();
        move || search_session_messages(&path, &query, limit, scope, session_ids, last_turns)
    }

    /// Builds the `history search` scan — same off-thread contract as
    /// [`Self::session_message_search`], but the caller supplies match
    /// `terms` (each a case-insensitive substring over message text and the
    /// session's titles, OR'd and ranked by distinct-term coverage),
    /// `after`/`before` bound the matched messages' `created_at`, and
    /// `offset`/`limit` page the per-source results. `session_ids` is the
    /// caller-resolved corpus — `None` scans every retained session, active
    /// and archived alike; an empty list scans nothing. The returned count
    /// is the number of matching sources before paging.
    pub fn history_message_search(
        &self,
        terms: Vec<String>,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
        offset: usize,
        session_ids: Option<Vec<Uuid>>,
    ) -> impl FnOnce() -> io::Result<(Vec<HistoryMessageMatch>, u64)> + Send + 'static {
        let path = self.path.clone();
        move || search_history_messages(&path, &terms, after, before, limit, offset, session_ids)
    }

    pub fn blobs(&self) -> Arc<BlobStore> {
        Arc::clone(&self.blobs)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open(&self) -> io::Result<Connection> {
        let mut schema_ready = self.schema_ready.lock();
        if *schema_ready {
            drop(schema_ready);
            let connection = Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(to_io_error)?;
            connection
                .pragma_update(None, "synchronous", "NORMAL")
                .map_err(to_io_error)?;
            return Ok(connection);
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(&self.path).map_err(to_io_error)?;
        // WAL keeps a streaming save from blocking on readers, and NORMAL
        // sync is the right durability trade for per-second UI state.
        connection
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(to_io_error)?;
        apply_migrations(&connection)?;
        *schema_ready = true;
        Ok(connection)
    }

    fn with_reader<T>(&self, read: impl FnOnce(&mut Connection) -> io::Result<T>) -> io::Result<T> {
        let idle = self.idle_readers.lock().pop();
        let mut connection = if let Some(connection) = idle {
            connection
        } else {
            let schema_ready = *self.schema_ready.lock();
            if !schema_ready {
                self.open()?;
            }
            Connection::open_with_flags(
                &self.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(to_io_error)?
        };
        let result = read(&mut connection);
        // Retain a bounded set of warm connections without making readers
        // queue behind long reads. Never return an open snapshot to the cache.
        if connection.is_autocommit() {
            let mut idle = self.idle_readers.lock();
            if idle.len() < 4 {
                idle.push(connection);
            }
        }
        result
    }

    /// Whether Go-owned runtime work must be reconciled before Rust starts a provider.
    pub fn has_unreconciled_go_runtime_work(&self, session_id: Uuid) -> io::Result<bool> {
        self.with_reader(|connection| {
            let tx = connection.transaction().map_err(to_io_error)?;
            let exists = |table: &str| -> io::Result<bool> {
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    [table],
                    |row| row.get(0),
                )
                .map_err(to_io_error)
            };
            let id = session_id.to_string();
            if exists("go_stable_agent_steer_intents")? {
                let relevant: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents WHERE source_task=?1 OR target_task=?1)",
                    [&id],
                    |row| row.get(0),
                ).map_err(to_io_error)?;
                if relevant {
                    if !exists("go_stable_agent_prompt_admissions")? || !exists("stable_runtime_receipts")? {
                        return Ok(true);
                    }
                    let mut identities = tx.prepare("SELECT request_id,command_id,delivery_id,source_task,target_task,runtime_instance,source_session,target_session,grant_id,turn_id,product_turn_id,namespace,source_generation,target_generation,deadline_ms,epoch,class FROM go_stable_agent_steer_intents WHERE (source_task=?1 OR target_task=?1) AND phase!='redacted'").map_err(to_io_error)?;
                    let rows = identities.query_map([&id], |row| {
                        let mut ids = Vec::with_capacity(10);
                        for column in 0..10 { ids.push(row.get::<_, String>(column)?); }
                        Ok((ids,row.get::<_, Option<String>>(10)?,row.get::<_, String>(11)?,row.get::<_, i64>(12)?,row.get::<_, i64>(13)?,row.get::<_, String>(14)?,row.get::<_, String>(15)?,row.get::<_, String>(16)?))
                    }).map_err(to_io_error)?;
                    let valid_id = |id: &str| Uuid::parse_str(id).is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == id);
                    for row in rows {
                        let (ids, product, namespace, source_generation, target_generation, deadline, epoch, class) = row.map_err(to_io_error)?;
                        let canonical_number = |text: &str| text.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == text);
                        if ids.iter().any(|id| !valid_id(id)) || product.as_deref().is_some_and(|id| !valid_id(id)) || namespace.is_empty() || source_generation < 0 || target_generation < 0 || !canonical_number(&deadline) || !canonical_number(&epoch) || !matches!(class.as_str(), "cli" | "mcp" | "callback") {
                            return Ok(true);
                        }
                    }
                    let reported = if exists("go_stable_agent_steer_settlements")? && exists("go_stable_agent_steer_reports")? {
                        "EXISTS(SELECT 1 FROM go_stable_agent_steer_settlements s JOIN go_stable_agent_steer_reports p ON p.request_id=s.request_id AND p.command_id=s.command_id AND p.delivery_id=s.delivery_id WHERE s.request_id=i.request_id AND s.command_id=i.command_id AND s.delivery_id=i.delivery_id)"
                    } else { "0" };
                    let expired = if exists("go_stable_agent_steer_expirations")? {
                        "EXISTS(SELECT 1 FROM go_stable_agent_steer_expirations x WHERE x.request_id=i.request_id AND x.command_id=i.command_id AND x.delivery_id=i.delivery_id)"
                    } else { "0" };
                    let any_expiration = if exists("go_stable_agent_steer_expirations")? {
                        "EXISTS(SELECT 1 FROM go_stable_agent_steer_expirations x WHERE x.request_id=i.request_id)"
                    } else { "0" };
                    let any_settlement = if exists("go_stable_agent_steer_settlements")? {
                        "EXISTS(SELECT 1 FROM go_stable_agent_steer_settlements s WHERE s.request_id=i.request_id)"
                    } else { "0" };
                    let any_report = if exists("go_stable_agent_steer_reports")? {
                        "EXISTS(SELECT 1 FROM go_stable_agent_steer_reports p WHERE p.request_id=i.request_id)"
                    } else { "0" };
                    // A marker is meaningful only with the same admission,
                    // command and receipt. Partial evidence fences both tasks.
                    let sql = format!(r#"SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents i
WHERE (i.source_task=?1 OR i.target_task=?1) AND NOT COALESCE(
 (i.phase='redacted' AND i.subject_json='null' AND i.action_json='null' AND i.receipt_json IS NULL)
 OR (EXISTS(SELECT 1 FROM go_stable_agent_prompt_admissions a JOIN stable_runtime_receipts r ON r.request_id=a.request_id
 WHERE a.request_id=i.request_id AND a.source_task=i.source_task AND a.target_task=i.target_task AND a.runtime_session_id=i.source_session AND a.generation=i.source_generation AND a.grant_id=i.grant_id AND a.class=i.class AND a.subject_json=i.subject_json AND a.deadline_ms=i.deadline_ms AND a.namespace=i.namespace AND a.runtime_instance=i.runtime_instance AND a.epoch=i.epoch AND r.session_id=i.source_task AND r.generation=i.source_generation AND r.class=i.class AND
 CASE WHEN json_valid(i.subject_json) AND json_valid(i.action_json) THEN
 json_extract(i.subject_json,'$.type')='agentPrompt' AND json_extract(i.subject_json,'$.taskId')=i.target_task AND json_type(i.subject_json,'$.prompt')='text' AND length(trim(json_extract(i.subject_json,'$.prompt')))>0 AND
 json_extract(i.action_json,'$.op')='steer' AND json_extract(i.action_json,'$.deliveryId')=i.delivery_id AND json_extract(i.action_json,'$.turnId')=i.turn_id AND json_type(i.action_json,'$.input')='text' AND length(trim(json_extract(i.action_json,'$.input')))>0 AND (SELECT count(*) FROM json_each(i.action_json))=4
 ELSE 0 END AND
 ((i.phase='prepared' AND i.product_turn_id IS NULL AND i.receipt_json IS NULL AND r.outcome='{{"outcome":"failed","detail":"agent prompt expired before steer dispatch"}}' AND {expired} AND NOT {any_settlement} AND NOT {any_report})
 OR (i.phase='recorded' AND i.product_turn_id IS NOT NULL AND r.outcome='{{"outcome":"completed","result":{{"type":"ack"}}}}' AND {reported} AND NOT {any_expiration} AND CASE WHEN json_valid(i.receipt_json) THEN json_extract(i.receipt_json,'$.commandId')=i.command_id AND (json_extract(i.receipt_json,'$.disposition.state')='providerAccepted' OR (json_extract(i.receipt_json,'$.disposition.state')='rejected' AND json_type(i.receipt_json,'$.disposition.detail')='text' AND json_extract(i.receipt_json,'$.disposition.code') IN ('unknownSession','generationMismatch','fenced','held','providerRefused','spawnFailed','invalidAction','requiresReplacement','alreadyResolved','unknownRequest','interrupted','capacity','stale'))) ELSE 0 END))
 )),0))"#);
                    let unresolved: bool = tx.query_row(&sql, [&id], |row| row.get(0)).map_err(to_io_error)?;
                    if unresolved { return Ok(true); }
                }
            }
            if exists("go_stable_switch_stops")? {
                let pending: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM go_stable_switch_stops WHERE task_id=?1)",
                    [&id],
                    |row| row.get(0),
                ).map_err(to_io_error)?;
                if pending {
                    return Ok(true);
                }
            }
            if exists("go_stable_config_intents")? {
                let mut columns = tx.prepare("PRAGMA table_info(go_stable_config_intents)").map_err(to_io_error)?;
                let names = columns.query_map([], |row| row.get::<_, String>(1)).map_err(to_io_error)?;
                let mut has_verification = false;
                for name in names {
                    has_verification |= name.map_err(to_io_error)? == "activation_verified";
                }
                let verified = if has_verification { "activation_verified" } else { "0" };
                let mut statement = tx.prepare(&format!("SELECT command_id, resolved, receipt_json, {verified} FROM go_stable_config_intents WHERE task_id=?1")).map_err(to_io_error)?;
                let rows = statement.query_map([&id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, i64>(3)?))).map_err(to_io_error)?;
                for row in rows {
                    let (command, resolved, receipt, verified) = row.map_err(to_io_error)?;
                    if resolved != 1 { return Ok(true); }
                    let Some(receipt) = receipt.and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok()) else { return Ok(true); };
                    if receipt.get("commandId").and_then(|v| v.as_str()) != Some(command.as_str()) { return Ok(true); }
                    let disposition = &receipt["disposition"];
                    let settled = match disposition["state"].as_str() {
                        Some("rejected") => disposition["code"].as_str().is_some_and(|code| !code.is_empty()) && disposition["detail"].is_string(),
                        Some("terminal") => match disposition["outcome"]["kind"].as_str() {
                            Some("completed") => verified == 1 && disposition["eventSequence"].as_u64().is_some_and(|seq| seq > 0),
                            Some("cancelled" | "interrupted" | "refused") => true,
                            _ => false,
                        },
                        _ => false,
                    };
                    if !settled { return Ok(true); }
                }
            }
            if !exists("go_stable_submission_intents")? {
                return Ok(false);
            }
            let mut columns = tx
                .prepare("PRAGMA table_info(go_stable_submission_intents)")
                .map_err(to_io_error)?;
            let names = columns
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(to_io_error)?;
            let mut has_phase = false;
            for name in names {
                has_phase |= name.map_err(to_io_error)? == "phase";
            }
            let phase = if has_phase { "phase" } else { "'attempting'" };
            let has_retired_checkpoints = exists("go_stable_retired_checkpoints")?;
            let mut statement = tx
                .prepare(&format!("SELECT submit_command_id, state, receipt_json, {phase}, runtime_instance, runtime_session_id, generation FROM go_stable_submission_intents WHERE task_id=?1"))
                .map_err(to_io_error)?;
            let rows = statement.query_map([&id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?, row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?, row.get::<_, String>(5)?, row.get::<_, i64>(6)?))
            }).map_err(to_io_error)?;
            for row in rows {
                let (command, state, receipt, phase, instance, runtime_session, generation) = row.map_err(to_io_error)?;
                if phase == "cancelled" && state == "attempting" && receipt.is_none() {
                    continue;
                }
                if phase != "attempting" || state != "recorded" {
                    return Ok(true);
                }
                let Some(receipt) = receipt.and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok()) else {
                    return Ok(true);
                };
                if receipt.get("commandId").and_then(|v| v.as_str()) != Some(command.as_str()) {
                    return Ok(true);
                }
                let disposition = &receipt["disposition"];
                let settled = match disposition["state"].as_str() {
                    Some("rejected") => disposition["code"].as_str().is_some_and(|code| !code.is_empty()) && disposition["detail"].is_string(),
                    Some("terminal") => matches!(disposition["outcome"]["kind"].as_str(), Some("completed" | "cancelled" | "interrupted" | "refused")),
                    _ => false,
                };
                if !settled {
                    return Ok(true);
                }
                if disposition["state"] == "terminal" {
                    match disposition.get("eventSequence") {
                        None | Some(serde_json::Value::Null) => {}
                        Some(sequence) => {
                            let Some(sequence) = sequence.as_u64().and_then(|n| i64::try_from(n).ok()) else {
                                return Ok(true);
                            };
                            // A host receipt may be terminal before replay has committed
                            // the corresponding transcript event to the product database.
                            let mut applied: bool = tx.query_row(
                                "SELECT EXISTS(SELECT 1 FROM stable_runtime_links WHERE session_id=?1 AND runtime_instance=?2 AND runtime_session_id=?3 AND generation=?4 AND applied_seq>=?5 AND status!='applying')",
                                params![id, instance, runtime_session, generation, sequence],
                                |row| row.get(0),
                            ).map_err(to_io_error)?;
                            if !applied && has_retired_checkpoints {
                                applied = tx.query_row(
                                    "SELECT EXISTS(SELECT 1 FROM go_stable_retired_checkpoints WHERE task_id=?1 AND runtime_instance=?2 AND runtime_session_id=?3 AND generation=?4 AND applied_seq>=?5)",
                                    params![id, instance, runtime_session, generation, sequence],
                                    |row| row.get(0),
                                ).map_err(to_io_error)?;
                            }
                            if !applied {
                                return Ok(true);
                            }
                        }
                    }
                }
            }
            Ok(false)
        })
    }

    pub fn load_or_fresh(&self, cwd: PathBuf) -> PersistedState {
        let mut state = self.load().unwrap_or_else(|_| {
            if cwd.parent().is_none() {
                PersistedState::empty()
            } else {
                PersistedState::fresh(cwd)
            }
        });
        state.ensure_runtime_session();
        // The session that opens on launch is the one session whose transcript
        // is needed immediately; the rest stay as list rows until selected.
        if let Some(selected) = state.selected_session
            && let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == selected)
        {
            let _ = self.hydrate(session);
        }
        state
    }

    fn read_app_settings(&self) -> io::Result<Option<AppSettings>> {
        let source = match fs::read(&self.app_settings_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut migrated = None;
                for path in &self.legacy_settings_paths {
                    match fs::read(path) {
                        Ok(bytes) => {
                            migrated = Some(bytes);
                            break;
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                migrated
            }
            Err(error) => return Err(error),
        };
        let Some(bytes) = source else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(to_io_error)
    }

    fn read_app_state(&self) -> io::Result<Option<AppState>> {
        let Ok(bytes) = fs::read(&self.app_state_path) else {
            return Ok(None);
        };
        // `state.json` used to be the pre-SQLite all-in-one store. Requiring a
        // format-specific version key makes that document (and malformed
        // app-managed state) safely reset instead of being migrated.
        let Ok(app_state) = serde_json::from_slice::<AppState>(&bytes) else {
            return Ok(None);
        };
        if app_state.app_state_version != APP_STATE_VERSION {
            return Ok(None);
        }
        Ok(Some(app_state))
    }

    fn write_app_settings(&self, settings: &AppSettings) -> io::Result<()> {
        if let Some(parent) = self.app_settings_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_vec_pretty(settings).map_err(to_io_error)?;
        let temporary = self.app_settings_path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, &self.app_settings_path)
    }

    fn write_app_state(&self, app_state: &AppState) -> io::Result<()> {
        if let Some(parent) = self.app_state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_vec_pretty(app_state).map_err(to_io_error)?;
        let temporary = self.app_state_path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, &self.app_state_path)
    }

    pub fn load(&self) -> io::Result<PersistedState> {
        let connection = self.open()?;
        let mut state = PersistedState::empty();

        // Missing JSON files mean defaults; the database remains the source of
        // truth for projects and sessions.
        let app_settings_missing = self.desktop_files && !self.app_settings_path.is_file();
        let app_settings = if self.desktop_files {
            self.read_app_settings()?
        } else {
            None
        };
        if let Some(settings) = app_settings {
            state.apply_app_settings(settings);
        }
        let app_state = if self.desktop_files {
            self.read_app_state()?
        } else {
            None
        };
        let app_state_missing = app_state.is_none();
        if let Some(app_state) = app_state {
            state.apply_app_state(app_state);
        }

        let mut projects = connection
            .prepare("SELECT id, name, path, created_at, bookmark, temporary, starred, friend_peer_id, kind, submissions_enabled, qa_branch FROM projects ORDER BY position")
            .map_err(to_io_error)?;
        state.projects = projects
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<Vec<u8>>>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, bool>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, bool>(9)?,
                    row.get::<_, Option<String>>(10)?,
                ))
            })
            .map_err(to_io_error)?
            .filter_map(Result::ok)
            .filter_map(
                |(
                    id,
                    name,
                    path,
                    created_at,
                    bookmark,
                    temporary,
                    starred,
                    friend_peer_id,
                    kind,
                    submissions_enabled,
                    qa_branch,
                )| {
                    Some(Project {
                        id: Uuid::parse_str(&id).ok()?,
                        name,
                        path: PathBuf::from(path),
                        bookmark,
                        created_at: created_at as u64,
                        temporary,
                        starred,
                        submissions_enabled,
                        qa_branch,
                        friend_peer_id,
                        kind: kind.and_then(|tag| {
                            serde_json::from_value(serde_json::Value::String(tag)).ok()
                        }),
                        resolved_name: None,
                    })
                },
            )
            .collect();
        drop(projects);

        // Only the columns the session list needs. Transcripts and messages are
        // fetched per session by `hydrate`, so startup cost does not grow with
        // how much history exists.
        let mut sessions = connection
            .prepare(&format!("{SESSION_COLUMNS_QUERY} ORDER BY updated_at"))
            .map_err(to_io_error)?;
        let mut persisted_sessions = HashSet::new();
        state.sessions = sessions
            .query_map([], session_columns)
            .map_err(to_io_error)?
            .filter_map(Result::ok)
            .filter_map(|row| {
                let session = session_skeleton(row)?;
                persisted_sessions.insert(session.id);
                Some(session)
            })
            .collect();
        drop(sessions);

        state.migrate_loaded();
        let app_settings = state.app_settings();
        let app_settings_are_saved = !self.desktop_files
            || !app_settings_missing
            || self.write_app_settings(&app_settings).is_ok();
        let app_state = state.app_state();
        let app_state_is_saved = if !self.desktop_files {
            true
        } else if app_state_missing {
            // Persist the random installation ID before the first analytics
            // event is sent. Failure must not discard valid database state.
            self.write_app_state(&app_state).is_ok()
        } else {
            true
        };

        let mut storage = self.storage.lock();
        *storage = Some(Storage {
            connection,
            transcript_indexes: TranscriptWriteCache::default(),
            // A fresh connection has written nothing yet. Sessions loaded here
            // are skeletons anyway, so the first save of one is a full write.
            written_messages: HashMap::new(),
            detail_write_versions: HashMap::new(),
            terminal_checkpoints: HashMap::new(),
            saved_projects: 0,
            saved_app_settings: if app_settings_are_saved {
                fingerprint(&serde_json::to_string(&app_settings).map_err(to_io_error)?)
            } else {
                0
            },
            saved_app_state: if app_state_is_saved {
                fingerprint(&serde_json::to_string(&app_state).map_err(to_io_error)?)
            } else {
                0
            },
        });
        *self.persisted_sessions.lock() = persisted_sessions;
        drop(storage);
        {
            let mut versions = self.metadata_versions.lock();
            for session in &state.sessions {
                if versions
                    .get(&session.id)
                    .is_none_or(|(revision, _)| *revision < session.metadata_revision)
                {
                    versions.insert(
                        session.id,
                        (
                            session.metadata_revision,
                            waku_protocol::task_metadata::TaskMetadata::capture(session),
                        ),
                    );
                }
            }
        }
        Ok(state)
    }

    /// Fills in a session's transcript, turns and messages.
    ///
    /// Startup loads only list columns, so this runs when a session is first
    /// selected. It reads one row plus that session's messages — cheap enough
    /// to do inline, and a no-op once the session is already loaded.
    pub fn hydrate(&self, session: &mut AgentSession) -> io::Result<()> {
        if session.detail_loaded {
            return Ok(());
        }
        match self.load_session_detail(session.id)? {
            Some(stored) => apply_session_detail(session, stored),
            // A session with no row has nothing stored to load; it is already
            // whole.
            None => session.detail_loaded = true,
        }
        Ok(())
    }

    /// Reads one session's stored detail row and messages.
    ///
    /// The read runs on its own connection, so it never queues behind the
    /// shared storage lock a save is holding for its write transaction — WAL
    /// gives the reader a consistent snapshot either way. The returned
    /// session is the stored blob verbatim plus its messages: its list
    /// columns may lag the sessions table (which gets column-only writes), so
    /// callers merge with [`apply_session_detail`] instead of adopting it.
    pub fn load_session_detail(&self, session_id: Uuid) -> io::Result<Option<AgentSession>> {
        self.with_reader(|connection| {
            // Keep the detail and message queries on the same WAL snapshot.
            let transaction = connection.transaction().map_err(to_io_error)?;
            read_session_detail(&transaction, session_id)
        })
    }

    /// One bounded read of the flattened transcript index. `None` means the
    /// session has no head row — it predates the index and needs a one-time
    /// [`StateStore::convert_transcript`] before bounded reads work.
    pub fn read_transcript_window(
        &self,
        session_id: Uuid,
        target: &TranscriptWindowTarget,
        max_entries: u32,
        max_bytes: u32,
        known_revision: Option<u64>,
    ) -> io::Result<Option<TranscriptWindow>> {
        self.read_transcript_window_with_options(
            session_id, target, max_entries, max_bytes, known_revision, false,
        )
    }

    pub fn read_transcript_window_with_options(
        &self,
        session_id: Uuid,
        target: &TranscriptWindowTarget,
        max_entries: u32,
        max_bytes: u32,
        known_revision: Option<u64>,
        defer_navigation: bool,
    ) -> io::Result<Option<TranscriptWindow>> {
        self.with_reader(|connection| {
            let transaction = connection.transaction().map_err(to_io_error)?;
            crate::transcript_index::read_transcript_window(
                &transaction,
                session_id,
                target,
                max_entries,
                max_bytes,
                known_revision,
                defer_navigation,
            )
        })
    }

    /// Range-read one stored payload field — a message body's continuation
    /// or an activity's out-of-line bulk field.
    pub fn read_transcript_payload(
        &self,
        session_id: Uuid,
        entry_id: Uuid,
        field: TranscriptPayloadField,
        expected_revision: Option<u64>,
        offset: u64,
        limit: u64,
    ) -> io::Result<Option<TranscriptPayload>> {
        self.with_reader(|connection| {
            let transaction = connection.transaction().map_err(to_io_error)?;
            crate::transcript_index::read_transcript_payload(
                &transaction,
                session_id,
                entry_id,
                field,
                expected_revision,
                offset,
                limit,
            )
        })
    }

    /// Literal search across the whole retained transcript — conversation
    /// bodies and lazy tool fields — without shipping history to the client.
    pub fn find_transcript(
        &self,
        session_id: Uuid,
        request: &TranscriptFindRequest,
    ) -> io::Result<TranscriptFindResult> {
        self.with_reader(|connection| {
            crate::transcript_index::find_transcript(connection, session_id, request)
        })
    }

    /// Head revision for cheap "did anything change" checks; `None` when the
    /// session is unconverted.
    pub fn transcript_revision(&self, session_id: Uuid) -> io::Result<Option<u64>> {
        self.with_reader(|connection| {
            connection
                .query_row(
                    "SELECT revision FROM transcript_heads WHERE session_id = ?1",
                    params![session_id.to_string()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map(|revision| revision.map(|revision| revision as u64))
                .map_err(to_io_error)
        })
    }

    /// Builds the flattened index for a session saved before the index
    /// existed. Reads the legacy detail + messages inside one write
    /// transaction and leaves the head row that marks the session converted.
    /// Returns false when the session has no detail row at all.
    pub fn convert_transcript(&self, session_id: Uuid) -> io::Result<bool> {
        let mut guard = self.storage.lock();
        let Some(storage) = guard.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "state store is not open",
            ));
        };
        let transaction = storage
            .connection
            .unchecked_transaction()
            .map_err(to_io_error)?;
        if crate::transcript_index::has_head(&transaction, &session_id.to_string())? {
            return Ok(true);
        }
        let Some(session) = read_session_detail(&transaction, session_id)? else {
            return Ok(false);
        };
        let flat = flatten_transcript(&session, &[], None, None);
        write_transcript_index(
            &transaction,
            &session,
            &flat,
            None,
            ToolTextComparison::Bytes {
                cached_bytes_are_current: false,
            },
        )?;
        transaction.commit().map_err(to_io_error)?;
        storage.transcript_indexes.remove(session_id);
        Ok(true)
    }

    /// Sessions with a detail row but no index head — the pre-index backlog —
    /// newest first, so a background sweep converts warm history first.
    pub fn unconverted_transcripts(&self, limit: usize) -> io::Result<Vec<Uuid>> {
        let connection = self.open()?;
        let mut statement = connection
            .prepare(
                "SELECT d.session_id FROM session_details d
                 LEFT JOIN transcript_heads h ON h.session_id = d.session_id
                 INNER JOIN sessions s ON s.id = d.session_id
                 WHERE h.session_id IS NULL
                 ORDER BY s.updated_at DESC
                 LIMIT ?1",
            )
            .map_err(to_io_error)?;
        let ids = statement
            .query_map(params![limit as i64], |row| row.get::<_, String>(0))
            .map_err(to_io_error)?
            .filter_map(|row| row.ok())
            .filter_map(|id| Uuid::parse_str(&id).ok())
            .collect();
        Ok(ids)
    }

    /// Reads a turn checkpoint from the session detail row without loading
    /// its message history. The detail JSON deliberately excludes messages,
    /// which live in their own table.
    pub fn load_turn_checkpoint(
        &self,
        session_id: Uuid,
        turn_count: usize,
    ) -> io::Result<Option<Checkpoint>> {
        let connection = self.open()?;
        let data = connection
            .query_row(
                "SELECT detail.data FROM session_details AS detail
                 INNER JOIN sessions ON sessions.id = detail.session_id
                 WHERE sessions.id = ?1",
                params![session_id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(to_io_error)?;
        let Some(data) = data else {
            return Ok(None);
        };
        let session = serde_json::from_str::<AgentSession>(&data).map_err(to_io_error)?;
        Ok(session
            .turns
            .into_iter()
            .find(|turn| turn.turn_count == turn_count)
            .and_then(|turn| turn.checkpoint))
    }

    /// Saves a turn checkpoint without snapshotting or serializing the live
    /// task state. The UPDATE is intentionally conditional on both rows still
    /// existing, so a late capture cannot recreate a deleted session.
    pub fn save_turn_checkpoint(
        &self,
        session_id: Uuid,
        turn_count: usize,
        identity: &TurnCheckpointIdentity,
        checkpoint: &Checkpoint,
    ) -> io::Result<Option<Checkpoint>> {
        if checkpoint.turn_count != turn_count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "checkpoint turn count does not match its storage key",
            ));
        }

        let remaining = crate::checkpoint::remaining_capture_time()
            .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error.to_string()))?;
        let mut guard = if let Some(timeout) = remaining {
            self.storage.try_lock_for(timeout).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for the checkpoint storage lock",
                )
            })?
        } else {
            self.storage.lock()
        };
        if guard.is_none() {
            *guard = Some(Storage {
                connection: self.open()?,
                transcript_indexes: TranscriptWriteCache::default(),
                written_messages: HashMap::new(),
                detail_write_versions: HashMap::new(),
                terminal_checkpoints: HashMap::new(),
                saved_projects: 0,
                saved_app_settings: 0,
                saved_app_state: 0,
            });
        }
        let storage = guard.as_mut().expect("storage opened above");
        let transaction = storage
            .connection
            .unchecked_transaction()
            .map_err(to_io_error)?;
        let key = session_id.to_string();
        let data = transaction
            .query_row(
                "SELECT detail.data FROM session_details AS detail
                 INNER JOIN sessions ON sessions.id = detail.session_id
                 WHERE sessions.id = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(to_io_error)?;
        let Some(data) = data else {
            return Ok(None);
        };
        let mut session = serde_json::from_str::<AgentSession>(&data).map_err(to_io_error)?;
        if session.id != session_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "stored checkpoint session id does not match its row",
            ));
        }
        if session.history_generation != identity.history_generation {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "checkpoint belongs to obsolete task history",
            ));
        }
        let Some(turn) = session
            .turns
            .iter_mut()
            .find(|turn| turn.turn_count == turn_count && turn.id == identity.turn_id)
        else {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "checkpoint turn was removed or replaced",
            ));
        };
        if let Some(existing) = turn
            .checkpoint
            .as_ref()
            .filter(|checkpoint| is_terminal_checkpoint(checkpoint))
        {
            let existing = existing.clone();
            storage
                .terminal_checkpoints
                .entry(session_id)
                .or_default()
                .insert(turn_count, existing.clone());
            return Ok(Some(existing));
        }
        turn.checkpoint = Some(checkpoint.clone());
        let data = session_data(&session, false)?;
        crate::checkpoint::remaining_capture_time()
            .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error.to_string()))?;
        let updated = transaction
            .execute(
                "UPDATE session_details SET data = ?2
                 WHERE session_id = ?1
                   AND EXISTS (SELECT 1 FROM sessions WHERE id = ?1)",
                params![key, data],
            )
            .map_err(to_io_error)?;
        if updated == 0 {
            return Ok(None);
        }
        crate::checkpoint::remaining_capture_time()
            .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error.to_string()))?;
        transaction.commit().map_err(to_io_error)?;
        self.persisted_sessions.lock().insert(session_id);
        storage
            .terminal_checkpoints
            .entry(session_id)
            .or_default()
            .insert(turn_count, checkpoint.clone());
        Ok(Some(checkpoint.clone()))
    }

    /// Rewrites up to `limit` session detail rows whose archive is older than
    /// `archived_before`: each keeps its activity skeletons (kind, title,
    /// status, changed-file list) while tool output, arguments, reasoning,
    /// inline diffs and images are stripped, and the row is marked
    /// `details_pruned` so later sweeps skip it without parsing. Returns the
    /// number of rows rewritten — the caller keeps scheduling batches while
    /// it stays nonzero.
    ///
    /// Boss chats are exempt: `boss_project` names the Boss-owned project a
    /// boss chat lives in, and a row there without a `planning` marker is a
    /// chat — rotation archives it while the user still reads its command
    /// output, so it keeps full detail for the archive's life. Employee and
    /// planning sessions prune like any task; `Uuid::nil` exempts nothing.
    /// `protected_sessions` excludes live and recently expired employees
    /// before the batch limit, so protected rows cannot starve the sweep.
    /// There is no size cap that overrides this retention exemption.
    ///
    /// Runs under the storage lock like a save rather than on a private
    /// connection, so the batch transaction never races the writer
    /// `write_batch` holds. `limit` bounds the lock hold: detail blobs run
    /// hundreds of kilobytes, so a small batch parses and re-serializes in
    /// the tens of milliseconds.
    ///
    /// The `instr` pre-filter skips rows already carrying the flag without
    /// parsing them — a stray `"details_pruned"` literal inside retained
    /// tool text can hide a row from pruning, which the full archive purge
    /// still collects at the outer retention window.
    pub fn prune_archived_session_details(
        &self,
        archived_before: u64,
        limit: usize,
        boss_project: Uuid,
        protected_sessions: &HashSet<Uuid>,
    ) -> io::Result<usize> {
        let mut guard = self.storage.lock();
        if guard.is_none() {
            *guard = Some(Storage {
                connection: self.open()?,
                transcript_indexes: TranscriptWriteCache::default(),
                written_messages: HashMap::new(),
                detail_write_versions: HashMap::new(),
                terminal_checkpoints: HashMap::new(),
                saved_projects: 0,
                saved_app_settings: 0,
                saved_app_state: 0,
            });
        }
        let storage = guard.as_mut().expect("storage opened above");
        let transaction = storage
            .connection
            .unchecked_transaction()
            .map_err(to_io_error)?;
        let protected_sessions = serde_json::to_string(protected_sessions).map_err(to_io_error)?;
        let rows: Vec<(String, String)> = transaction
            .prepare(
                "SELECT detail.session_id, detail.data FROM session_details AS detail
                 INNER JOIN sessions ON sessions.id = detail.session_id
                 WHERE sessions.archived_at IS NOT NULL
                   AND sessions.archived_at < ?1
                   AND sessions.id NOT IN (SELECT value FROM json_each(?4))
                   AND instr(detail.data, '\"details_pruned\"') = 0
                   AND (sessions.project_id <> ?2 OR sessions.planning IS NOT NULL)
                 ORDER BY sessions.archived_at
                 LIMIT ?3",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(
                        params![
                            archived_before as i64,
                            boss_project.to_string(),
                            limit as i64,
                            protected_sessions
                        ],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )?
                    .collect()
            })
            .map_err(to_io_error)?;

        let mut pruned = 0;
        for (session_id, data) in rows {
            let Ok(mut session) = serde_json::from_str::<AgentSession>(&data) else {
                continue;
            };
            if session.details_pruned {
                continue;
            }
            session.prune_transcript_payloads();
            // `session_data` keeps the stored shape — `messages` belongs to
            // its own table and must not round-trip into the blob.
            let data = session_data(&session, false)?;
            // The EXISTS re-check keeps a session unarchived between the
            // scan and this write from losing payloads it is using again.
            let updated = transaction
                .execute(
                    "UPDATE session_details SET data = ?2, tool_text_fields = 0
                     WHERE session_id = ?1
                       AND EXISTS (SELECT 1 FROM sessions
                                   WHERE id = ?1
                                     AND archived_at IS NOT NULL
                                     AND archived_at < ?3)",
                    params![session_id, data, archived_before as i64],
                )
                .map_err(to_io_error)?;
            if updated > 0 {
                pruned += updated;
                crate::transcript_index::prune_transcript_index(&transaction, &session_id)?;
            }
        }
        transaction.commit().map_err(to_io_error)?;
        if pruned > 0 {
            storage.transcript_indexes.recent.clear();
            self.activity_fingerprints.lock().clear();
        }
        Ok(pruned)
    }

    /// Persist the landing columns without snapshotting task detail. The
    /// resident catalog is unlocked before this runs, so a newer turn or
    /// landing may already have written a later work activity.
    pub fn write_landing_activity(
        &self,
        updates: &[(Uuid, Option<TaskWorkActivity>, Option<u64>)],
    ) -> io::Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        let mut connection = self.open()?;
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(to_io_error)?;
        for (id, activity, landed_at) in updates {
            let id = id.to_string();
            let current: Option<Option<String>> = transaction
                .query_row(
                    "SELECT work_activity FROM sessions WHERE id = ?1",
                    [&id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(to_io_error)?;
            let Some(current) = current else { continue };
            let current = current.and_then(|value| serde_json::from_str(&value).ok());
            let activity = current.max(*activity);
            let activity = activity
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(to_io_error)?;
            transaction
                .execute(
                    "UPDATE sessions SET work_activity = ?2, landed_at = COALESCE(landed_at, ?3)
                     WHERE id = ?1",
                    params![id, activity, landed_at],
                )
                .map_err(to_io_error)?;
        }
        transaction.commit().map_err(to_io_error)
    }

    /// Persists whatever the app marked as changed, so a streaming turn writes
    /// one session row and a selection change writes no rows at all.
    pub fn save(&self, state: &mut PersistedState) -> io::Result<()> {
        let batch = self.borrow_save_batch(state);
        self.write_batch_with_checkpoint(&batch, None)?;
        state.dirty_sessions.clear();
        Ok(())
    }

    /// Commit the transcript and its host replay cursor in the same SQLite
    /// transaction. The caller holds the state lock while checkpointing.
    pub fn save_stable_checkpoint(
        &self,
        state: &mut PersistedState,
        applying: &StableLinkRow,
        sequence: u64,
    ) -> io::Result<()> {
        if applying.status != "applying" || sequence <= applying.applied_seq {
            return Err(io::Error::other("invalid stable-runtime checkpoint"));
        }
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == applying.session_id)
            .ok_or_else(|| io::Error::other("stable-runtime session is missing"))?;
        if !session.detail_loaded || !session.has_started() || session.incognito {
            return Err(io::Error::other(
                "stable-runtime checkpoint requires a loaded, persistent session",
            ));
        }
        state.mark_session_dirty(applying.session_id);
        let batch = self.borrow_save_batch(state);
        self.write_batch_with_checkpoint(&batch, Some((applying, sequence)))?;
        state.dirty_sessions.clear();
        Ok(())
    }

    /// Snapshots everything one save writes while the caller still holds the
    /// state lock, so the write itself — serialization plus the SQLite
    /// transaction — can run without it. Sessions entered state through a
    /// path that marks them dirty, so the dirty set is the complete write set.
    ///
    /// Callers that drop the state lock between `save_batch` and `write_batch`
    /// should remove `batch.dirty_ids` from the live dirty set up front and
    /// re-mark them if the write fails: a session re-dirtied mid-write then
    /// keeps its flag instead of losing it to a stale clear.
    pub fn save_batch(&self, state: &mut PersistedState) -> SaveBatch {
        let batch = self.borrow_save_batch(state);
        SaveBatch {
            catalog: batch.catalog,
            write_session_columns: batch.write_session_columns,
            version: batch.version,
            sessions: batch.sessions.into_iter().cloned().collect(),
            dirty_ids: batch.dirty_ids,
        }
    }

    /// Synchronous saves already have exclusive access to the live state.
    /// Borrow the transcript through commit and leave cloning to callers
    /// that need to release their state lock before writing.
    fn borrow_save_batch<'a>(&self, state: &'a mut PersistedState) -> SaveBatch<&'a AgentSession> {
        // Only changed sessions can hold a new inline payload, so the blob walk
        // follows the same set rather than every transcript on every save.
        // Incognito sessions are excluded here too — externalizing would leak
        // message payloads to the blob store even with no session row written.
        let dirty = state.dirty_sessions.clone();
        externalize_blobs(
            state
                .sessions
                .iter_mut()
                .filter(|session| dirty.contains(&session.id) && !session.incognito),
            &self.blobs,
        );

        // A draft that has not started yet owns no row, so it counts as
        // removed until it does. Incognito sessions never own rows: they stay
        // out of `live_ids` (harmless — the delete sweep only walks
        // `persisted_sessions`, which they never enter) and skip both upserts.
        let live_ids = state
            .sessions
            .iter()
            .filter(|session| (session.has_started() || session.boss_managed) && !session.incognito)
            .map(|session| session.id)
            .collect();
        let persisted = self.persisted_sessions.lock().clone();
        {
            let known_ids = state
                .sessions
                .iter()
                .map(|session| session.id)
                .collect::<HashSet<_>>();
            let mut versions = self.metadata_versions.lock();
            versions.retain(|id, _| known_ids.contains(id));
            for session in state.sessions.iter_mut().filter(|session| {
                (session.has_started() || session.boss_managed)
                    && (dirty.contains(&session.id) || !persisted.contains(&session.id))
            }) {
                prepare_session_metadata(session, &mut versions);
            }
        }
        let sessions = state
            .sessions
            .iter()
            .filter(|session| {
                if (!session.has_started() && !session.boss_managed) || session.incognito {
                    return false;
                }
                // A skeleton's empty transcript means "not fetched", not
                // "empty" — it writes list columns only, and only when dirty.
                if !session.detail_loaded {
                    return dirty.contains(&session.id);
                }
                dirty.contains(&session.id) || !persisted.contains(&session.id)
            })
            .collect();
        SaveBatch {
            write_session_columns: true,
            catalog: Some(SaveCatalog {
                app_settings: state.app_settings(),
                app_state: state.app_state(),
                projects: state.projects.clone(),
                live_ids,
            }),
            sessions,
            dirty_ids: dirty,
            version: self.next_save_version.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Snapshot only the dirty session a transcript read needs. First
    /// persistence still goes through the catalog so a new task and its
    /// project are written together.
    pub fn transcript_read_batch(&self, state: &mut PersistedState, id: Uuid) -> Option<SaveBatch> {
        if !state.is_session_dirty(id) {
            return None;
        }
        let session = state.sessions.iter_mut().find(|session| session.id == id)?;
        if session.incognito || !(session.has_started() || session.boss_managed) {
            return None;
        }
        if !self.persisted_sessions.lock().contains(&id) {
            return Some(self.save_batch(state));
        }
        externalize_blobs(std::iter::once(&mut *session), &self.blobs);
        prepare_session_metadata(session, &mut self.metadata_versions.lock());
        Some(SaveBatch {
            catalog: None,
            write_session_columns: true,
            sessions: vec![session.clone()],
            dirty_ids: HashSet::from([id]),
            version: self.next_save_version.fetch_add(1, Ordering::Relaxed),
        })
    }

    /// Snapshot a receipt's session detail under the caller's state lock.
    /// Only the detail of an existing session is eligible for this write.
    pub fn landing_receipt_batch(&self, session: &AgentSession) -> SaveBatch {
        SaveBatch {
            catalog: None,
            write_session_columns: false,
            sessions: vec![session.clone()],
            dirty_ids: HashSet::new(),
            version: self.next_save_version.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn write_landing_receipt_batch(&self, mut batch: SaveBatch) -> io::Result<()> {
        externalize_blobs(batch.sessions.iter_mut(), &self.blobs);
        self.write_batch(&batch)
    }

    /// Writes one snapshotted batch. Holds only the storage lock, so it can
    /// run after the caller's state lock is released.
    pub fn write_batch(&self, batch: &SaveBatch) -> io::Result<()> {
        self.write_batch_with_checkpoint(batch, None)
    }

    /// Host for an atomic Boss/session save. The caller retains the task-state
    /// lock and clears only this batch's dirty marks after a successful commit.
    pub fn session_commit<'a>(
        &'a self,
        batch: &'a SaveBatch,
    ) -> impl waku_boss::SessionCommit + 'a {
        SessionBatchCommit { store: self, batch }
    }

    fn write_batch_with_checkpoint(
        &self,
        batch: &SaveBatch<impl Borrow<AgentSession>>,
        checkpoint: Option<(&StableLinkRow, u64)>,
    ) -> io::Result<()> {
        self.write_batch_joint(batch, checkpoint, None)
    }

    fn write_batch_joint(
        &self,
        batch: &SaveBatch<impl Borrow<AgentSession>>,
        checkpoint: Option<(&StableLinkRow, u64)>,
        mut boss: Option<&mut dyn FnMut(&rusqlite::Transaction<'_>) -> anyhow::Result<()>>,
    ) -> io::Result<()> {
        let mut measurement = WriteMeasurement::new(if boss.is_some() {
            "sessions_boss"
        } else {
            "sessions"
        });
        // These projections depend only on the batch snapshot. A receipt for
        // an archived session can be pruned under the transaction, so prepare
        // that one after the database check instead.
        let prepared = batch
            .sessions
            .iter()
            .map(Borrow::borrow)
            .map(|session| {
                (session.detail_loaded
                    && (batch.catalog.is_some()
                        || session.archived_at.is_none()
                        || session.details_pruned))
                    .then(|| {
                        let previous = self
                            .activity_fingerprints
                            .lock()
                            .iter()
                            .find(|(id, _)| *id == session.id)
                            .map(|(_, cached)| Arc::clone(cached));
                        PreparedSessionDetail::new(session, previous)
                    })
                    .transpose()
            })
            .collect::<io::Result<Vec<_>>>()?;
        let started = Instant::now();
        let mut guard = self.storage.lock();
        measurement.storage_waited(started.elapsed());
        if guard.is_none() {
            *guard = Some(Storage {
                connection: self.open()?,
                transcript_indexes: TranscriptWriteCache::default(),
                written_messages: HashMap::new(),
                detail_write_versions: HashMap::new(),
                terminal_checkpoints: HashMap::new(),
                saved_projects: 0,
                saved_app_settings: 0,
                saved_app_state: 0,
            });
        }
        let storage = guard.as_mut().expect("storage opened above");

        if self.desktop_files
            && let Some(catalog) = &batch.catalog
        {
            let app_settings_fingerprint =
                fingerprint(&serde_json::to_string(&catalog.app_settings).map_err(to_io_error)?);
            if app_settings_fingerprint != storage.saved_app_settings {
                self.write_app_settings(&catalog.app_settings)?;
                storage.saved_app_settings = app_settings_fingerprint;
            }

            let app_state_fingerprint =
                fingerprint(&serde_json::to_string(&catalog.app_state).map_err(to_io_error)?);
            if app_state_fingerprint != storage.saved_app_state {
                self.write_app_state(&catalog.app_state)?;
                storage.saved_app_state = app_state_fingerprint;
            }
        }

        let _sync = if boss.is_some() {
            Some(FullSync::new(&storage.connection)?)
        } else {
            None
        };
        let projects_fingerprint = batch
            .catalog
            .as_ref()
            .map(|catalog| serde_json::to_string(&catalog.projects).map(|json| fingerprint(&json)))
            .transpose()
            .map_err(to_io_error)?;
        let removed = batch.catalog.as_ref().map_or_else(Vec::new, |catalog| {
            self.persisted_sessions
                .lock()
                .difference(&catalog.live_ids)
                .copied()
                .collect()
        });
        measurement.prepared();
        if batch.sessions.is_empty()
            && removed.is_empty()
            && projects_fingerprint.is_none_or(|fingerprint| fingerprint == storage.saved_projects)
            && checkpoint.is_none()
            && boss.is_none()
        {
            measurement.sample.success = true;
            return Ok(());
        }
        let started = Instant::now();
        let result = rusqlite::Transaction::new_unchecked(
            &storage.connection,
            rusqlite::TransactionBehavior::Immediate,
        );
        measurement.waited(started.elapsed());
        let transaction = result.map_err(to_io_error)?;
        let started = Instant::now();
        let changes_before = transaction.total_changes();
        storage
            .transcript_indexes
            .invalidate_external_writes(&transaction)?;
        if let (Some(catalog), Some(projects_fingerprint)) = (&batch.catalog, projects_fingerprint)
            && projects_fingerprint != storage.saved_projects
        {
            transaction
                .execute("DELETE FROM projects", [])
                .map_err(to_io_error)?;
            for (position, project) in catalog.projects.iter().enumerate() {
                transaction
                    .execute(
                        INSERT_PROJECT,
                        params![
                            project.id.to_string(),
                            project.name,
                            project.path.to_string_lossy(),
                            project.bookmark,
                            position as i64,
                            project.created_at as i64,
                            project.temporary,
                            project.starred,
                            project.submissions_enabled,
                            project.qa_branch,
                            project.friend_peer_id,
                            project.kind.map_or(rusqlite::types::Value::Null, |kind| {
                                rusqlite::types::Value::Text(tag_of(kind))
                            })
                        ],
                    )
                    .map_err(to_io_error)?;
            }
        }

        // Applied only after the commit below, so a transaction that rolls back
        // does not leave this connection believing rows it never wrote are on
        // disk — which would make the next save skip them for good.
        let mut written_messages = Vec::new();
        let mut written_indexes = Vec::new();
        let mut persisted_checkpoints = Vec::new();
        let mut persisted_sessions = Vec::new();
        for (session, prepared) in batch.sessions.iter().map(Borrow::borrow).zip(prepared) {
            // A batch can be prepared before rewind and acquire this writer
            // after its commit. Fence the detail/message/index write in this
            // same transaction, including after daemon restart.
            let stored_generation: Option<u64> = transaction
                .query_row(
                    "SELECT history_generation FROM sessions WHERE id = ?1",
                    params![session.id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(to_io_error)?;
            if stored_generation.is_some_and(|generation| {
                generation > session.history_generation
                    || (!session.detail_loaded && generation != session.history_generation)
            }) {
                continue;
            }
            if batch.catalog.is_none()
                && (stored_generation.is_none()
                    || (!batch.write_session_columns
                        && stored_generation != Some(session.history_generation))
                    || storage
                        .detail_write_versions
                        .get(&session.id)
                        .is_some_and(|&version| version > batch.version))
            {
                // Scoped writes cannot create a task or revive deleted history.
                continue;
            }
            if batch.write_session_columns {
                transaction
                    .execute(
                        UPSERT_SESSION,
                        rusqlite::params_from_iter(session_params(session)),
                    )
                    .map_err(to_io_error)?;
                persisted_sessions.push(session.id);
            }
            if !session.detail_loaded
                || storage
                    .detail_write_versions
                    .get(&session.id)
                    .is_some_and(|&version| version > batch.version)
            {
                continue;
            }
            // A receipt on an old archived task can race the background prune.
            // The receipt must not restore payloads that were already dropped.
            let pruned;
            let session = if batch.catalog.is_none()
                && session.archived_at.is_some()
                && !session.details_pruned
                && transaction
                    .query_row(
                        "SELECT COALESCE(json_extract(data, '$.details_pruned'), 0)
                         FROM session_details WHERE session_id = ?1",
                        [session.id.to_string()],
                        |row| row.get::<_, bool>(0),
                    )
                    .optional()
                    .map_err(to_io_error)?
                    .unwrap_or(false)
            {
                let mut archived = session.clone();
                archived.prune_transcript_payloads();
                pruned = archived;
                &pruned
            } else {
                session
            };
            let checkpoint_cache = terminal_checkpoints_for_session(
                session,
                storage.terminal_checkpoints.get(&session.id),
            );
            let prepared = match prepared {
                Some(prepared) => prepared,
                None => PreparedSessionDetail::new(session, None)?,
            };
            let data = session_data_with_checkpoints(prepared.detail, session, &checkpoint_cache)?;
            transaction
                .execute(
                    UPSERT_SESSION_DETAIL,
                    params![
                        session.id.to_string(),
                        data,
                        prepared.tool_text_fields as i64
                    ],
                )
                .map_err(to_io_error)?;
            let cached_index = storage.transcript_indexes.get(session.id);
            let messages = write_messages(
                &transaction,
                session,
                &prepared.message_fingerprints,
                storage
                    .written_messages
                    .get(&session.id)
                    .map_or(&[], Vec::as_slice),
                cached_index.is_some(),
            )?;
            persisted_checkpoints.push((session.id, checkpoint_cache));
            // The flattened index lives in the same transaction so it can
            // never disagree with the detail/messages it derives from.
            let tool_text_comparison = if prepared.tool_text_fields == 0 {
                ToolTextComparison::Fingerprint
            } else {
                let cached_bytes_are_current = cached_index.is_some()
                    && prepared
                        .previous_activity_fingerprints
                        .as_ref()
                        .is_some_and(|previous| {
                            // The preparation snapshot may predate an intervening
                            // save. Trust byte equality only with the same commit.
                            self.activity_fingerprints
                                .lock()
                                .iter()
                                .any(|(id, current)| {
                                    *id == session.id && Arc::ptr_eq(previous, current)
                                })
                        });
                ToolTextComparison::Bytes {
                    cached_bytes_are_current,
                }
            };
            let index = write_transcript_index(
                &transaction,
                session,
                &prepared.entries,
                cached_index,
                tool_text_comparison,
            )?;
            // Message IDs are global. Importing a row can change its owner
            // even on this connection, where data_version stays unchanged.
            if !messages.displaced_tasks.is_empty() {
                storage
                    .transcript_indexes
                    .recent
                    .retain(|(id, _)| !messages.displaced_tasks.contains(id));
                written_indexes.retain(|(id, _, _)| !messages.displaced_tasks.contains(id));
            }
            written_messages.push((session.id, messages.fingerprints));
            if messages.unique_ids {
                written_indexes.push((session.id, index, prepared.activity_fingerprints));
            } else {
                storage.transcript_indexes.remove(session.id);
            }
        }

        for id in &removed {
            let key = id.to_string();
            transaction
                .execute("DELETE FROM sessions WHERE id = ?1", params![key])
                .map_err(to_io_error)?;
            transaction
                .execute(
                    "DELETE FROM session_details WHERE session_id = ?1",
                    params![key],
                )
                .map_err(to_io_error)?;
            transaction
                .execute("DELETE FROM messages WHERE session_id = ?1", params![key])
                .map_err(to_io_error)?;
            crate::transcript_index::delete_transcript_index(&transaction, &key)?;
        }

        if let Some((applying, sequence)) = checkpoint {
            update_stable_link(&transaction, applying, "live", sequence)?;
        }
        if let Some(write) = boss.as_mut() {
            write(&transaction).map_err(to_io_error)?;
        }
        measurement.sample.rows_changed =
            transaction.total_changes().saturating_sub(changes_before);
        measurement.worked(started.elapsed());
        let started = Instant::now();
        let result = transaction.commit();
        measurement.committed(started.elapsed());
        result.map_err(to_io_error)?;
        measurement.sample.success = true;
        // Now that the rows are durable, and not before.
        if let Some(projects_fingerprint) = projects_fingerprint {
            storage.saved_projects = projects_fingerprint;
        }
        if batch.catalog.is_some() {
            let mut known_sessions = self.persisted_sessions.lock();
            known_sessions.extend(persisted_sessions);
            for id in &removed {
                known_sessions.remove(id);
            }
        }
        let mut activity_fingerprints = self.activity_fingerprints.lock();
        for id in removed {
            activity_fingerprints.retain(|(session_id, _)| *session_id != id);
            storage.written_messages.remove(&id);
            storage.transcript_indexes.remove(id);
            storage.detail_write_versions.remove(&id);
            storage.terminal_checkpoints.remove(&id);
        }
        for (id, index, fingerprints) in written_indexes {
            storage.transcript_indexes.remember(id, index);
            activity_fingerprints.retain(|(session_id, _)| *session_id != id);
            if !fingerprints.is_empty() {
                while activity_fingerprints.len() >= 2
                    || activity_fingerprints
                        .iter()
                        .map(|(_, entry)| entry.cached_bytes())
                        .sum::<usize>()
                        + fingerprints.cached_bytes()
                        > ACTIVITY_FINGERPRINT_CACHE_BYTES
                {
                    activity_fingerprints.pop_front();
                }
                activity_fingerprints.push_back((id, Arc::new(fingerprints)));
            }
        }
        drop(activity_fingerprints);
        for (session_id, fingerprints) in written_messages {
            storage.written_messages.insert(session_id, fingerprints);
            storage
                .detail_write_versions
                .insert(session_id, batch.version);
        }
        for (session_id, checkpoints) in persisted_checkpoints {
            if checkpoints.is_empty() {
                storage.terminal_checkpoints.remove(&session_id);
            } else {
                storage.terminal_checkpoints.insert(session_id, checkpoints);
            }
        }
        Ok(())
    }

    /// Builds a blob sweep.
    ///
    /// Both halves are filesystem and database work, so the whole thing runs on
    /// a background executor; it opens its own connection rather than borrowing
    /// the store's.
    pub fn blob_sweep(&self) -> impl FnOnce() + Send + 'static {
        let blobs = Arc::clone(&self.blobs);
        let path = self.path.clone();
        let attachments_root = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("attachments");
        let drafts_path = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(COMPOSER_DRAFTS_FILENAME);
        move || {
            let cutoff = SystemTime::now()
                .checked_sub(ASSET_SWEEP_GRACE_PERIOD)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let Ok(connection) = Connection::open(&path) else {
                return;
            };
            let Ok(mut live) = live_blob_references(&connection) else {
                return;
            };
            if let Ok(drafts) = fs::read_to_string(drafts_path) {
                collect_blob_references(&drafts, &mut live);
            }
            let _ = blobs.retain_unreferenced_older_than(&live, cutoff);
            let Ok(mut live_attachments) = live_attachment_references(&connection) else {
                return;
            };
            if let Ok(drafts) = fs::read_to_string(
                path.parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(COMPOSER_DRAFTS_FILENAME),
            ) {
                collect_attachment_references(&drafts, &mut live_attachments);
            }
            let _ = crate::attachments::AttachmentStore::new(attachments_root)
                .retain_unreferenced_older_than(&live_attachments, cutoff);
        }
    }
}

type SessionColumns = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    String,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
);

const SESSION_COLUMNS_QUERY: &str =
    "SELECT id, project_id, title, auto_title, provider, model, status,
                        created_at, updated_at, last_reply_at, archived_at, pinned_at,
                        dormant_at, dormant_exempt_until, landed_at, workspace, side_chat_of,
                        agent_rename_allowed, boss_managed, planning, runtime_event_cursor,
                        friend_peer_id, friend_peer_name, reasoning_effort, config_activation, metadata_revision, history_generation, task_configuration, work_activity, spawn_group_root
                 FROM sessions";

fn session_columns(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionColumns> {
    Ok((
        row.get::<_, String>(0)?,
        row.get::<_, String>(1)?,
        row.get::<_, String>(2)?,
        row.get::<_, Option<String>>(3)?,
        row.get::<_, String>(4)?,
        row.get::<_, Option<String>>(5)?,
        row.get::<_, String>(6)?,
        row.get::<_, i64>(7)?,
        row.get::<_, i64>(8)?,
        row.get::<_, Option<i64>>(9)?,
        row.get::<_, Option<i64>>(10)?,
        row.get::<_, Option<i64>>(11)?,
        row.get::<_, Option<i64>>(12)?,
        row.get::<_, Option<i64>>(13)?,
        row.get::<_, Option<i64>>(14)?,
        row.get::<_, Option<String>>(15)?,
        row.get::<_, Option<String>>(16)?,
        row.get::<_, bool>(17)?,
        row.get::<_, bool>(18)?,
        row.get::<_, Option<String>>(19)?,
        row.get::<_, Option<String>>(20)?,
        row.get::<_, Option<String>>(21)?,
        row.get::<_, Option<String>>(22)?,
        row.get::<_, Option<String>>(23)?,
        row.get::<_, Option<String>>(24)?,
        row.get::<_, i64>(25)?,
        row.get::<_, i64>(26)?,
        row.get::<_, Option<String>>(27)?,
        row.get::<_, Option<String>>(28)?,
        row.get::<_, Option<String>>(29)?,
    ))
}

pub(crate) fn read_session_skeleton(
    connection: &Connection,
    session_id: &str,
) -> io::Result<Option<AgentSession>> {
    let row = connection
        .query_row(
            &format!("{SESSION_COLUMNS_QUERY} WHERE id = ?1"),
            [session_id],
            session_columns,
        )
        .optional()
        .map_err(to_io_error)?;
    Ok(row.and_then(session_skeleton))
}

/// Builds a list-only session from its columns. `messages`,
/// `transcript_blocks` and `turns` stay empty until [`StateStore::hydrate`].
///
/// Built field by field rather than through `AgentSession::new`, which would
/// spend a random-number syscall per row on an id that is then overwritten.
fn session_skeleton(row: SessionColumns) -> Option<AgentSession> {
    let (
        id,
        project_id,
        title,
        auto_title,
        provider,
        model,
        status,
        created_at,
        updated_at,
        last_reply_at,
        archived_at,
        pinned_at,
        dormant_at,
        dormant_exempt_until,
        landed_at,
        workspace,
        side_chat_of,
        agent_rename_allowed,
        boss_managed,
        planning,
        runtime_event_cursor,
        friend_peer_id,
        friend_peer_name,
        reasoning_effort,
        config_activation,
        metadata_revision,
        history_generation,
        task_configuration,
        work_activity,
        spawn_group_root,
    ) = row;
    // The column duplicates the detail blob's workspace so list rows can show
    // it. Rows migrated before the column existed or whose JSON fails to parse
    // still come up local; `hydrate` restores the authoritative value.
    let mut workspace = workspace
        .and_then(|workspace| serde_json::from_str::<SessionWorkspace>(&workspace).ok())
        .unwrap_or_default();
    workspace.backfill_worktree_name();
    // Same duplication story as `workspace`: runtime attach resumes replay
    // dedup from the column without hydrating the session.
    let runtime_event_cursor = runtime_event_cursor
        .and_then(|cursor| serde_json::from_str::<RuntimeEventCursor>(&cursor).ok());
    // Same duplication story as `workspace`: the sidebar badges and orders
    // planning rows from the column without hydrating the session.
    let planning =
        planning.and_then(|planning| serde_json::from_str::<SessionPlanning>(&planning).ok());
    let mut session = AgentSession {
        id: Uuid::parse_str(&id).ok()?,
        metadata_revision: u64::try_from(metadata_revision).ok()?,
        history_generation: u64::try_from(history_generation).ok()?,
        title,
        auto_title,
        auto_title_is_prompt: false,
        project_id: Uuid::parse_str(&project_id).ok()?,
        workspace,
        workspace_moved_from: None,
        workspace_move: None,
        // Same duplication story as `workspace`: the daemon's side-chat
        // cascade and launch environment need it without a hydrate.
        side_chat_of: side_chat_of.and_then(|id| Uuid::parse_str(&id).ok()),
        spawn_group_root: spawn_group_root.and_then(|id| Uuid::parse_str(&id).ok()),
        friend_peer_id,
        friend_peer_name,
        agent_rename_allowed,
        boss_managed,
        planning,
        provider: serde_json::from_value(serde_json::Value::String(provider)).ok()?,
        antigravity_acp: false,
        model,
        pending_model_switch: None,
        // Hydration replaces these; the list never reads them.
        runtime_mode: RuntimeMode::default(),
        environment: crate::model::SessionEnvironment::Local,
        sandboxed: false,
        reasoning_effort,
        service_tier: None,
        context_window: None,
        agent_preset: None,
        auto_route: false,
        route_decision: None,
        phase: None,
        status: serde_json::from_value(serde_json::Value::String(status)).ok()?,
        created_at: created_at as u64,
        updated_at: updated_at as u64,
        last_reply_at: last_reply_at.map(|at| at as u64),
        archived_at: archived_at.map(|at| at as u64),
        pinned_at: pinned_at.map(|at| at as u64),
        dormant_at: dormant_at.map(|at| at as u64),
        dormant_exempt_until: dormant_exempt_until.map(|at| at as u64),
        // Skeletons must not look quarantined: clients echo list projections
        // back through SaveTaskState, and a `true` here would poison real
        // sessions. The daemon gate reads full task_state; the UI card
        // requires detail_loaded.
        quarantined: false,
        landed_at: landed_at.map(|at| at as u64),
        work_activity: work_activity.and_then(|activity| serde_json::from_str(&activity).ok()),
        provider_cursor: None,
        suspended_provider_sessions: Vec::new(),
        pending_provider_context: None,
        available_commands: Vec::new(),
        thread_goal: None,
        context_usage: None,
        compaction_monitor: Default::default(),
        runtime_event_cursor,
        // Same duplication story as `runtime_event_cursor`: merges and
        // replay dedup read the confirmed activation mark without a hydrate.
        config_activation: config_activation
            .and_then(|mark| serde_json::from_str::<ConfigActivation>(&mark).ok()),
        provider_session_id: None,
        messages: Vec::new(),
        transcript_blocks: Vec::new(),
        turns: Vec::new(),
        queued_messages: Vec::new(),
        // The flag lives in the detail blob a skeleton stands in for, so a
        // list row cannot know it — false is a placeholder, not a claim.
        details_pruned: false,
        detail_loaded: false,
        // Stored rows are always ordinary sessions — incognito ones never
        // reach the store, so nothing persisted can deserialize as one.
        incognito: false,
    };
    if let Some(configuration) = task_configuration
        .and_then(|value| {
            serde_json::from_str::<waku_protocol::task_metadata::TaskMetadataEdit>(&value).ok()
        })
        .filter(|edit| {
            matches!(
                edit,
                waku_protocol::task_metadata::TaskMetadataEdit::Configuration { .. }
            )
        })
    {
        configuration.apply(&mut session);
    }
    Some(session)
}

/// Moves a stored detail row's fields into `session`, keeping the live
/// session's list columns.
///
/// The field list is everything [`StateStore::hydrate`] fills in, kept in one
/// place so a session loaded on a background thread and one hydrated in place
/// cannot drift apart.
pub fn apply_session_detail(session: &mut AgentSession, stored: AgentSession) {
    let configuration = waku_protocol::task_metadata::TaskMetadataEdit::capture(
        waku_protocol::task_metadata::TaskMetadataField::Configuration,
        if stored.metadata_revision > session.metadata_revision {
            &stored
        } else {
            session
        },
    );
    // Resolved before the field moves — `environment()` borrows `stored`.
    let stored_environment = stored.environment();
    session.auto_title_is_prompt =
        session.auto_title == stored.auto_title && stored.auto_title_is_prompt;
    session.transcript_blocks = stored.transcript_blocks;
    session.turns = stored.turns;
    session.queued_messages = stored.queued_messages;
    session.workspace = stored.workspace;
    session.side_chat_of = stored.side_chat_of;
    session.provider_cursor = stored.provider_cursor;
    session.antigravity_acp = stored.antigravity_acp;
    session.suspended_provider_sessions = stored.suspended_provider_sessions;
    session.pending_provider_context = stored.pending_provider_context;
    // A list skeleton has no goal column. Keep a live goal if one is already
    // present; otherwise restore the saved detail before the next write.
    if session.thread_goal.is_none() {
        session.thread_goal = stored.thread_goal;
    }
    session.runtime_mode = stored.runtime_mode;
    // Effort is a list column; a column-only save may be ahead of the blob.
    session.service_tier = stored.service_tier;
    session.context_window = stored.context_window;
    session.context_usage = stored.context_usage;
    session.runtime_event_cursor = stored.runtime_event_cursor;
    // The lineage belongs to these details, never to a newer list-row echo.
    session.history_generation = stored.history_generation;
    // The mark is monotonic like `boss_managed`: a column-only save may be
    // ahead of the blob — merge forward only so a stale blob cannot lower
    // it and reopen stale redeliveries.
    session.config_activation = session.config_activation.max(stored.config_activation);
    session.metadata_revision = session.metadata_revision.max(stored.metadata_revision);
    // Quarantine is detail, not a list column — the skeleton's flag is a
    // placeholder and the stored blob carries the real value.
    session.quarantined = stored.quarantined;
    // The stamp is monotonic and the column may be ahead of an older blob —
    // a skeleton save refreshes the column without rewriting detail.
    session.boss_managed |= stored.boss_managed;
    // Same monotonic rule as `boss_managed`: the daemon owns the planning
    // record and its freeze, so merge forward only — never unset, never
    // unfinalize, whatever the older blob carried.
    match (&mut session.planning, stored.planning) {
        (None, stored) => session.planning = stored,
        (Some(current), Some(stored)) => current.absorb(&stored),
        (Some(_), None) => {}
    }
    session.environment = stored_environment;
    session.messages = stored.messages;
    // A queue entry whose id already runs in the transcript was delivered —
    // the chip's id doubles as its sent message's id. Restoring it as
    // parked would drain and resend the same prompt.
    session.queued_messages.retain(|queued| {
        !session
            .messages
            .iter()
            .any(|message| message.id == queued.id)
    });
    session.details_pruned = stored.details_pruned;
    session.detail_loaded = true;
    configuration.apply(session);
}

struct SaveCatalog {
    app_settings: AppSettings,
    app_state: AppState,
    projects: Vec<Project>,
    /// Every started, non-incognito session id — the delete sweep's live set.
    live_ids: HashSet<Uuid>,
}

/// Everything one save writes, snapshotted by [`StateStore::save_batch`] while
/// the caller's state lock is held so [`StateStore::write_batch`] can run its
/// serialization and SQLite transaction without it.
pub struct SaveBatch<Session = AgentSession> {
    catalog: Option<SaveCatalog>,
    write_session_columns: bool,
    version: u64,
    /// The dirty sessions to write. Skeletons carry no detail and write their
    /// list columns only.
    sessions: Vec<Session>,
    /// The dirty set as captured. Callers racing the write remove these marks
    /// up front and re-add them on failure, so a session re-dirtied mid-write
    /// keeps its flag.
    pub dirty_ids: HashSet<Uuid>,
}

fn prepare_session_metadata(
    session: &mut AgentSession,
    versions: &mut HashMap<Uuid, (u64, waku_protocol::task_metadata::TaskMetadata)>,
) {
    let mut metadata = waku_protocol::task_metadata::TaskMetadata::capture(session);
    if let Some((revision, previous)) = versions.get(&session.id) {
        if session.metadata_revision < *revision {
            metadata = previous.clone();
            metadata.clone().apply(session);
        } else if previous != &metadata && session.metadata_revision == *revision {
            session.metadata_revision = revision
                .checked_add(1)
                .filter(|revision| *revision <= i64::MAX as u64)
                .expect("task metadata revision exhausted");
        }
        session.metadata_revision = session.metadata_revision.max(*revision);
    }
    versions.insert(session.id, (session.metadata_revision, metadata));
}

/// Detail row + message rows for one session, read on a caller-owned
/// connection — the body of [`StateStore::load_session_detail`] so
/// conversion can run inside a write transaction on the same snapshot.
pub(crate) fn read_session_detail(
    connection: &Connection,
    session_id: Uuid,
) -> io::Result<Option<AgentSession>> {
    let id = session_id.to_string();

    let data: Option<(String, u64, u64, Option<String>)> = connection
        .query_row(
            "SELECT d.data, s.history_generation, d.tool_text_fields, s.spawn_group_root
             FROM session_details d
             INNER JOIN sessions s ON s.id = d.session_id WHERE s.id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(to_io_error)?;
    let Some((data, generation, tool_text_fields, spawn_group_root)) = data else {
        return Ok(None);
    };
    let mut stored = serde_json::from_str::<AgentSession>(&data).map_err(to_io_error)?;
    stored.spawn_group_root = spawn_group_root.and_then(|id| Uuid::parse_str(&id).ok());
    if stored.history_generation != generation {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "task history header and detail generations disagree",
        ));
    }
    // Detail rows predate worktree names; the list row's migration is
    // overwritten when the stored workspace is copied over it.
    stored.workspace.backfill_worktree_name();
    if tool_text_fields > 0 {
        restore_tool_text(connection, &mut stored, tool_text_fields)?;
    }

    let mut statement = connection
        .prepare(
            "SELECT id, turn_id, role, content, display_content, attachments, atoms,
                    created_at, streaming, sent_by_task, hidden, notice, context_mark,
                    report_trigger, reference_context
             FROM messages WHERE session_id = ?1 ORDER BY position",
        )
        .map_err(to_io_error)?;
    stored.messages = statement
        .query_map(params![id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, Option<String>>(12)?,
                row.get::<_, Option<String>>(13)?,
                row.get::<_, Option<String>>(14)?,
            ))
        })
        .map_err(to_io_error)?
        .filter_map(Result::ok)
        .filter_map(message_from_row)
        .collect();
    Ok(Some(stored))
}

fn restore_tool_text(
    connection: &Connection,
    session: &mut AgentSession,
    expected_fields: u64,
) -> io::Result<()> {
    let inconsistent =
        || io::Error::new(io::ErrorKind::InvalidData, "stored tool text is incomplete");
    let mut activities = session
        .transcript_blocks
        .iter_mut()
        .flat_map(|block| &mut block.activities)
        .map(|activity| (activity.id, activity))
        .collect::<HashMap<_, _>>();
    let mut statement = connection
        .prepare_cached(
            "SELECT entry_id, field, CAST(content AS TEXT) FROM transcript_payloads
             WHERE session_id = ?1 AND field IN ('detail', 'arguments', 'output')",
        )
        .map_err(to_io_error)?;
    let mut rows = statement
        .query([session.id.to_string()])
        .map_err(to_io_error)?;
    let mut restored = 0;
    while let Some(row) = rows.next().map_err(to_io_error)? {
        let id: String = row.get(0).map_err(to_io_error)?;
        let id = Uuid::parse_str(&id).map_err(to_io_error)?;
        let activity = activities.get_mut(&id).ok_or_else(inconsistent)?;
        let field = row.get_ref(1).map_err(to_io_error)?;
        let target = match field.as_str().map_err(to_io_error)? {
            "detail" => &mut activity.detail,
            "arguments" => &mut activity.arguments,
            "output" => &mut activity.output,
            _ => return Err(inconsistent()),
        };
        if target.is_some() {
            return Err(inconsistent());
        }
        *target = Some(row.get(2).map_err(to_io_error)?);
        restored += 1;
    }
    if restored != expected_fields {
        return Err(inconsistent());
    }
    Ok(())
}

pub(crate) type MessageColumns = (
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    String,
    i64,
    i64,
    Option<String>,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(crate) fn message_from_row(row: MessageColumns) -> Option<Message> {
    let (
        id,
        turn_id,
        role,
        content,
        display_content,
        attachments,
        atoms,
        created_at,
        streaming,
        sent_by_task,
        hidden,
        notice,
        _legacy_context_mark,
        report_trigger,
        reference_context,
    ) = row;
    Some(Message {
        id: Uuid::parse_str(&id).ok()?,
        turn_id: turn_id.as_deref().and_then(|id| Uuid::parse_str(id).ok()),
        role: match role.as_str() {
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "system" => MessageRole::System,
            _ => return None,
        },
        content,
        notice: notice.and_then(|json| serde_json::from_str::<TranscriptNotice>(&json).ok()),
        display_content,
        attachments: serde_json::from_str::<Vec<MessageAttachment>>(&attachments)
            .unwrap_or_default(),
        atoms: serde_json::from_str::<Vec<MessageAtom>>(&atoms).unwrap_or_default(),
        created_at: created_at as u64,
        streaming: streaming != 0,
        sent_by_task: sent_by_task
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok()),
        hidden: hidden != 0,
        report_trigger: report_trigger
            .and_then(|json| serde_json::from_str::<ReportTrigger>(&json).ok()),
        reference_context: reference_context
            .and_then(|json| serde_json::from_str::<crate::model::ReferenceContext>(&json).ok()),
    })
}

/// Adjust only the outer struct. Fields delegated to `inner` use their
/// regular serialization, including fields on nested structs.
#[derive(Clone, Copy)]
enum StoredFields<'a> {
    Session(Option<&'a [TranscriptBlock]>),
    SessionHeader,
    Activity,
}

struct StorageSerializer<'a, S> {
    inner: S,
    fields: StoredFields<'a>,
}

struct StorageFields<'a, S> {
    inner: S,
    fields: StoredFields<'a>,
}

impl<S: serde::ser::SerializeStruct> serde::ser::SerializeStruct for StorageFields<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T>(&mut self, key: &'static str, value: &T) -> Result<(), S::Error>
    where
        T: ?Sized + Serialize,
    {
        match (self.fields, key) {
            (StoredFields::Session(_), "messages")
            | (
                StoredFields::SessionHeader,
                "messages" | "transcript_blocks" | "turns" | "queued_messages",
            )
            | (StoredFields::Activity, "detail" | "arguments" | "output") => {
                self.inner.skip_field(key)
            }
            (StoredFields::Session(Some(blocks)), "transcript_blocks") => self
                .inner
                .serialize_field(key, &BlocksWithoutToolText(blocks)),
            _ => self.inner.serialize_field(key, value),
        }
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.inner.end()
    }
}

impl<'a, S: serde::Serializer> serde::Serializer for StorageSerializer<'a, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = S::SerializeSeq;
    type SerializeTuple = S::SerializeTuple;
    type SerializeTupleStruct = S::SerializeTupleStruct;
    type SerializeTupleVariant = S::SerializeTupleVariant;
    type SerializeMap = S::SerializeMap;
    type SerializeStruct = StorageFields<'a, S::SerializeStruct>;
    type SerializeStructVariant = S::SerializeStructVariant;

    fn serialize_bool(self, v: bool) -> Result<S::Ok, S::Error> {
        self.inner.serialize_bool(v)
    }
    fn serialize_i8(self, v: i8) -> Result<S::Ok, S::Error> {
        self.inner.serialize_i8(v)
    }
    fn serialize_i16(self, v: i16) -> Result<S::Ok, S::Error> {
        self.inner.serialize_i16(v)
    }
    fn serialize_i32(self, v: i32) -> Result<S::Ok, S::Error> {
        self.inner.serialize_i32(v)
    }
    fn serialize_i64(self, v: i64) -> Result<S::Ok, S::Error> {
        self.inner.serialize_i64(v)
    }
    fn serialize_i128(self, v: i128) -> Result<S::Ok, S::Error> {
        self.inner.serialize_i128(v)
    }
    fn serialize_u8(self, v: u8) -> Result<S::Ok, S::Error> {
        self.inner.serialize_u8(v)
    }
    fn serialize_u16(self, v: u16) -> Result<S::Ok, S::Error> {
        self.inner.serialize_u16(v)
    }
    fn serialize_u32(self, v: u32) -> Result<S::Ok, S::Error> {
        self.inner.serialize_u32(v)
    }
    fn serialize_u64(self, v: u64) -> Result<S::Ok, S::Error> {
        self.inner.serialize_u64(v)
    }
    fn serialize_u128(self, v: u128) -> Result<S::Ok, S::Error> {
        self.inner.serialize_u128(v)
    }
    fn serialize_f32(self, v: f32) -> Result<S::Ok, S::Error> {
        self.inner.serialize_f32(v)
    }
    fn serialize_f64(self, v: f64) -> Result<S::Ok, S::Error> {
        self.inner.serialize_f64(v)
    }
    fn serialize_char(self, v: char) -> Result<S::Ok, S::Error> {
        self.inner.serialize_char(v)
    }
    fn serialize_str(self, v: &str) -> Result<S::Ok, S::Error> {
        self.inner.serialize_str(v)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<S::Ok, S::Error> {
        self.inner.serialize_bytes(v)
    }
    fn serialize_none(self) -> Result<S::Ok, S::Error> {
        self.inner.serialize_none()
    }
    fn serialize_some<T>(self, value: &T) -> Result<S::Ok, S::Error>
    where
        T: ?Sized + Serialize,
    {
        self.inner.serialize_some(value)
    }
    fn serialize_unit(self) -> Result<S::Ok, S::Error> {
        self.inner.serialize_unit()
    }
    fn serialize_unit_struct(self, name: &'static str) -> Result<S::Ok, S::Error> {
        self.inner.serialize_unit_struct(name)
    }
    fn serialize_unit_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<S::Ok, S::Error> {
        self.inner
            .serialize_unit_variant(name, variant_index, variant)
    }
    fn serialize_newtype_struct<T>(self, name: &'static str, value: &T) -> Result<S::Ok, S::Error>
    where
        T: ?Sized + Serialize,
    {
        self.inner.serialize_newtype_struct(name, value)
    }
    fn serialize_newtype_variant<T>(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error>
    where
        T: ?Sized + Serialize,
    {
        self.inner
            .serialize_newtype_variant(name, variant_index, variant, value)
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<S::SerializeSeq, S::Error> {
        self.inner.serialize_seq(len)
    }
    fn serialize_tuple(self, len: usize) -> Result<S::SerializeTuple, S::Error> {
        self.inner.serialize_tuple(len)
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<S::SerializeTupleStruct, S::Error> {
        self.inner.serialize_tuple_struct(name, len)
    }
    fn serialize_tuple_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<S::SerializeTupleVariant, S::Error> {
        self.inner
            .serialize_tuple_variant(name, variant_index, variant, len)
    }
    fn serialize_map(self, len: Option<usize>) -> Result<S::SerializeMap, S::Error> {
        self.inner.serialize_map(len)
    }
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, S::Error> {
        Ok(StorageFields {
            inner: self.inner.serialize_struct(name, len)?,
            fields: self.fields,
        })
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<S::SerializeStructVariant, S::Error> {
        self.inner
            .serialize_struct_variant(name, variant_index, variant, len)
    }
    fn collect_str<T>(self, value: &T) -> Result<S::Ok, S::Error>
    where
        T: ?Sized + std::fmt::Display,
    {
        self.inner.collect_str(value)
    }
    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

struct BlocksWithoutToolText<'a>(&'a [TranscriptBlock]);

impl Serialize for BlocksWithoutToolText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Keep TranscriptBlock's persisted tagged shape.
        #[derive(Serialize)]
        struct Block<'a> {
            after_message: usize,
            turn_id: Option<Uuid>,
            content: BlockContent<'a>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase", tag = "kind", content = "data")]
        enum BlockContent<'a> {
            Activities(Activities<'a>),
        }
        struct Activities<'a>(&'a [crate::model::ActivityItem]);
        impl Serialize for Activities<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_seq(self.0.iter().map(ActivityWithoutToolText))
            }
        }
        struct ActivityWithoutToolText<'a>(&'a crate::model::ActivityItem);
        impl Serialize for ActivityWithoutToolText<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.serialize(StorageSerializer {
                    inner: serializer,
                    fields: StoredFields::Activity,
                })
            }
        }
        serializer.collect_seq(self.0.iter().map(|block| Block {
            after_message: block.after_message,
            turn_id: block.turn_id,
            content: BlockContent::Activities(Activities(&block.activities)),
        }))
    }
}

/// Messages and, for large transcripts, tool text live in indexed rows.
fn session_data(session: &AgentSession, split_tool_text: bool) -> io::Result<String> {
    struct SessionDetail<'a>(&'a AgentSession, bool);

    impl Serialize for SessionDetail<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(StorageSerializer {
                inner: serializer,
                fields: StoredFields::Session(self.1.then_some(&self.0.transcript_blocks)),
            })
        }
    }

    serde_json::to_string(&SessionDetail(session, split_tool_text)).map_err(to_io_error)
}

pub(crate) fn transcript_session_header(session: &AgentSession) -> io::Result<String> {
    struct Header<'a>(&'a AgentSession);
    impl Serialize for Header<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(StorageSerializer {
                inner: serializer,
                fields: StoredFields::SessionHeader,
            })
        }
    }
    serde_json::to_string(&Header(session)).map_err(to_io_error)
}

/// Only checkpoints on turns still present in the session are retained, so a
/// rewind continues to drop its old turns and checkpoints.
fn terminal_checkpoints_for_session(
    session: &AgentSession,
    existing: Option<&HashMap<usize, Checkpoint>>,
) -> HashMap<usize, Checkpoint> {
    session
        .turns
        .iter()
        .filter_map(|turn| {
            existing
                .and_then(|checkpoints| checkpoints.get(&turn.turn_count))
                .filter(|checkpoint| is_terminal_checkpoint(checkpoint))
                .or_else(|| {
                    turn.checkpoint
                        .as_ref()
                        .filter(|checkpoint| is_terminal_checkpoint(checkpoint))
                })
                .map(|checkpoint| (turn.turn_count, checkpoint.clone()))
        })
        .collect()
}

/// A stale full-session save must not erase a checkpoint written directly to
/// the detail row while that save was being prepared.
fn session_data_with_checkpoints(
    data: String,
    session: &AgentSession,
    checkpoints: &HashMap<usize, Checkpoint>,
) -> io::Result<String> {
    if !session.turns.iter().any(|turn| {
        checkpoints
            .get(&turn.turn_count)
            .is_some_and(|checkpoint| turn.checkpoint.as_ref() != Some(checkpoint))
    }) {
        return Ok(data);
    }
    let mut value: serde_json::Value = serde_json::from_str(&data).map_err(to_io_error)?;
    let Some(turns) = value
        .get_mut("turns")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "serialized session detail has no turns array",
        ));
    };
    for (serialized_turn, incoming) in turns.iter_mut().zip(&session.turns) {
        let Some(checkpoint) = checkpoints.get(&incoming.turn_count) else {
            continue;
        };
        let checkpoint = serde_json::to_value(checkpoint).map_err(to_io_error)?;
        serialized_turn["checkpoint"] = checkpoint;
    }
    serde_json::to_string(&value).map_err(to_io_error)
}

fn is_terminal_checkpoint(checkpoint: &Checkpoint) -> bool {
    matches!(
        checkpoint.status,
        CheckpointStatus::Ready | CheckpointStatus::Unavailable
    )
}

const UPSERT_MESSAGE: &str = "INSERT INTO messages(
         id, session_id, turn_id, position, role, content, display_content,
         attachments, atoms, created_at, streaming, sent_by_task, hidden, notice,
         report_trigger, reference_context
     ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
     ON CONFLICT(id) DO UPDATE SET
         session_id = excluded.session_id,
         turn_id    = excluded.turn_id,
         position   = excluded.position,
         role       = excluded.role,
         content    = excluded.content,
         display_content = excluded.display_content,
         attachments = excluded.attachments,
         atoms      = excluded.atoms,
         created_at = excluded.created_at,
         streaming  = excluded.streaming,
         sent_by_task = excluded.sent_by_task,
         hidden     = excluded.hidden,
         notice     = excluded.notice,
         report_trigger = excluded.report_trigger,
         reference_context = excluded.reference_context";

fn message_role_tag(role: MessageRole) -> &'static str {
    match role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::System => "system",
    }
}

struct PreparedSessionDetail<'a> {
    detail: String,
    tool_text_fields: usize,
    message_fingerprints: Vec<u64>,
    entries: Vec<FlatEntry<'a>>,
    activity_fingerprints: ActivityFingerprints,
    previous_activity_fingerprints: Option<Arc<ActivityFingerprints>>,
}

impl<'a> PreparedSessionDetail<'a> {
    fn new(
        session: &'a AgentSession,
        previous: Option<Arc<ActivityFingerprints>>,
    ) -> io::Result<Self> {
        let message_fingerprints: Vec<_> = session
            .messages
            .iter()
            .enumerate()
            .map(|(position, message)| message_fingerprint(message, position))
            .collect();
        let mut activity_fingerprints = ActivityFingerprints::default();
        let retain = !session.incognito && session.archived_at.is_none();
        let tool_text_fields = external_tool_text_field_count(session);
        Ok(Self {
            detail: session_data(session, tool_text_fields > 0)?,
            tool_text_fields,
            entries: flatten_transcript(
                session,
                &message_fingerprints,
                previous.as_deref(),
                retain.then_some(&mut activity_fingerprints),
            ),
            message_fingerprints,
            activity_fingerprints,
            previous_activity_fingerprints: previous,
        })
    }
}

fn external_tool_text_field_count(session: &AgentSession) -> usize {
    if session.details_pruned {
        return 0;
    }
    let mut fields = 0;
    let mut bytes = 0usize;
    for activity in session
        .transcript_blocks
        .iter()
        .flat_map(|block| &block.activities)
    {
        for text in [&activity.detail, &activity.arguments, &activity.output]
            .into_iter()
            .flatten()
        {
            fields += 1;
            bytes = bytes.saturating_add(text.len());
        }
    }
    if bytes < 64 * 1024 {
        return 0;
    }
    // The projection is keyed by activity ID and covers only valid anchors.
    // Keep older or unusual shapes inline when that mapping is ambiguous.
    let mut ids = HashSet::new();
    if session.transcript_blocks.iter().any(|block| {
        block.after_message > session.messages.len()
            || block
                .activities
                .iter()
                .any(|activity| !ids.insert(activity.id))
    }) {
        return 0;
    }
    fields
}

struct WrittenMessages {
    fingerprints: Vec<(Uuid, u64)>,
    displaced_tasks: HashSet<Uuid>,
    unique_ids: bool,
}

/// Reconcile message rows by position when the committed IDs are still
/// aligned. Reorders and cold saves check SQLite membership by ID so they
/// can remove obsolete rows and recover from another writer's deletions.
fn write_messages(
    transaction: &Connection,
    session: &AgentSession,
    fingerprints: &[u64],
    written: &[(Uuid, u64)],
    committed_membership: bool,
) -> io::Result<WrittenMessages> {
    let aligned = committed_membership
        && session
            .messages
            .iter()
            .zip(written)
            .all(|(message, (id, _))| message.id == *id);
    let written_by_id: HashMap<_, _> = if aligned {
        HashMap::new()
    } else {
        written.iter().copied().collect()
    };
    let session_id = session.id.to_string();
    let (mut stored_ids, invalid_ids) = if aligned {
        (HashSet::new(), Vec::new())
    } else {
        let mut statement = transaction
            .prepare_cached("SELECT id FROM messages WHERE session_id = ?1")
            .map_err(to_io_error)?;
        let mut rows = statement.query(params![session_id]).map_err(to_io_error)?;
        let mut ids = HashSet::with_capacity(session.messages.len());
        let mut invalid_ids = Vec::new();
        while let Some(row) = rows.next().map_err(to_io_error)? {
            let id = row.get_ref(0).map_err(to_io_error)?;
            let id = id.as_str().map_err(to_io_error)?;
            if let Ok(uuid) = Uuid::parse_str(id)
                && uuid.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == id
            {
                ids.insert(uuid);
            } else {
                invalid_ids.push(id.to_owned());
            }
        }
        (ids, invalid_ids)
    };
    let mut upsert = transaction
        .prepare_cached(UPSERT_MESSAGE)
        .map_err(to_io_error)?;
    let mut current = Vec::with_capacity(session.messages.len());
    let mut displaced_tasks = HashSet::new();
    let mut unique_ids = true;
    for (position, message) in session.messages.iter().enumerate() {
        let (stored, previous) = if aligned {
            let previous = written.get(position).map(|(_, fingerprint)| *fingerprint);
            (previous.is_some(), previous)
        } else {
            let stored = stored_ids.remove(&message.id);
            (stored, written_by_id.get(&message.id).copied())
        };
        let fingerprint = fingerprints[position];
        current.push((message.id, fingerprint));
        if stored && previous == Some(fingerprint) {
            continue;
        }
        if !stored {
            let owner: Option<String> = transaction
                .prepare_cached("SELECT session_id FROM messages WHERE id = ?1")
                .map_err(to_io_error)?
                .query_row([message.id.to_string()], |row| row.get(0))
                .optional()
                .map_err(to_io_error)?;
            if let Some(owner) = owner.and_then(|owner| Uuid::parse_str(&owner).ok()) {
                if owner == session.id {
                    unique_ids = false;
                } else {
                    displaced_tasks.insert(owner);
                }
            }
        }
        let attachments = if message.attachments.is_empty() {
            "[]".to_owned()
        } else {
            serde_json::to_string(&message.attachments).map_err(to_io_error)?
        };
        let atoms = if message.atoms.is_empty() {
            "[]".to_owned()
        } else {
            serde_json::to_string(&message.atoms).map_err(to_io_error)?
        };
        let notice = message
            .notice
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(to_io_error)?;
        let report_trigger = message
            .report_trigger
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(to_io_error)?;
        let reference_context = message
            .reference_context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(to_io_error)?;
        upsert
            .execute(params![
                message.id.to_string(),
                session_id,
                message.turn_id.map(|id| id.to_string()),
                position as i64,
                message_role_tag(message.role),
                message.content,
                message.display_content,
                attachments,
                atoms,
                message.created_at as i64,
                message.streaming,
                message.sent_by_task.map(|id| id.to_string()),
                message.hidden,
                notice,
                report_trigger,
                reference_context,
            ])
            .map_err(to_io_error)?;
    }
    let obsolete_committed = aligned
        .then(|| written.get(session.messages.len()..).unwrap_or_default())
        .into_iter()
        .flatten()
        .map(|(id, _)| *id);
    for obsolete_id in stored_ids
        .into_iter()
        .chain(obsolete_committed)
        .map(|id| id.to_string())
        .chain(invalid_ids)
    {
        transaction
            .execute(
                "DELETE FROM messages WHERE session_id = ?1 AND id = ?2",
                params![session_id, obsolete_id],
            )
            .map_err(to_io_error)?;
    }
    Ok(WrittenMessages {
        fingerprints: current,
        displaced_tasks,
        unique_ids,
    })
}

/// Fingerprint of every column [`write_messages`] stores for a message.
///
/// Covers the body as well as the metadata: an edit that preserves length —
/// a typo fix — has to be caught, so length and position alone will not do.
/// Folded a word at a time because this runs over the whole transcript on
/// every save, which is what [`fingerprint`]'s byte-at-a-time loop is too slow
/// for.
pub(crate) fn message_fingerprint(message: &Message, position: usize) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut fold = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(PRIME).rotate_left(23);
    };

    fold(position as u64);
    fold(message.created_at);
    fold(u64::from(message.streaming));
    fold(u64::from(message.hidden));
    fold(fingerprint(message_role_tag(message.role)));
    let (high, low) = message.id.as_u64_pair();
    fold(high);
    fold(low);
    match message.turn_id {
        Some(turn_id) => {
            let (high, low) = turn_id.as_u64_pair();
            fold(high);
            fold(low);
        }
        // Distinct from a turn id that happens to be zero.
        None => fold(u64::MAX),
    }
    match message.sent_by_task {
        Some(sent_by_task) => {
            let (high, low) = sent_by_task.as_u64_pair();
            fold(high);
            fold(low);
        }
        None => fold(u64::MAX),
    }

    let bytes = message.content.as_bytes();
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        fold(u64::from_le_bytes(
            chunk.try_into().expect("chunks_exact yields 8 bytes"),
        ));
    }
    let mut tail = [0u8; 8];
    let remainder = chunks.remainder();
    tail[..remainder.len()].copy_from_slice(remainder);
    fold(u64::from_le_bytes(tail));
    fold(bytes.len() as u64);
    if let Some(display_content) = &message.display_content {
        fold(1);
        fold(fingerprint(display_content));
    } else {
        fold(0);
    }
    // Notices are rare enough that serializing one to
    // compare beats hashing every message's empty case differently.
    if let Some(notice) = &message.notice {
        fold(1);
        if let Ok(json) = serde_json::to_string(notice) {
            fold(fingerprint(&json));
        }
    } else {
        fold(0);
    }
    if let Some(trigger) = &message.report_trigger {
        fold(1);
        if let Ok(json) = serde_json::to_string(trigger) {
            fold(fingerprint(&json));
        }
    } else {
        fold(0);
    }
    if let Some(context) = &message.reference_context {
        fold(1);
        if let Ok(json) = serde_json::to_string(context) {
            fold(fingerprint(&json));
        }
    } else {
        fold(0);
    }
    fold(message.attachments.len() as u64);
    for attachment in &message.attachments {
        fold(fingerprint(&attachment.path.to_string_lossy()));
        fold(fingerprint(&attachment.mention));
        fold(fingerprint(&attachment.name));
        fold(u64::from(attachment.is_dir));
        fold(u64::from(attachment.is_image));
        if let Some(reference) = &attachment.blob_reference {
            fold(1);
            fold(fingerprint(reference));
        } else {
            fold(0);
        }
    }
    for atom in &message.atoms {
        fold(fingerprint(&atom.label));
        fold(fingerprint(&atom.payload));
        match atom.session_id {
            Some(session_id) => {
                let (high, low) = session_id.as_u64_pair();
                fold(high);
                fold(low);
            }
            None => fold(u64::MAX),
        }
    }
    hash
}

/// Columns the sidebar sorts and filters on are stored alongside the JSON so
/// listing sessions never has to deserialize a transcript.
const UPSERT_SESSION: &str = "INSERT INTO sessions(
         id, project_id, title, auto_title, provider, model, status,
         created_at, updated_at, last_reply_at, archived_at, pinned_at,
         dormant_at, dormant_exempt_until, landed_at, workspace, side_chat_of,
         agent_rename_allowed, boss_managed, planning, runtime_event_cursor,
         friend_peer_id, friend_peer_name, reasoning_effort, config_activation, metadata_revision, history_generation, task_configuration, work_activity, spawn_group_root
     ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)
     ON CONFLICT(id) DO UPDATE SET
         project_id    = excluded.project_id,
         title         = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.title ELSE sessions.title END,
         auto_title    = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.auto_title ELSE sessions.auto_title END,
         provider      = excluded.provider,
         model         = excluded.model,
         status        = excluded.status,
         created_at    = excluded.created_at,
         updated_at    = excluded.updated_at,
         last_reply_at = excluded.last_reply_at,
         archived_at   = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.archived_at ELSE sessions.archived_at END,
         pinned_at     = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.pinned_at ELSE sessions.pinned_at END,
         dormant_at    = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.dormant_at ELSE sessions.dormant_at END,
         dormant_exempt_until = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.dormant_exempt_until ELSE sessions.dormant_exempt_until END,
         landed_at     = COALESCE(sessions.landed_at, excluded.landed_at),
         work_activity = CASE WHEN
             COALESCE(json_extract(excluded.work_activity, '$.at'), 0) >
             COALESCE(json_extract(sessions.work_activity, '$.at'), 0)
             OR (
                 json_extract(excluded.work_activity, '$.at') = json_extract(sessions.work_activity, '$.at')
                 AND (
                     json_extract(excluded.work_activity, '$.landed'),
                     COALESCE(json_extract(excluded.work_activity, '$.land_conflict'), '')
                 ) > (
                     json_extract(sessions.work_activity, '$.landed'),
                     COALESCE(json_extract(sessions.work_activity, '$.land_conflict'), '')
                 )
             )
             THEN excluded.work_activity ELSE sessions.work_activity END,
         workspace     = excluded.workspace,
         side_chat_of  = excluded.side_chat_of,
         spawn_group_root = COALESCE(sessions.spawn_group_root, excluded.spawn_group_root),
         agent_rename_allowed = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.agent_rename_allowed ELSE sessions.agent_rename_allowed END,
         boss_managed = excluded.boss_managed,
         planning = excluded.planning,
         runtime_event_cursor = excluded.runtime_event_cursor,
         friend_peer_id = excluded.friend_peer_id,
         friend_peer_name = excluded.friend_peer_name,
         reasoning_effort = excluded.reasoning_effort,
         config_activation = excluded.config_activation,
         task_configuration = CASE WHEN excluded.metadata_revision >= sessions.metadata_revision THEN excluded.task_configuration ELSE sessions.task_configuration END,
         metadata_revision = MAX(sessions.metadata_revision, excluded.metadata_revision),
         history_generation = MAX(sessions.history_generation, excluded.history_generation)";

const INSERT_PROJECT: &str =
    "INSERT INTO projects(id, name, path, bookmark, position, created_at, temporary, starred, submissions_enabled, qa_branch, friend_peer_id, kind)
     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
     ON CONFLICT(id) DO UPDATE SET
         name       = excluded.name,
         path       = excluded.path,
         bookmark   = excluded.bookmark,
         position   = excluded.position,
         created_at = excluded.created_at,
         temporary  = excluded.temporary,
         starred    = excluded.starred,
         submissions_enabled = excluded.submissions_enabled,
         qa_branch  = excluded.qa_branch,
         friend_peer_id = excluded.friend_peer_id,
         kind       = excluded.kind";

/// The transcript, written alongside the list row it belongs to.
const UPSERT_SESSION_DETAIL: &str =
    "INSERT INTO session_details(session_id, data, tool_text_fields)
     VALUES(?1, ?2, ?3)
     ON CONFLICT(session_id) DO UPDATE
         SET data = excluded.data, tool_text_fields = excluded.tool_text_fields
     WHERE session_details.data IS NOT excluded.data
        OR session_details.tool_text_fields <> excluded.tool_text_fields";

/// Serializes an enum to the same string the JSON blob uses, so a column and
/// its JSON counterpart can never disagree about spelling.
fn tag_of(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn session_params(session: &AgentSession) -> Vec<rusqlite::types::Value> {
    use rusqlite::types::Value;
    vec![
        Value::Text(session.id.to_string()),
        Value::Text(session.project_id.to_string()),
        Value::Text(session.title.clone()),
        session.auto_title.clone().map_or(Value::Null, Value::Text),
        Value::Text(tag_of(session.provider)),
        session.model.clone().map_or(Value::Null, Value::Text),
        Value::Text(tag_of(session.status)),
        Value::Integer(session.created_at as i64),
        Value::Integer(session.updated_at as i64),
        session
            .last_reply_at
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        session
            .archived_at
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        session
            .pinned_at
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        session
            .dormant_at
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        session
            .dormant_exempt_until
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        session
            .landed_at
            .map_or(Value::Null, |at| Value::Integer(at as i64)),
        // Local stays NULL the way the detail blob omits it, so the column is
        // only ever populated for sessions that live in a worktree.
        if session.workspace.is_local() {
            Value::Null
        } else {
            serde_json::to_string(&session.workspace).map_or(Value::Null, Value::Text)
        },
        session
            .side_chat_of
            .map_or(Value::Null, |id| Value::Text(id.to_string())),
        Value::Integer(i64::from(session.agent_rename_allowed)),
        Value::Integer(i64::from(session.boss_managed)),
        // NULL for ordinary tasks, like the workspace column: duplicated
        // detail so planning rows badge and order without a hydrate.
        session
            .planning
            .as_ref()
            .and_then(|planning| serde_json::to_string(planning).ok())
            .map_or(Value::Null, Value::Text),
        // NULL until the session first streams events, like the workspace
        // column: duplicated detail so attach need not hydrate.
        session
            .runtime_event_cursor
            .as_ref()
            .and_then(|cursor| serde_json::to_string(cursor).ok())
            .map_or(Value::Null, Value::Text),
        session
            .friend_peer_id
            .clone()
            .map_or(Value::Null, Value::Text),
        session
            .friend_peer_name
            .clone()
            .map_or(Value::Null, Value::Text),
        session
            .reasoning_effort
            .clone()
            .map_or(Value::Null, Value::Text),
        // NULL until a runtime confirms an activation, like the cursor
        // column: duplicated detail so catalog merges and replay dedup
        // need no hydrate.
        session
            .config_activation
            .as_ref()
            .and_then(|mark| serde_json::to_string(mark).ok())
            .map_or(Value::Null, Value::Text),
        Value::Integer(
            i64::try_from(session.metadata_revision).expect("metadata revision fits SQLite"),
        ),
        Value::Integer(
            i64::try_from(session.history_generation).expect("history generation fits SQLite"),
        ),
        serde_json::to_string(&waku_protocol::task_metadata::TaskMetadataEdit::capture(
            waku_protocol::task_metadata::TaskMetadataField::Configuration,
            session,
        ))
        .map_or(Value::Null, Value::Text),
        session
            .work_activity
            .and_then(|activity| serde_json::to_string(&activity).ok())
            .map_or(Value::Null, Value::Text),
        session
            .spawn_group_root
            .map_or(Value::Null, |id| Value::Text(id.to_string())),
    ]
}

fn normalize_computer_app_grants(grants: &mut Vec<ComputerAppGrant>) {
    let mut seen_bundle_ids = HashSet::new();
    grants.retain(|grant| {
        !grant.bundle_id.trim().is_empty() && seen_bundle_ids.insert(grant.bundle_id.clone())
    });
}

/// The daemon's durable attachment to a stable-runtime host session: which
/// runtime session and generation the task rides, and the host sequence the
/// daemon has durably applied. The runtime's cursor acknowledgement must
/// never advance past this row's `applied_seq`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StableLinkRow {
    /// The daemon task id this link belongs to.
    pub session_id: Uuid,
    /// The runtime namespace the owning host serves.
    pub namespace: String,
    /// The host-side provider session id (the daemon's runtime attempt id).
    pub runtime_session_id: Uuid,
    /// The host instance that admitted the session — a replacement is a new
    /// instance, so a mismatch means the link describes a dead generation.
    pub runtime_instance: Uuid,
    /// The host generation inside that session.
    pub generation: u64,
    /// Last host event sequence durably applied to daemon state.
    pub applied_seq: u64,
    /// `live` | `interrupted` | `ended`, or `applying` while the daemon is
    /// applying a replay page. Recovery of `applying` requires reconciliation.
    pub status: String,
    pub updated_at: u64,
}

fn update_stable_link(
    connection: &Connection,
    expected: &StableLinkRow,
    status: &str,
    sequence: u64,
) -> io::Result<()> {
    let sequence = i64::try_from(sequence).map_err(to_io_error)?;
    let changed = connection
        .execute(
            "UPDATE stable_runtime_links SET status = ?1, applied_seq = ?2
         WHERE session_id = ?3 AND namespace = ?4 AND runtime_session_id = ?5
           AND runtime_instance = ?6 AND generation = ?7 AND applied_seq = ?8 AND status = ?9",
            params![
                status,
                sequence,
                expected.session_id.to_string(),
                expected.namespace,
                expected.runtime_session_id.to_string(),
                expected.runtime_instance.to_string(),
                expected.generation as i64,
                expected.applied_seq as i64,
                expected.status
            ],
        )
        .map_err(to_io_error)?;
    if changed != 1 {
        return Err(io::Error::other(
            "stable-runtime checkpoint owner or cursor changed",
        ));
    }
    Ok(())
}

impl StableLinkRow {
    /// A fresh link for a session the daemon is about to admit.
    pub fn admit(
        namespace: &str,
        session_id: Uuid,
        runtime_session_id: Uuid,
        runtime_instance: Uuid,
    ) -> Self {
        Self {
            session_id,
            namespace: namespace.to_string(),
            runtime_session_id,
            runtime_instance,
            generation: 1,
            applied_seq: 0,
            status: "live".into(),
            updated_at: 0,
        }
    }
}

/// A recorded outcome for one forwarded stable-runtime agent request. The
/// request identity is the dedup key: the daemon answers a replayed request
/// from the receipt and never executes the effect twice.
#[derive(Clone, Debug, PartialEq)]
pub struct StableReceipt {
    pub request_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    /// `cli` | `mcp` | `callback` — the agent surface that forwarded it.
    pub class: String,
    /// The serialized outcome returned to the runtime.
    pub outcome: serde_json::Value,
    pub recorded_at: u64,
}

impl StateStore {
    /// Load a task's stable-runtime link row, if it ever had one.
    pub fn stable_link(&self, session_id: Uuid) -> io::Result<Option<StableLinkRow>> {
        let connection = self.open()?;
        connection
            .query_row(
                "SELECT namespace, runtime_session_id, runtime_instance, generation, applied_seq, status, updated_at
                 FROM stable_runtime_links WHERE session_id = ?1",
                params![session_id.to_string()],
                |row| {
                    let namespace: String = row.get(0)?;
                    let runtime_session_id: String = row.get(1)?;
                    let runtime_instance: String = row.get(2)?;
                    let generation: i64 = row.get(3)?;
                    let applied_seq: i64 = row.get(4)?;
                    let status: String = row.get(5)?;
                    let updated_at: i64 = row.get(6)?;
                    Ok((namespace, runtime_session_id, runtime_instance, generation, applied_seq, status, updated_at))
                },
            )
            .optional()
            .map_err(to_io_error)?
            .map(|(namespace, rsid, rinst, generation, applied_seq, status, updated_at)| {
                Ok(StableLinkRow {
                    session_id,
                    namespace,
                    runtime_session_id: Uuid::parse_str(&rsid)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
                    runtime_instance: Uuid::parse_str(&rinst)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
                    generation: generation as u64,
                    applied_seq: applied_seq as u64,
                    status,
                    updated_at: updated_at as u64,
                })
            })
            .transpose()
    }

    /// These transcripts belong to the daemon even before reattachment.
    pub fn stable_link_session_ids(&self) -> io::Result<HashSet<Uuid>> {
        self.with_reader(|connection| {
            let mut statement = connection
                .prepare_cached("SELECT session_id FROM stable_runtime_links")
                .map_err(to_io_error)?;
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(to_io_error)?
                .map(|row| Uuid::parse_str(&row.map_err(to_io_error)?).map_err(to_io_error))
                .collect()
        })
    }

    /// Fence replay before any non-idempotent projection or downstream effect.
    /// A crash before the checkpoint finishes must not replay that page blindly.
    pub fn stable_link_begin(&self, row: &StableLinkRow) -> io::Result<StableLinkRow> {
        if row.status != "live" {
            return Err(io::Error::other("stable-runtime link needs reconciliation"));
        }
        let storage = self.storage.lock();
        if let Some(storage) = storage.as_ref() {
            // Reuse the projection writer for the fence. This is still its
            // own commit, and it does not invalidate transcript fingerprints.
            update_stable_link(&storage.connection, row, "applying", row.applied_seq)?;
        } else {
            drop(storage);
            update_stable_link(&self.open()?, row, "applying", row.applied_seq)?;
        }
        let mut applying = row.clone();
        applying.status = "applying".into();
        Ok(applying)
    }

    /// Upsert a link row — written when the admission lands and every time
    /// the durable apply cursor or reported status moves.
    pub fn stable_link_save(&self, row: &StableLinkRow) -> io::Result<()> {
        let connection = self.open()?;
        connection
            .execute(
                "INSERT INTO stable_runtime_links
                 (session_id, namespace, runtime_session_id, runtime_instance, generation, applied_seq, status, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(session_id) DO UPDATE SET
                   namespace = excluded.namespace,
                   runtime_session_id = excluded.runtime_session_id,
                   runtime_instance = excluded.runtime_instance,
                   generation = excluded.generation,
                   applied_seq = excluded.applied_seq,
                   status = excluded.status,
                   updated_at = excluded.updated_at",
                params![
                    row.session_id.to_string(),
                    row.namespace,
                    row.runtime_session_id.to_string(),
                    row.runtime_instance.to_string(),
                    row.generation as i64,
                    row.applied_seq as i64,
                    row.status,
                    row.updated_at as i64,
                ],
            )
            .map_err(to_io_error)?;
        Ok(())
    }

    /// Forget only the confirmed stopped owner. A delayed retirement must
    /// not delete a replacement attachment installed for the same task.
    pub fn stable_link_clear(
        &self,
        session_id: Uuid,
        runtime_instance: Uuid,
        runtime_session_id: Uuid,
        generation: u64,
    ) -> io::Result<bool> {
        let connection = self.open()?;
        let removed = connection
            .execute(
                "DELETE FROM stable_runtime_links WHERE session_id = ?1
                 AND runtime_instance = ?2 AND runtime_session_id = ?3 AND generation = ?4",
                params![
                    session_id.to_string(),
                    runtime_instance.to_string(),
                    runtime_session_id.to_string(),
                    generation as i64
                ],
            )
            .map_err(to_io_error)?;
        Ok(removed == 1)
    }

    /// The recorded outcome for a forwarded request, by identity.
    pub fn stable_receipt(&self, request_id: Uuid) -> io::Result<Option<StableReceipt>> {
        let connection = self.open()?;
        connection
            .query_row(
                "SELECT session_id, generation, class, outcome, recorded_at
                 FROM stable_runtime_receipts WHERE request_id = ?1",
                params![request_id.to_string()],
                |row| {
                    let session_id: String = row.get(0)?;
                    let generation: i64 = row.get(1)?;
                    let class: String = row.get(2)?;
                    let outcome: String = row.get(3)?;
                    let recorded_at: i64 = row.get(4)?;
                    Ok((session_id, generation, class, outcome, recorded_at))
                },
            )
            .optional()
            .map_err(to_io_error)?
            .map(|(sid, generation, class, outcome, recorded_at)| {
                Ok(StableReceipt {
                    request_id,
                    session_id: Uuid::parse_str(&sid)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
                    generation: generation as u64,
                    class,
                    outcome: serde_json::from_str(&outcome)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
                    recorded_at: recorded_at as u64,
                })
            })
            .transpose()
    }

    /// Record an outcome before delivery is confirmed — a replayed request
    /// reads the receipt rather than executing again.
    pub fn stable_receipt_record(&self, receipt: &StableReceipt) -> io::Result<()> {
        self.stable_receipt_begin(receipt).map(|_| ())
    }

    /// Atomically reserve a request before execution. Only the insertion
    /// winner may execute; a retained uncertain receipt inhibits replay.
    pub fn stable_receipt_begin(&self, receipt: &StableReceipt) -> io::Result<bool> {
        let connection = self.open()?;
        let outcome = serde_json::to_string(&receipt.outcome).map_err(io::Error::other)?;
        let inserted = connection
            .execute(
                "INSERT OR IGNORE INTO stable_runtime_receipts
                 (request_id, session_id, generation, class, outcome, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    receipt.request_id.to_string(),
                    receipt.session_id.to_string(),
                    receipt.generation as i64,
                    receipt.class,
                    outcome,
                    receipt.recorded_at as i64,
                ],
            )
            .map_err(to_io_error)?;
        Ok(inserted == 1)
    }

    /// Replace only this execution's acceptance receipt with its outcome.
    /// A stale executor cannot overwrite a reconciled result or another owner.
    pub fn stable_receipt_finish(
        &self,
        pending: &StableReceipt,
        completed: &StableReceipt,
    ) -> io::Result<()> {
        if pending.request_id != completed.request_id
            || pending.session_id != completed.session_id
            || pending.generation != completed.generation
            || pending.class != completed.class
        {
            return Err(io::Error::other("stable receipt owner mismatch"));
        }
        let connection = self.open()?;
        let changed = connection.execute(
            "UPDATE stable_runtime_receipts SET outcome = ?1
             WHERE request_id = ?2 AND session_id = ?3 AND generation = ?4 AND class = ?5 AND outcome = ?6",
            params![serde_json::to_string(&completed.outcome).map_err(io::Error::other)?,
                pending.request_id.to_string(), pending.session_id.to_string(), pending.generation as i64,
                pending.class, serde_json::to_string(&pending.outcome).map_err(io::Error::other)?],
        ).map_err(to_io_error)?;
        if changed != 1 {
            return Err(io::Error::other("stable receipt changed before completion"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ActivityItem, ActivityKind, FavoriteModel, MessageRole, ProjectKind, ReasoningBlock,
        TranscriptBlock, TranscriptNoticeStatus,
    };
    use base64::Engine as _;

    #[test]
    fn joint_boss_session_commit_rolls_back_both_stores_and_retries() {
        let directory = temporary_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let store = StateStore::daemon(directory.join("app.db"));
        let mut state = PersistedState::fresh(directory.clone());
        store.save(&mut state).unwrap();
        let boss =
            waku_boss::BossService::open_database(directory.join("boss"), store.path().to_owned())
                .unwrap();
        let mut session = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        session.boss_managed = true;
        let id = session.id;
        state.push_session(session);
        let batch = store.save_batch(&mut state);
        let connection = store.open().unwrap();
        for (table, event) in [("sessions", "INSERT"), ("boss_coordinator", "UPDATE")] {
            connection.execute_batch(&format!("CREATE TRIGGER reject_joint BEFORE {event} ON {table} BEGIN SELECT RAISE(ABORT, 'write failure'); END;")).unwrap();
            let mut host = store.session_commit(&batch);
            assert!(boss.set_session_id_with(id, &mut host).is_err());
            assert_eq!(boss.document().session_id, None);
            assert_eq!(
                connection
                    .query_row(
                        "SELECT count(*) FROM sessions WHERE id=?1",
                        [id.to_string()],
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                0
            );
            connection
                .execute_batch("DROP TRIGGER reject_joint;")
                .unwrap();
        }
        let mut host = store.session_commit(&batch);
        boss.set_session_id_with(id, &mut host).unwrap();
        assert_eq!(boss.document().session_id, Some(id));
        let loaded = StateStore::daemon(store.path().to_owned()).load().unwrap();
        assert!(
            loaded.sessions.iter().any(|session| session.id == id),
            "unstarted managed chats must survive restart"
        );
        let sync: i64 = store
            .storage
            .lock()
            .as_ref()
            .unwrap()
            .connection
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .unwrap();
        assert_eq!(
            sync, 1,
            "shared FULL policy must not change subsequent streaming saves"
        );
        drop(host);
        drop(connection);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn temporary_directory() -> PathBuf {
        std::env::temp_dir().join(format!("waku-state-{}", Uuid::new_v4()))
    }

    fn store_in(directory: &Path) -> StateStore {
        StateStore::with_settings_paths(
            directory.join("app.db"),
            directory.join("app.json"),
            vec![directory.join("settings.json")],
        )
    }

    #[test]
    fn go_steer_fences_both_tasks_until_exact_resolution() {
        let directory = temporary_directory();
        let store = StateStore::daemon(directory.join("app.db"));
        let connection = store.open().unwrap();
        connection.execute_batch("CREATE TABLE go_stable_agent_steer_intents (request_id TEXT PRIMARY KEY,command_id TEXT,delivery_id TEXT,source_task TEXT,target_task TEXT,namespace TEXT,runtime_instance TEXT,source_session TEXT,source_generation INTEGER,grant_id TEXT,class TEXT,subject_json TEXT,deadline_ms TEXT,target_session TEXT,target_generation INTEGER,turn_id TEXT,product_turn_id TEXT,action_json TEXT,epoch TEXT,phase TEXT,receipt_json TEXT); CREATE TABLE go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY,source_task TEXT,target_task TEXT,runtime_session_id TEXT,generation INTEGER,grant_id TEXT,class TEXT,subject_json TEXT,deadline_ms TEXT,namespace TEXT,runtime_instance TEXT,epoch TEXT);").unwrap();
        let source = Uuid::new_v4();
        let target = Uuid::new_v4();
        let request = Uuid::new_v4().to_string();
        let command = Uuid::new_v4().to_string();
        let delivery = Uuid::new_v4().to_string();
        let source_host = Uuid::new_v4().to_string();
        let target_host = Uuid::new_v4().to_string();
        let grant = Uuid::new_v4().to_string();
        let instance = Uuid::new_v4().to_string();
        let turn = Uuid::new_v4().to_string();
        let product = Uuid::new_v4().to_string();
        let subject = serde_json::json!({"type":"agentPrompt","taskId":target,"prompt":"hello","delivery":"steer"}).to_string();
        let action =
            serde_json::json!({"op":"steer","deliveryId":delivery,"turnId":turn,"input":"hello"})
                .to_string();
        connection.execute("INSERT INTO go_stable_agent_steer_intents VALUES (?1,?2,?3,?4,?5,'test',?6,?7,1,?8,'cli',?9,'123',?10,1,?11,NULL,?12,'7','prepared',NULL)", params![request,command,delivery,source.to_string(),target.to_string(),instance,source_host,grant,subject,target_host,turn,action]).unwrap();
        assert!(store.has_unreconciled_go_runtime_work(source).unwrap());
        assert!(store.has_unreconciled_go_runtime_work(target).unwrap());
        assert!(
            !store
                .has_unreconciled_go_runtime_work(Uuid::new_v4())
                .unwrap()
        );
        connection.execute("INSERT INTO go_stable_agent_prompt_admissions VALUES (?1,?2,?3,?4,1,?5,'cli',?6,'123','test',?7,'7')", params![request,source.to_string(),target.to_string(),source_host,grant,subject,instance]).unwrap();
        connection.execute("INSERT INTO stable_runtime_receipts(request_id,session_id,generation,class,outcome,recorded_at) VALUES (?1,?2,1,'cli',?3,0)", params![request,source.to_string(),r#"{"outcome":"uncertain","detail":"pending"}"#]).unwrap();
        assert!(store.has_unreconciled_go_runtime_work(source).unwrap());
        connection.execute_batch("CREATE TABLE go_stable_agent_steer_expirations (request_id TEXT PRIMARY KEY,command_id TEXT,delivery_id TEXT); CREATE TABLE go_stable_agent_steer_settlements (request_id TEXT PRIMARY KEY,command_id TEXT,delivery_id TEXT); CREATE TABLE go_stable_agent_steer_reports (request_id TEXT PRIMARY KEY,command_id TEXT,delivery_id TEXT);").unwrap();
        connection
            .execute(
                "INSERT INTO go_stable_agent_steer_expirations VALUES (?1,?2,?3)",
                params![request, command, delivery],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE stable_runtime_receipts SET outcome=?1 WHERE request_id=?2",
                params![
                    r#"{"outcome":"failed","detail":"agent prompt expired before steer dispatch"}"#,
                    request
                ],
            )
            .unwrap();
        assert!(!store.has_unreconciled_go_runtime_work(source).unwrap());
        assert!(!store.has_unreconciled_go_runtime_work(target).unwrap());
        connection
            .execute(
                "UPDATE go_stable_agent_steer_expirations SET command_id='changed'",
                [],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(target).unwrap());
        connection
            .execute("DELETE FROM go_stable_agent_steer_expirations", [])
            .unwrap();
        let receipt =
            serde_json::json!({"commandId":command,"disposition":{"state":"providerAccepted"}})
                .to_string();
        connection.execute("UPDATE go_stable_agent_steer_intents SET phase='recorded',product_turn_id=?1,receipt_json=?2", params![product,receipt]).unwrap();
        connection
            .execute(
                "UPDATE stable_runtime_receipts SET outcome=?1 WHERE request_id=?2",
                params![
                    r#"{"outcome":"completed","result":{"type":"ack"}}"#,
                    request
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO go_stable_agent_steer_settlements VALUES (?1,?2,?3)",
                params![request, command, delivery],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(source).unwrap());
        connection
            .execute(
                "INSERT INTO go_stable_agent_steer_reports VALUES (?1,?2,?3)",
                params![request, command, delivery],
            )
            .unwrap();
        assert!(!store.has_unreconciled_go_runtime_work(source).unwrap());
        assert!(!store.has_unreconciled_go_runtime_work(target).unwrap());
        connection
            .execute(
                "UPDATE go_stable_agent_steer_intents SET product_turn_id='changed'",
                [],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(source).unwrap());
        connection
            .execute(
                "UPDATE go_stable_agent_steer_intents SET product_turn_id=?1",
                [&product],
            )
            .unwrap();
        connection
            .execute("UPDATE go_stable_agent_prompt_admissions SET epoch='8'", [])
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(source).unwrap());
        connection
            .execute("UPDATE go_stable_agent_prompt_admissions SET epoch='7'", [])
            .unwrap();
        connection
            .execute(
                "UPDATE go_stable_agent_steer_intents SET receipt_json='not-json'",
                [],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(target).unwrap());
        connection.execute("UPDATE go_stable_agent_steer_intents SET phase='redacted',subject_json='null',action_json='null',receipt_json=NULL", []).unwrap();
        assert!(!store.has_unreconciled_go_runtime_work(source).unwrap());
        drop(connection);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn retired_go_checkpoint_proves_only_matching_applied_events() {
        let directory = temporary_directory();
        let store = StateStore::daemon(directory.join("app.db"));
        let connection = store.open().unwrap();
        connection.execute_batch("CREATE TABLE go_stable_submission_intents (submit_command_id TEXT, task_id TEXT, state TEXT, receipt_json TEXT, runtime_instance TEXT, runtime_session_id TEXT, generation INTEGER); CREATE TABLE go_stable_retired_checkpoints (task_id TEXT, runtime_instance TEXT, runtime_session_id TEXT, generation INTEGER, applied_seq INTEGER, PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation));").unwrap();
        let task = Uuid::new_v4();
        let command = Uuid::new_v4().to_string();
        let instance = Uuid::new_v4().to_string();
        let runtime = Uuid::new_v4().to_string();
        let receipt = serde_json::json!({"commandId": command, "disposition": {"state": "terminal", "outcome": {"kind": "completed"}, "eventSequence": 7}}).to_string();
        connection
            .execute(
                "INSERT INTO go_stable_submission_intents VALUES (?1,?2,'recorded',?3,?4,?5,1)",
                params![command, task.to_string(), receipt, instance, runtime],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(task).unwrap());
        connection
            .execute(
                "INSERT INTO go_stable_retired_checkpoints VALUES (?1,?2,?3,1,6)",
                params![task.to_string(), instance, runtime],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(task).unwrap());
        connection
            .execute(
                "UPDATE go_stable_retired_checkpoints SET applied_seq=7, generation=2",
                [],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(task).unwrap());
        connection
            .execute("UPDATE go_stable_retired_checkpoints SET generation=1", [])
            .unwrap();
        assert!(!store.has_unreconciled_go_runtime_work(task).unwrap());
        connection.execute_batch("CREATE TABLE go_stable_switch_stops (task_id TEXT PRIMARY KEY, command_id TEXT, runtime_instance TEXT, runtime_session_id TEXT, generation INTEGER)").unwrap();
        connection
            .execute(
                "INSERT INTO go_stable_switch_stops VALUES (?1,?2,?3,?4,1)",
                params![task.to_string(), Uuid::new_v4().to_string(), instance, runtime],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(task).unwrap());
        connection
            .execute("DELETE FROM go_stable_switch_stops WHERE task_id=?1", [task.to_string()])
            .unwrap();
        assert!(!store.has_unreconciled_go_runtime_work(task).unwrap());
        let accepted =
            serde_json::json!({"commandId": command, "disposition": {"state": "providerAccepted"}})
                .to_string();
        connection
            .execute(
                "UPDATE go_stable_submission_intents SET receipt_json=?1",
                [accepted],
            )
            .unwrap();
        assert!(store.has_unreconciled_go_runtime_work(task).unwrap());
        drop(connection);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn landing_receipt_batch_preserves_newer_detail_and_other_tasks() {
        let directory = temporary_directory();
        let store = StateStore::daemon(directory.join("app.db"));
        let mut state = PersistedState::fresh(directory.clone());
        let id = state.sessions[0].id;
        let mut other = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        let other_id = other.id;
        other.push_message(MessageRole::User, "Another task");
        state.push_session(other);
        state
            .session_mut(id)
            .unwrap()
            .push_message(MessageRole::User, "Land this");
        store.save(&mut state).unwrap();

        let session = state.session_mut(id).unwrap();
        session.push_message(MessageRole::System, "Requested landing");
        let old_catalog = store.save_batch(&mut state);
        state
            .session_mut(other_id)
            .unwrap()
            .push_message(MessageRole::Assistant, "Unsaved unrelated output");
        let session = state.session_mut(id).unwrap();
        session.messages[1].content = "Landed on dev".into();
        let landing = store.landing_receipt_batch(session);

        store.write_landing_receipt_batch(landing).unwrap();
        store.write_batch(&old_catalog).unwrap();
        let stored = store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(stored.messages[1].content, "Landed on dev");
        assert_eq!(
            store
                .load_session_detail(other_id)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            1
        );
        let old_receipt = store.landing_receipt_batch(state.session_mut(id).unwrap());
        state
            .session_mut(id)
            .unwrap()
            .push_message(MessageRole::Assistant, "Later output");
        store.save(&mut state).unwrap();
        store.write_landing_receipt_batch(old_receipt).unwrap();
        let stored = store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(stored.messages[2].content, "Later output");

        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn landing_activity_write_keeps_a_newer_turn_and_skips_transcript_detail() {
        let directory = temporary_directory();
        let store = StateStore::daemon(directory.join("app.db"));
        let mut state = PersistedState::fresh(directory.clone());
        let id = state.sessions[0].id;
        let session = state.session_mut(id).unwrap();
        session.begin_turn("First turn");
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        session.record_landing();
        let landed_activity = session.work_activity;
        let landed_at = 1;
        session.begin_turn("Second turn");
        store.save(&mut state).unwrap();

        store
            .write_landing_activity(&[(id, landed_activity, Some(landed_at))])
            .unwrap();
        let reloaded = store.load().unwrap();
        assert_eq!(reloaded.sessions[0].landed_at, Some(landed_at));
        assert!(!reloaded.sessions[0].last_work_landed());
        let stored = store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(stored.turns.len(), 2);
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn test_checkpoint(turn_count: usize, git_ref: &str) -> Checkpoint {
        Checkpoint {
            turn_count,
            git_ref: git_ref.to_owned(),
            status: CheckpointStatus::Ready,
            files: Vec::new(),
            additions: 0,
            deletions: 0,
            created_at: 1,
        }
    }

    /// `load` returns list-only sessions by design; tests that assert on
    /// transcripts fetch them the way the app does when a session is opened.
    fn load_hydrated(store: &StateStore) -> PersistedState {
        let mut state = store.load().unwrap();
        for session in &mut state.sessions {
            store.hydrate(session).unwrap();
        }
        state
    }

    fn text_draft(text: &str) -> ComposerDraft {
        ComposerDraft {
            text: text.to_owned(),
            attachments: Vec::new(),
            annotations: Vec::new(),
            inline_atoms: Vec::new(),
        }
    }

    #[test]
    fn stable_checkpoint_rolls_back_transcript_and_cursor_then_retries() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("question");
        state.sessions[0].transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: None,
            activities: vec![
                ActivityItem::new(None, ActivityKind::Tool, "Command", None, true)
                    .with_output(Some("original tool output".into())),
            ],
        });
        let mut removed = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        removed.begin_turn("to remove");
        let removed_id = removed.id;
        state.push_session(removed);
        store.save(&mut state).unwrap();
        state.sessions.retain(|session| session.id != removed_id);
        state.projects[0].name = "renamed project".into();
        let id = state.sessions[0].id;
        let row = StableLinkRow::admit("goddard", id, Uuid::new_v4(), Uuid::new_v4());
        store.stable_link_save(&row).unwrap();
        let applying = store.stable_link_begin(&row).unwrap();
        state.sessions[0].push_message(MessageRole::Assistant, "streamed reply");
        let blob_reference = format!("{}test-blob", crate::blob_store::BLOB_SCHEME);
        let output = format!("{}{blob_reference}", "large tool output\n".repeat(4096));
        state.sessions[0].transcript_blocks[0].activities[0].output = Some(output.clone());

        let connection = Connection::open(store.path()).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON stable_runtime_links
             WHEN NEW.applied_seq > OLD.applied_seq
             BEGIN SELECT RAISE(ABORT, 'injected checkpoint failure'); END;",
            )
            .unwrap();
        assert!(
            store
                .save_stable_checkpoint(&mut state, &applying, 3)
                .is_err()
        );
        let reopened = store_in(&directory);
        assert_eq!(reopened.stable_link(id).unwrap().unwrap(), applying);
        let persisted = reopened.load_session_detail(id).unwrap().unwrap();
        assert_eq!(persisted.messages.len(), 1);
        assert_eq!(persisted.messages[0].content, "question");
        assert_eq!(
            persisted.transcript_blocks[0].activities[0]
                .output
                .as_deref(),
            Some("original tool output")
        );
        assert!(state.dirty_sessions.contains(&id));
        assert!(reopened.load_session_detail(removed_id).unwrap().is_some());
        assert_ne!(reopened.load().unwrap().projects[0].name, "renamed project");

        connection
            .execute_batch("DROP TRIGGER reject_checkpoint")
            .unwrap();
        store
            .save_stable_checkpoint(&mut state, &applying, 3)
            .unwrap();
        let persisted = reopened.load_session_detail(id).unwrap().unwrap();
        assert_eq!(persisted.messages.len(), 2);
        assert_eq!(persisted.messages[1].content, "streamed reply");
        assert_eq!(
            persisted.transcript_blocks[0].activities[0]
                .output
                .as_deref(),
            Some(output.as_str())
        );
        let (fields, data): (i64, String) = connection
            .query_row(
                "SELECT tool_text_fields, data FROM session_details WHERE session_id = ?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(fields, 1);
        assert!(!data.contains("large tool output"));
        assert!(
            live_blob_references(&connection)
                .unwrap()
                .contains(&blob_reference)
        );
        let committed = reopened.stable_link(id).unwrap().unwrap();
        assert_eq!(committed.applied_seq, 3);
        assert_eq!(committed.status, "live");
        assert!(!state.dirty_sessions.contains(&id));
        assert!(reopened.load_session_detail(removed_id).unwrap().is_none());
        assert_eq!(reopened.load().unwrap().projects[0].name, "renamed project");

        // Simulate equal fingerprints with different stored bytes. The
        // external writer invalidates both the index and byte comparison.
        let activity_id = state.sessions[0].transcript_blocks[0].activities[0].id;
        connection
            .execute(
                "UPDATE transcript_payloads SET content = CAST('different' AS BLOB)
                 WHERE session_id = ?1 AND entry_id = ?2 AND field = 'output'",
                [id.to_string(), activity_id.to_string()],
            )
            .unwrap();
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        let persisted = reopened.load_session_detail(id).unwrap().unwrap();
        assert_eq!(
            persisted.transcript_blocks[0].activities[0]
                .output
                .as_deref(),
            Some(output.as_str())
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn stable_checkpoint_cannot_write_through_a_replaced_owner() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("question");
        store.save(&mut state).unwrap();
        let id = state.sessions[0].id;
        let row = StableLinkRow::admit("goddard", id, Uuid::new_v4(), Uuid::new_v4());
        store.stable_link_save(&row).unwrap();
        let applying = store.stable_link_begin(&row).unwrap();
        let replacement = StableLinkRow::admit("goddard", id, Uuid::new_v4(), Uuid::new_v4());
        store.stable_link_save(&replacement).unwrap();
        state.sessions[0].push_message(MessageRole::Assistant, "obsolete projection");
        assert!(
            store
                .save_stable_checkpoint(&mut state, &applying, 3)
                .is_err()
        );
        let reopened = store_in(&directory);
        assert_eq!(reopened.stable_link(id).unwrap().unwrap(), replacement);
        assert_eq!(
            reopened
                .load_session_detail(id)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            1
        );
        assert!(store.stable_link_begin(&row).is_err());
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn panel_visibility_defaults_keep_only_the_sidebar_open() {
        let state = PersistedState::empty();
        assert!(state.sidebar_visible);
        assert!(!state.right_panel_visible);

        let mut app_state = serde_json::to_value(state.app_state()).unwrap();
        let app_state = app_state.as_object_mut().unwrap();
        app_state.remove("sidebar_visible");
        app_state.remove("right_panel_visible");
        let restored: AppState = serde_json::from_value(app_state.clone().into()).unwrap();

        assert!(restored.sidebar_visible);
        assert!(!restored.right_panel_visible);
    }

    #[test]
    fn analytics_preference_and_identity_use_their_respective_files() {
        let mut state = PersistedState::empty();
        state.analytics_enabled = false;
        let analytics_id = state.analytics_id;
        let mut settings = serde_json::to_value(state.app_settings()).unwrap();

        let restored: AppSettings = serde_json::from_value(settings.clone()).unwrap();
        assert!(!restored.analytics_enabled);
        assert!(settings.get("analytics_id").is_none());

        let app_state: AppState =
            serde_json::from_value(serde_json::to_value(state.app_state()).unwrap()).unwrap();
        assert_eq!(app_state.analytics_id, analytics_id);

        settings
            .as_object_mut()
            .unwrap()
            .remove("analytics_enabled");
        let backfilled: AppSettings = serde_json::from_value(settings).unwrap();
        assert!(backfilled.analytics_enabled);
    }

    #[test]
    fn missing_settings_and_app_state_are_created_during_load() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let restored = store.load().unwrap();
        let settings_path = directory.join("app.json");
        let settings: serde_json::Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        let app_state: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("state.json")).unwrap()).unwrap();

        assert_eq!(settings["analytics_enabled"], true);
        assert!(settings.get("analytics_id").is_none());
        assert_eq!(app_state["analytics_id"], restored.analytics_id.to_string());
        assert!(app_state.get("analytics_enabled").is_none());

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn legacy_combined_settings_migrate_app_fields_without_claiming_daemon_fields() {
        let directory = temporary_directory();
        fs::create_dir_all(&directory).unwrap();
        let legacy_path = directory.join("settings.json");
        let legacy = r#"{
            "theme": "dark",
            "analytics_enabled": false,
            "computer_use_enabled": true,
            "disabled_providers": ["claude"]
        }"#;
        fs::write(&legacy_path, legacy).unwrap();

        let restored = store_in(&directory).load().unwrap();
        assert_eq!(
            restored.theme,
            ThemeSettings {
                mode: crate::theme::ThemeMode::Dark,
                ..ThemeSettings::default()
            }
        );
        assert!(!restored.analytics_enabled);

        let app: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("app.json")).unwrap()).unwrap();
        assert_eq!(
            app["theme"],
            serde_json::json!({"mode": "dark", "light": "light", "dark": "dark"})
        );
        assert!(app.get("computer_use_enabled").is_none());
        assert!(app.get("disabled_providers").is_none());
        assert_eq!(fs::read_to_string(legacy_path).unwrap(), legacy);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn computer_use_defaults_to_disabled() {
        let state = PersistedState::empty();
        assert!(!state.computer_use_enabled);

        let mut settings = serde_json::to_value(state.daemon_settings()).unwrap();
        settings
            .as_object_mut()
            .unwrap()
            .remove("computer_use_enabled");
        let restored: crate::DaemonSettings = serde_json::from_value(settings).unwrap();

        assert!(!restored.computer_use_enabled);
    }

    #[test]
    fn settings_accept_a_partial_user_authored_document() {
        let settings: AppSettings = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();

        assert_eq!(
            settings.theme,
            ThemeSettings {
                mode: crate::theme::ThemeMode::Dark,
                ..ThemeSettings::default()
            }
        );
        assert_eq!(settings.language, AppLanguage::System);
        assert!(settings.analytics_enabled);
    }

    #[test]
    fn legacy_all_in_one_state_is_not_migrated() {
        let directory = temporary_directory();
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("state.json"),
            r#"{"version":1,"sidebar_width":333.0,"right_panel_visible":true}"#,
        )
        .unwrap();

        let restored = store_in(&directory).load().unwrap();
        assert_eq!(restored.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(!restored.right_panel_visible);

        let rewritten: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("state.json")).unwrap()).unwrap();
        assert_eq!(rewritten["app_state_version"], APP_STATE_VERSION);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn new_session_drafts_follow_the_project_across_runtime_session_ids() {
        let project_id = Uuid::new_v4();
        let first_runtime_session = AgentSession::new(project_id, ProviderKind::Codex);
        let relaunched_runtime_session = AgentSession::new(project_id, ProviderKind::Codex);
        assert_ne!(first_runtime_session.id, relaunched_runtime_session.id);

        let mut drafts = ComposerDrafts::default();
        let draft = text_draft("unfinished new task");
        assert!(drafts.set(
            ComposerDraftKey::for_session(&first_runtime_session),
            draft.clone()
        ));
        assert_eq!(
            drafts.get_for(&relaunched_runtime_session),
            Some(&draft),
            "the blank session's transient UUID must not own its draft"
        );
    }

    #[test]
    fn existing_session_drafts_are_isolated_by_session_id() {
        let project_id = Uuid::new_v4();
        let mut first = AgentSession::new(project_id, ProviderKind::Codex);
        let mut second = AgentSession::new(project_id, ProviderKind::Codex);
        first.begin_turn("first task");
        second.begin_turn("second task");

        let mut drafts = ComposerDrafts::default();
        let first_draft = text_draft("follow up one");
        let second_draft = text_draft("follow up two");
        drafts.set(ComposerDraftKey::for_session(&first), first_draft.clone());
        drafts.set(ComposerDraftKey::for_session(&second), second_draft.clone());

        assert_eq!(drafts.get_for(&first), Some(&first_draft));
        assert_eq!(drafts.get_for(&second), Some(&second_draft));
    }

    #[test]
    fn composer_project_change_moves_a_draft_only_to_an_empty_destination() {
        let source = ComposerDraftKey::NewSession(Uuid::new_v4());
        let destination = ComposerDraftKey::NewSession(Uuid::new_v4());
        let draft = text_draft("keep this prompt");
        let mut drafts = ComposerDrafts::default();
        drafts.set(source, draft.clone());

        assert!(drafts.move_to_empty(source, destination));
        assert!(drafts.get(source).is_none());
        assert_eq!(drafts.get(destination), Some(&draft));

        let occupied = ComposerDraftKey::NewSession(Uuid::new_v4());
        let parked = text_draft("already parked here");
        drafts.set(occupied, parked.clone());
        assert!(!drafts.move_to_empty(destination, occupied));
        assert_eq!(drafts.get(destination), Some(&draft));
        assert_eq!(drafts.get(occupied), Some(&parked));
    }

    #[test]
    fn composer_drafts_round_trip_text_and_attachment_metadata() {
        let directory = temporary_directory();
        let store = ComposerDraftStore::for_state_path(&directory.join("app.db"));
        let project_id = Uuid::new_v4();
        let draft = ComposerDraft {
            text: "compare these".to_owned(),
            attachments: vec![ComposerDraftAttachment {
                path: PathBuf::from("/tmp/reference image.png"),
                mention: "/tmp/reference image.png".to_owned(),
                name: "reference image.png".to_owned(),
                is_dir: false,
                is_image: true,
                blob_reference: None,
                pasted_text_preview: None,
                session_id: None,
            }],
            annotations: Vec::new(),
            inline_atoms: Vec::new(),
        };
        let mut drafts = ComposerDrafts::default();
        drafts.set(ComposerDraftKey::NewSession(project_id), draft.clone());

        store.save(drafts, 1).unwrap();
        let restored = store.load().unwrap();
        assert_eq!(
            restored.get(ComposerDraftKey::NewSession(project_id)),
            Some(&draft)
        );
    }

    #[test]
    fn composer_draft_changes_preserve_unrelated_client_keys() {
        let directory = temporary_directory();
        let store = ComposerDraftStore::for_state_path(&directory.join("app.db"));
        let desktop_session_id = Uuid::new_v4();
        let web_project_id = Uuid::new_v4();
        let desktop_draft = text_draft("desktop follow-up");
        let web_draft = text_draft("web new task");
        let mut initial = ComposerDrafts::default();
        initial.set(
            ComposerDraftKey::Session(desktop_session_id),
            desktop_draft.clone(),
        );
        store.save(initial, 1).unwrap();

        store
            .apply_changes(vec![ComposerDraftChange {
                target: ComposerDraftTarget::NewSession {
                    project_id: web_project_id,
                },
                draft: Some(web_draft.clone()),
            }])
            .unwrap();

        let restored = store.load().unwrap();
        assert_eq!(
            restored.get(ComposerDraftKey::Session(desktop_session_id)),
            Some(&desktop_draft)
        );
        assert_eq!(
            restored.get(ComposerDraftKey::NewSession(web_project_id)),
            Some(&web_draft)
        );
    }

    #[test]
    fn composer_draft_changes_route_deliverable_targets_to_their_own_map() {
        let directory = temporary_directory();
        let store = ComposerDraftStore::for_state_path(&directory.join("app.db"));
        let session_id = Uuid::new_v4();
        let deliverable_id = Uuid::new_v4();
        let mut initial = ComposerDrafts::default();
        initial.set(
            ComposerDraftKey::Session(session_id),
            text_draft("boss chat draft"),
        );
        store.save(initial, 1).unwrap();

        store
            .apply_changes(vec![ComposerDraftChange {
                target: ComposerDraftTarget::Deliverable { deliverable_id },
                draft: Some(text_draft("deliverable page draft")),
            }])
            .unwrap();

        let restored = store.load().unwrap();
        assert_eq!(
            restored.get(ComposerDraftKey::Session(session_id)),
            Some(&text_draft("boss chat draft"))
        );
        assert_eq!(
            restored.get(ComposerDraftKey::Deliverable(deliverable_id)),
            Some(&text_draft("deliverable page draft"))
        );
        assert!(restored.sessions.get(&deliverable_id).is_none());
    }

    #[test]
    fn empty_and_older_composer_drafts_cannot_resurface() {
        let directory = temporary_directory();
        let store = ComposerDraftStore::for_state_path(&directory.join("app.db"));
        let session_id = Uuid::new_v4();
        let key = ComposerDraftKey::Session(session_id);
        let mut latest = ComposerDrafts::default();
        latest.set(key, text_draft("latest"));
        store.save(latest, 2).unwrap();

        let mut stale = ComposerDrafts::default();
        stale.set(key, text_draft("stale"));
        store.save(stale, 1).unwrap();
        assert_eq!(store.load().unwrap().get(key), Some(&text_draft("latest")));

        let mut removed = store.load().unwrap();
        assert!(removed.set(key, ComposerDraft::default()));
        assert!(!removed.set(key, ComposerDraft::default()));
        store.save(removed, 3).unwrap();
        assert!(store.load().unwrap().get(key).is_none());
    }

    #[test]
    fn projects_round_trip_as_columns_with_created_at() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/some project"));
        state.projects[0].starred = true;
        state.projects[0].submissions_enabled = true;
        state.projects[0].qa_branch = Some("release".to_owned());
        let project = state.projects[0].clone();
        assert!(project.created_at > 0, "a new project is dated");
        store.save(&mut state).unwrap();

        // Stored as columns, not as a JSON blob.
        let connection = Connection::open(directory.join("app.db")).unwrap();
        let (name, path, created_at): (String, String, i64) = connection
            .query_row(
                "SELECT name, path, created_at FROM projects WHERE id = ?1",
                params![project.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(name, project.name);
        assert_eq!(path, project.path.to_string_lossy());
        assert_eq!(created_at as u64, project.created_at);
        drop(connection);

        let restored = store_in(&directory).load().unwrap();
        assert_eq!(restored.projects[0].name, project.name);
        assert_eq!(restored.projects[0].path, project.path);
        assert_eq!(restored.projects[0].created_at, project.created_at);
        assert!(restored.projects[0].starred);
        assert!(restored.projects[0].submissions_enabled);
        assert_eq!(restored.projects[0].qa_branch.as_deref(), Some("release"));

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn incognito_sessions_never_reach_the_store() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));

        let mut incognito = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        incognito.incognito = true;
        incognito.begin_turn("off the record");
        incognito.push_message(MessageRole::Assistant, "a secret answer");
        incognito.finish_active_turn(crate::model::TurnStatus::Completed);
        let incognito_id = incognito.id;
        state.push_session(incognito);
        store.save(&mut state).unwrap();

        // No session row, and no message rows either — the transcript went
        // nowhere near SQLite.
        let connection = Connection::open(directory.join("app.db")).unwrap();
        let session_rows: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE id = ?1",
                params![incognito_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(session_rows, 0);
        let secret_rows: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE content LIKE '%secret%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(secret_rows, 0);
        drop(connection);

        let restored = store_in(&directory).load().unwrap();
        assert!(
            !restored
                .sessions
                .iter()
                .any(|session| session.id == incognito_id),
            "an incognito session must not survive a store round-trip"
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn runtime_event_cursor_round_trips_on_the_skeleton() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        let cursor = RuntimeEventCursor {
            runtime_id: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            sequence: 7,
        };
        state.sessions[0].runtime_event_cursor = Some(cursor);
        store.save(&mut state).unwrap();

        let mut restored = store_in(&directory).load().unwrap();
        // Attach reads the cursor straight off the list row — no hydrate.
        assert!(!restored.sessions[0].detail_loaded);
        assert_eq!(restored.sessions[0].runtime_event_cursor, Some(cursor));

        // Hydrating over it keeps the same detail value.
        let reopened = store_in(&directory);
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert_eq!(restored.sessions[0].runtime_event_cursor, Some(cursor));

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn task_metadata_columns_reject_out_of_order_writes() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        state.sessions[0].begin_turn("Keep the transcript");
        store.save(&mut state).unwrap();
        state.mark_session_dirty(id);
        let stale = store.save_batch(&mut state);
        let mut stale_view = state.clone();
        state.sessions[0].title = "Confirmed name".into();
        state.sessions[0].pinned_at = Some(10);
        let configuration = waku_protocol::PromptConfiguration {
            provider: ProviderKind::Codex,
            options: waku_protocol::model::SessionOptions {
                mode: RuntimeMode::Ask,
                model: Some("selected-model".into()),
                reasoning_effort: Some("high".into()),
                service_tier: Some("fast".into()),
                context_window: Some("long".into()),
            },
        };
        waku_protocol::task_metadata::TaskMetadataEdit::Configuration {
            configuration: configuration.clone(),
            auto_route: false,
            route_decision: None,
        }
        .apply(&mut state.sessions[0]);
        state.sessions[0].metadata_revision = 1;
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        store.write_batch(&stale).unwrap();
        store.save(&mut stale_view).unwrap();
        let mut restored = store_in(&directory).load().unwrap();
        let session = restored.sessions.iter_mut().find(|s| s.id == id).unwrap();
        assert_eq!(session.metadata_revision, 1);
        assert_eq!(session.title, "Confirmed name");
        assert_eq!(session.pinned_at, Some(10));
        assert_eq!(
            waku_protocol::PromptConfiguration::for_session(session),
            configuration
        );
        assert_eq!(session.model.as_deref(), Some("selected-model"));
        assert_eq!(session.runtime_mode, RuntimeMode::Ask);
        store.hydrate(session).unwrap();
        assert_eq!(session.metadata_revision, 1);
        assert_eq!(session.title, "Confirmed name");
        assert_eq!(session.pinned_at, Some(10));
        assert_eq!(
            waku_protocol::PromptConfiguration::for_session(session),
            configuration
        );
        assert_eq!(session.model.as_deref(), Some("selected-model"));
        assert_eq!(session.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(session.service_tier.as_deref(), Some("fast"));
        assert_eq!(session.context_window.as_deref(), Some("long"));
        assert_eq!(session.runtime_mode, RuntimeMode::Ask);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn configuration_migration_preserves_legacy_permission_and_model_choices() {
        let connection = Connection::open_in_memory().unwrap();
        let migration = MIGRATIONS
            .iter()
            .position(|(tag, _)| *tag == "0036_gorgeous_cardiac")
            .unwrap();
        for (_, sql) in &MIGRATIONS[..migration] {
            connection.execute_batch(sql).unwrap();
        }
        let mut legacy = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        legacy.runtime_mode = RuntimeMode::FullAccess;
        legacy.model = Some("selected-model".into());
        legacy.reasoning_effort = Some("high".into());
        legacy.service_tier = Some("fast".into());
        legacy.context_window = Some("long".into());
        legacy.auto_route = true;
        legacy.history_generation = 1;
        connection.execute(
            "INSERT INTO sessions(id, project_id, title, provider, model, reasoning_effort, status,
                created_at, updated_at, metadata_revision, history_generation) VALUES (?1, ?2, 'Legacy', 'codex', ?3, ?4, 'idle', 1, 1, 7, 1)",
            params![legacy.id.to_string(), legacy.project_id.to_string(), legacy.model, legacy.reasoning_effort],
        ).unwrap();
        connection
            .execute(
                "INSERT INTO session_details(session_id, data) VALUES (?1, ?2)",
                params![
                    legacy.id.to_string(),
                    serde_json::to_string(&legacy).unwrap()
                ],
            )
            .unwrap();
        connection.execute_batch(MIGRATIONS[migration].1).unwrap();
        let encoded: String = connection
            .query_row(
                "SELECT task_configuration FROM sessions WHERE id = ?1",
                params![legacy.id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let edit: waku_protocol::task_metadata::TaskMetadataEdit =
            serde_json::from_str(&encoded).unwrap();
        let mut restored = AgentSession::new(legacy.project_id, ProviderKind::Claude);
        edit.apply(&mut restored);
        assert_eq!(
            waku_protocol::PromptConfiguration::for_session(&restored),
            waku_protocol::PromptConfiguration::for_session(&legacy)
        );
        assert!(restored.auto_route);
        assert_eq!(
            connection
                .query_row("SELECT history_generation FROM sessions", [], |row| row
                    .get::<_, u64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .query_row("SELECT metadata_revision FROM sessions", [], |row| row
                    .get::<_, u64>(0))
                .unwrap(),
            7
        );
    }

    #[test]
    fn session_versions_round_trip_on_the_skeleton() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        let activation = ConfigActivation {
            generation: 2,
            revision: 7,
        };
        state.sessions[0].config_activation = Some(activation);
        state.sessions[0].metadata_revision = 7;
        store.save(&mut state).unwrap();
        // Agent renames and other daemon mutations also advance the version,
        // without needing to know about the client metadata command.
        state.sessions[0].set_title("Daemon rename");
        state.mark_session_dirty(state.sessions[0].id);
        store.save(&mut state).unwrap();
        assert_eq!(state.sessions[0].metadata_revision, 8);

        let mut restored = store_in(&directory).load().unwrap();
        // Catalog merges read the mark straight off the list row — no hydrate.
        assert!(!restored.sessions[0].detail_loaded);
        assert_eq!(restored.sessions[0].config_activation, Some(activation));
        assert_eq!(restored.sessions[0].metadata_revision, 8);

        // Hydrating over it keeps the column's value — a blob at or below
        // the mark cannot lower it.
        let reopened = store_in(&directory);
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert_eq!(restored.sessions[0].config_activation, Some(activation));
        assert_eq!(restored.sessions[0].metadata_revision, 8);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn provider_title_placeholder_replacement_survives_reload() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Fix image attachment paths");
        state.sessions[0].set_title_from_prompt("Fix image attachment paths");
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert!(restored.sessions[0].auto_title_is_prompt);
        assert!(restored.sessions[0].set_provider_title(Some("Repair image attachments".into())));
        restored.mark_session_dirty(restored.sessions[0].id);
        reopened.save(&mut restored).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert!(!restored.sessions[0].auto_title_is_prompt);
        assert!(!restored.sessions[0].set_provider_title(Some("Proceed With Current Task".into())));
        assert_eq!(
            restored.sessions[0].display_title(),
            "Repair image attachments"
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn load_returns_list_columns_and_hydrate_fills_the_transcript() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        state.sessions[0].auto_title = Some("Investigate".into());
        state.sessions[0].workspace = SessionWorkspace::Worktree {
            path: PathBuf::from("/tmp/worktrees/investigate"),
            name: "investigate".into(),
            branch: Some("waku/investigate".into()),
            base_branch: None,
            adopted_by: None,
            borrowed: true,
        };
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::Assistant, "an answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        let session = &restored.sessions[0];
        // The list has everything it renders — including the workspace, a
        // column of its own so the sidebar's worktree state survives restart
        // without hydrating every session.
        assert_eq!(session.title, AgentSession::DEFAULT_TITLE);
        assert_eq!(session.auto_title.as_deref(), Some("Investigate"));
        assert_eq!(session.display_title(), "Investigate");
        assert_eq!(session.id, id);
        assert!(session.last_reply_at.is_some());
        assert_eq!(
            session.workspace,
            SessionWorkspace::Worktree {
                path: PathBuf::from("/tmp/worktrees/investigate"),
                name: "investigate".into(),
                branch: Some("waku/investigate".into()),
                base_branch: None,
                adopted_by: None,
                borrowed: true,
            }
        );
        // ...and none of what it does not.
        assert!(!session.detail_loaded);
        assert!(session.messages.is_empty());
        assert!(session.turns.is_empty());
        // A skeleton still counts as started, since only started sessions
        // are stored at all.
        assert!(session.has_started());
        // Quarantine is detail, not a list column: ordinary sessions must
        // never list as quarantined (the Trust card keys off this).
        assert!(!session.quarantined);

        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        let session = &restored.sessions[0];
        assert!(session.detail_loaded);
        assert_eq!(session.turns.len(), 1);
        assert_eq!(
            session.workspace,
            SessionWorkspace::Worktree {
                path: PathBuf::from("/tmp/worktrees/investigate"),
                name: "investigate".into(),
                branch: Some("waku/investigate".into()),
                base_branch: None,
                adopted_by: None,
                borrowed: true,
            }
        );
        assert!(
            session
                .messages
                .iter()
                .any(|message| message.content == "an answer")
        );
        assert!(!session.quarantined);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_stale_full_save_preserves_a_checkpoint_written_to_the_detail_row() {
        let directory = temporary_directory();
        fs::create_dir_all(&directory).unwrap();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::Assistant, "an answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();
        let identity = TurnCheckpointIdentity {
            turn_id: state.sessions[0].turns[0].id,
            history_generation: state.sessions[0].history_generation,
        };

        // This full-session batch represents a save that started before the
        // independent checkpoint write and still has no checkpoint attached.
        let mut stale_state = store.load().unwrap();
        store.hydrate(&mut stale_state.sessions[0]).unwrap();
        stale_state.mark_session_dirty(session_id);
        let batch = store.save_batch(&mut stale_state);
        assert!(batch.sessions[0].turns[0].checkpoint.is_none());

        let checkpoint = test_checkpoint(1, "refs/waku/test-turn-1");
        assert_eq!(
            store
                .save_turn_checkpoint(session_id, 1, &identity, &checkpoint)
                .unwrap(),
            Some(checkpoint.clone())
        );
        store.write_batch(&batch).unwrap();

        let restored = load_hydrated(&store);
        assert_eq!(
            restored.sessions[0].turns[0].checkpoint.as_ref(),
            Some(&checkpoint)
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn late_capture_must_not_attach_to_reused_turn_count_after_rewind() {
        for next_generation in [0, 1] {
            let directory = temporary_directory();
            fs::create_dir_all(&directory).unwrap();
            let store = store_in(&directory);
            let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
            let session_id = state.sessions[0].id;
            for prompt in ["Retain", "Remove"] {
                state.sessions[0].begin_turn(prompt);
                state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
            }
            store.save(&mut state).unwrap();
            let retired_turn_id = state.sessions[0].turns[1].id;
            let identity = TurnCheckpointIdentity {
                turn_id: retired_turn_id,
                history_generation: 0,
            };
            // An independent capture already started for old turn two. Its Git
            // work completes only after rewind and a new turn reuse the count.
            state.sessions[0].turns.pop();
            state.sessions[0].history_generation = next_generation;
            state.mark_session_dirty(session_id);
            store.save(&mut state).unwrap();
            state.sessions[0].begin_turn("Replacement");
            state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
            state.mark_session_dirty(session_id);
            store.save(&mut state).unwrap();
            assert_ne!(state.sessions[0].turns[1].id, retired_turn_id);
            let late = test_checkpoint(2, "refs/waku/removed-turn-snapshot");
            assert_eq!(
                store
                    .save_turn_checkpoint(session_id, 2, &identity, &late)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Interrupted
            );
            let restored = load_hydrated(&store);
            let replacement = &restored.sessions[0].turns[1];
            assert_eq!(restored.sessions[0].history_generation, next_generation);
            assert!(
                replacement.checkpoint.is_none(),
                "late capture for retired turn attached to replacement: {:?}",
                replacement.checkpoint
            );
            let current = TurnCheckpointIdentity::for_turn(&state.sessions[0], 2).unwrap();
            let fresh = test_checkpoint(2, "refs/waku/replacement-turn-snapshot");
            assert_eq!(
                store
                    .save_turn_checkpoint(session_id, 2, &current, &fresh)
                    .unwrap(),
                Some(fresh)
            );
            fs::remove_dir_all(directory).ok();
        }
    }

    #[test]
    fn a_late_checkpoint_save_does_not_recreate_a_deleted_session() {
        let directory = temporary_directory();
        fs::create_dir_all(&directory).unwrap();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();
        let identity = TurnCheckpointIdentity {
            turn_id: state.sessions[0].turns[0].id,
            history_generation: state.sessions[0].history_generation,
        };

        state.sessions.clear();
        store.save(&mut state).unwrap();
        let checkpoint = test_checkpoint(1, "refs/waku/deleted-session-turn-1");
        assert_eq!(
            store
                .save_turn_checkpoint(session_id, 1, &identity, &checkpoint)
                .unwrap(),
            None
        );
        assert!(store.load().unwrap().sessions.is_empty());
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn hydrate_reads_on_its_own_connection_while_a_save_holds_the_storage_lock() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::Assistant, "an answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert!(!restored.sessions[0].detail_loaded);

        // The shared connection stays mid-transaction with its mutex held —
        // exactly what a session click meets while a save is writing.
        let mut guard = reopened.storage.lock();
        let transaction = guard
            .as_mut()
            .unwrap()
            .connection
            .unchecked_transaction()
            .unwrap();
        transaction
            .execute("UPDATE sessions SET title = title", [])
            .unwrap();

        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert!(restored.sessions[0].detail_loaded);
        assert_eq!(restored.sessions[0].turns.len(), 1);

        transaction.rollback().unwrap();
        drop(guard);
        fs::remove_dir_all(directory).ok();
    }

    /// A queued follow-up sends under its chip's id, so a hydrated document
    /// that still parks the entry beside its delivered message would drain
    /// and resend the same prompt on open. Hydrate drops the consumed half.
    #[test]
    fn hydrate_drops_a_queue_entry_whose_id_ran_in_the_transcript() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let turn_id = state.sessions[0].begin_turn("first");
        let mut delivered =
            crate::model::Message::new_for_turn(MessageRole::User, "follow up", turn_id);
        let consumed = crate::model::QueuedMessage::new("follow up");
        delivered.id = consumed.id;
        let pending = crate::model::QueuedMessage::new("still waiting");
        state.sessions[0].messages.push(delivered);
        state.sessions[0].queued_messages = vec![consumed, pending.clone()];
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert_eq!(restored.sessions[0].queued_messages, vec![pending]);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn antigravity_tasks_keep_their_transport_after_hydration() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.sessions[0].project_id;
        let mut legacy = AgentSession::new(project_id, ProviderKind::Antigravity);
        legacy.antigravity_acp = false;
        legacy.push_message(MessageRole::User, "terminal prompt");
        let mut acp = AgentSession::new(project_id, ProviderKind::Antigravity);
        acp.begin_turn("ACP prompt before the provider returns a session ID");
        let expected = [(legacy.id, true), (acp.id, false)];
        state.sessions = vec![legacy, acp];
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        for (id, terminal) in expected {
            let session = restored.session_mut(id).unwrap();
            reopened.hydrate(session).unwrap();
            assert_eq!(session.uses_antigravity_terminal(), terminal);
        }

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_prepared_batch_cannot_restore_an_older_history_generation() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        for prompt in ["keep this request", "removed request"] {
            state.sessions[0].begin_turn(prompt);
            state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        }
        state.sessions[0].provider_cursor = Some(crate::model::ProviderResumeCursor::Codex {
            thread_id: "original".into(),
        });
        store.save(&mut state).unwrap();
        state.mark_session_dirty(id);
        let old = store.save_batch(&mut state);
        state.sessions[0].truncate_after_turn(1);
        state.sessions[0].history_generation = 1;
        state.sessions[0].provider_cursor = Some(crate::model::ProviderResumeCursor::Codex {
            thread_id: "retained-copy".into(),
        });
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        let index_revision = store.transcript_revision(id).unwrap();
        store.write_batch(&old).unwrap();
        assert_eq!(store.transcript_revision(id).unwrap(), index_revision);

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert_eq!(restored.sessions[0].history_generation, 1);
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        assert_eq!(restored.sessions[0].history_generation, 1);
        assert_eq!(restored.sessions[0].turns.len(), 1);
        assert_eq!(
            restored.sessions[0].provider_cursor,
            state.sessions[0].provider_cursor
        );
        restored.sessions[0].begin_turn("new request");
        restored.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        restored.mark_session_dirty(id);
        reopened.save(&mut restored).unwrap();
        // Even the other store's already prepared batch cannot lower the
        // generation or replace the current-generation appended turn.
        store.write_batch(&old).unwrap();
        let saved = reopened.load_session_detail(id).unwrap().unwrap();
        assert_eq!(saved.history_generation, 1);
        assert_eq!(saved.turns.len(), 2);
        assert!(saved.messages.iter().any(|m| m.content == "new request"));
        assert!(
            !saved
                .messages
                .iter()
                .any(|m| m.content == "removed request")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_released_batch_keeps_marks_for_sessions_dirtied_during_the_write() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::Assistant, "an answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);

        let batch = store.save_batch(&mut state);
        state.unmark_sessions_dirty(&batch.dirty_ids);
        // The mark lands while the batch is owned by the in-flight write —
        // clearing it here would lose the follow-up save.
        state.mark_session_dirty(session_id);
        store.write_batch(&batch).unwrap();
        assert!(state.dirty_sessions.contains(&session_id));

        // The batch itself still wrote the session it captured.
        let mut restored = store.load().unwrap();
        store.hydrate(&mut restored.sessions[0]).unwrap();
        assert!(
            restored.sessions[0]
                .messages
                .iter()
                .any(|message| message.content == "an answer")
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn agent_created_task_keeps_its_creator_in_the_catalog_after_a_stale_save() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let parent = state.sessions[0].id;
        let mut child = state.new_session(state.sessions[0].project_id, ProviderKind::Codex);
        child.spawn_group_root = Some(parent);
        child.begin_turn("Do the work");
        let child_id = child.id;
        state.push_session(child);
        store.save(&mut state).unwrap();

        let mut restored = store.load().unwrap();
        let child = restored
            .sessions
            .iter_mut()
            .find(|task| task.id == child_id)
            .unwrap();
        assert!(!child.detail_loaded);
        assert_eq!(child.spawn_group_root, Some(parent));
        store.hydrate(child).unwrap();
        assert_eq!(child.spawn_group_root, Some(parent));
        child.spawn_group_root = None;
        restored.mark_session_dirty(child_id);
        store.save(&mut restored).unwrap();

        let restored = store.load().unwrap();
        let child = restored
            .sessions
            .iter()
            .find(|task| task.id == child_id)
            .unwrap();
        assert_eq!(child.spawn_group_root, Some(parent));
        let detail = store.load_session_detail(child_id).unwrap().unwrap();
        assert_eq!(detail.spawn_group_root, Some(parent));
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_side_chat_round_trips_its_parent_link_in_the_list_projection() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let parent_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let mut side_chat = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        side_chat.side_chat_of = Some(parent_id);
        side_chat.begin_turn("look at the parent");
        side_chat.finish_active_turn(crate::model::TurnStatus::Completed);
        let side_chat_id = side_chat.id;
        state.sessions.push(side_chat);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let restored = reopened.load().unwrap();
        // The list projection carries the link without hydrating — the
        // daemon's cascade and the app's list filters both read it there.
        let side_chat = restored
            .sessions
            .iter()
            .find(|session| session.id == side_chat_id)
            .unwrap();
        assert_eq!(side_chat.side_chat_of, Some(parent_id));
        assert!(side_chat.is_side_chat());
        let parent = restored
            .sessions
            .iter()
            .find(|session| session.id == parent_id)
            .unwrap();
        assert_eq!(parent.side_chat_of, None);
        assert!(!parent.is_side_chat());

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn trim_idle_transcripts_releases_only_clean_unpinned_sessions_and_keeps_them_reloadable() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.sessions[0].project_id;
        let started = 1_700_000_000_u64;
        let ids = (0..5)
            .map(|index| {
                let mut session = AgentSession::new(project_id, ProviderKind::Codex);
                session.updated_at = started + index;
                session.begin_turn(format!("prompt {index}"));
                session.push_message(
                    crate::model::MessageRole::Assistant,
                    format!("answer {index}"),
                );
                session.finish_active_turn(crate::model::TurnStatus::Completed);
                let id = session.id;
                state.push_session(session);
                id
            })
            .collect::<Vec<_>>();
        let [
            dirty_id,
            pinned_id,
            oldest_releasable_id,
            middle_releasable_id,
            newest_id,
        ] = ids[..]
        else {
            panic!("expected five sessions");
        };
        store.save(&mut state).unwrap();

        // A pinned (live runtime) and a dirty (unsaved work) session are
        // never released; of the remaining three clean residents only the
        // newest survives a keep-one trim.
        let pinned: HashSet<Uuid> = HashSet::from([pinned_id]);
        state.mark_session_dirty(dirty_id);
        let released = state.trim_idle_transcripts(&pinned, 1);
        assert_eq!(released, 2);
        for session in state.sessions.iter().filter(|session| {
            session.id == oldest_releasable_id || session.id == middle_releasable_id
        }) {
            assert!(!session.detail_loaded);
            assert!(session.messages.is_empty());
            assert!(session.turns.is_empty());
            assert!(session.transcript_blocks.is_empty());
        }
        let newest = state
            .sessions
            .iter()
            .find(|session| session.id == newest_id)
            .unwrap();
        assert!(newest.detail_loaded);
        assert_eq!(newest.turns.len(), 1);

        // Released transcripts are still fully persisted: hydrating restores
        // one, and saving its skeleton later cannot erase the detail row.
        let releasable_index = state
            .sessions
            .iter()
            .position(|session| session.id == oldest_releasable_id)
            .unwrap();
        store
            .hydrate(&mut state.sessions[releasable_index])
            .unwrap();
        assert!(
            state.sessions[releasable_index]
                .messages
                .iter()
                .any(|message| message.content == "answer 2")
        );
        state.mark_session_dirty(oldest_releasable_id);
        store.save(&mut state).unwrap();
        let reopened = store_in(&directory);
        let mut reloaded = reopened.load().unwrap();
        let reloaded_index = reloaded
            .sessions
            .iter()
            .position(|session| session.id == oldest_releasable_id)
            .expect("released session still has a row");
        reopened
            .hydrate(&mut reloaded.sessions[reloaded_index])
            .unwrap();
        assert!(
            reloaded.sessions[reloaded_index]
                .messages
                .iter()
                .any(|message| message.content == "answer 2")
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn sent_attachment_presentation_round_trips_with_message_rows() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let attachment = MessageAttachment {
            path: PathBuf::from("/tmp/reference.png"),
            mention: "/tmp/reference.png".to_owned(),
            name: "reference.png".to_owned(),
            is_dir: false,
            is_image: true,
            blob_reference: Some("waku-blob:abcdef.png".to_owned()),
            pasted_text_preview: None,
            session_id: None,
        };
        state.sessions[0].begin_turn_with_presentation(
            "compare @/tmp/reference.png",
            Some("compare".to_owned()),
            vec![attachment.clone()],
            Vec::new(),
        );
        store.save(&mut state).unwrap();

        let restored = load_hydrated(&store);
        let message = &restored.sessions[0].messages[0];
        assert_eq!(message.content, "compare @/tmp/reference.png");
        assert_eq!(message.visible_content(), "compare");
        assert_eq!(message.attachments, vec![attachment]);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn atom_presentation_round_trips_with_message_rows() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = Uuid::new_v4();
        let display = format!(
            "fix {OPEN}{id}session:Big refactor{END} and {OPEN}Pasted text{END}",
            OPEN = waku_protocol::model::MESSAGE_ATOM_OPEN,
            END = waku_protocol::model::MESSAGE_ATOM_END,
            id = waku_protocol::model::encode_atom_session_id(session_id),
        );
        let atoms = vec![
            MessageAtom {
                label: "session:Big refactor".to_owned(),
                payload: format!("[session \"Big refactor\" (task_id: {session_id})]"),
                session_id: Some(session_id),
            },
            MessageAtom {
                label: "Pasted text".to_owned(),
                payload: "the pasted body".to_owned(),
                session_id: None,
            },
        ];
        state.sessions[0].begin_turn_with_presentation(
            "fix [session \"Big refactor\" (task_id: id)] and the pasted body",
            Some(display.clone()),
            Vec::new(),
            atoms.clone(),
        );
        store.save(&mut state).unwrap();

        let restored = load_hydrated(&store);
        let message = &restored.sessions[0].messages[0];
        assert_eq!(message.visible_content(), display);
        assert_eq!(message.atoms, atoms);

        fs::remove_dir_all(directory).ok();
    }

    /// Rows this store's connection has inserted, updated or deleted.
    fn rows_written(store: &StateStore) -> u64 {
        store
            .storage
            .lock()
            .as_ref()
            .expect("the store has saved at least once")
            .connection
            .total_changes()
    }

    /// A streaming turn saves once a second, and every one of those saves used
    /// to rewrite the entire transcript — measurably several frames of work at
    /// a couple of thousand messages. Counted in rows, because rows written is
    /// exactly what used to grow with history.
    #[test]
    fn a_save_only_writes_the_messages_that_changed() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        for turn in 0..20 {
            state.sessions[0].begin_turn(format!("prompt {turn}"));
            state.sessions[0].push_message(MessageRole::Assistant, format!("reply {turn}"));
            state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        }
        store.save(&mut state).unwrap();
        assert!(state.sessions[0].messages.len() >= 40);

        // Re-saving a dirty but otherwise unchanged session writes only its
        // list row. The unchanged detail and index rows stay untouched.
        let before = rows_written(&store);
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        let floor = rows_written(&store) - before;
        assert_eq!(floor, 1);

        let before = rows_written(&store);
        state
            .session_mut(id)
            .unwrap()
            .push_message(MessageRole::Assistant, "one more");
        store.save(&mut state).unwrap();
        assert_eq!(
            rows_written(&store) - before,
            floor + 3,
            "an append writes its message, index entry, and head"
        );

        // Length is not enough to tell rows apart: a typo fix keeps it.
        let before = rows_written(&store);
        let session = state.session_mut(id).unwrap();
        let original = session.messages[3].content.clone();
        let edited = original.chars().rev().collect::<String>();
        assert_eq!(edited.len(), original.len());
        assert_ne!(edited, original);
        session.messages[3].content = edited.clone();
        store.save(&mut state).unwrap();
        assert_eq!(
            rows_written(&store) - before,
            floor + 3,
            "an edit that preserves length writes the message row, index entry, and head"
        );

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        let messages = &restored.sessions[0].messages;
        assert_eq!(messages[3].content, edited, "the edit reached disk");
        assert_eq!(
            messages.last().unwrap().content,
            "one more",
            "and so did the append"
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_save_recovers_a_cached_message_claimed_by_another_task() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let first = state.sessions[0].id;
        state.session_mut(first).unwrap().begin_turn("keep this");
        store.save(&mut state).unwrap();
        let message = state.sessions[0].messages[0].clone();
        let mut other = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        other.begin_turn("another task");
        other.messages.push(message.clone());
        state.push_session(other);
        store.save(&mut state).unwrap();
        assert!(
            store
                .load_session_detail(first)
                .unwrap()
                .unwrap()
                .messages
                .is_empty()
        );

        state.mark_session_dirty(first);
        store.save(&mut state).unwrap();
        let restored = store.load_session_detail(first).unwrap().unwrap();
        assert_eq!(restored.messages[0].id, message.id);
        assert_eq!(restored.messages[0].content, "keep this");
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn hydration_preserves_saved_thread_goal() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        let session = state.session_mut(id).unwrap();
        session.begin_turn("question");
        session.thread_goal =
            Some(serde_json::from_str(r#"{"objective":"Finish task","status":"active"}"#).unwrap());
        store.save(&mut state).unwrap();

        let mut restored = store.load().unwrap();
        let session = restored.session_mut(id).unwrap();
        assert!(!session.detail_loaded);
        store.hydrate(session).unwrap();
        assert_eq!(
            session.thread_goal.as_ref().unwrap().objective,
            "Finish task"
        );

        let mut newer = store.load().unwrap();
        let session = newer.session_mut(id).unwrap();
        session.thread_goal =
            Some(serde_json::from_str(r#"{"objective":"Live update","status":"active"}"#).unwrap());
        store.hydrate(session).unwrap();
        assert_eq!(
            session.thread_goal.as_ref().unwrap().objective,
            "Live update"
        );

        state.session_mut(id).unwrap().thread_goal = None;
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        let mut cleared = store.load().unwrap();
        let session = cleared.session_mut(id).unwrap();
        store.hydrate(session).unwrap();
        assert!(session.thread_goal.is_none());
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_save_updates_stored_positions_after_reordering_messages() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        let session = state.session_mut(id).unwrap();
        session.begin_turn("question");
        session.push_message(MessageRole::Assistant, "first");
        session.push_message(MessageRole::Assistant, "second");
        store.save(&mut state).unwrap();
        state.session_mut(id).unwrap().messages.swap(1, 2);
        store.save(&mut state).unwrap();
        let restored = store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(restored.messages[1].content, "second");
        assert_eq!(restored.messages[2].content, "first");
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_skeleton_is_never_written_back_over_stored_history() {
        // The failure this guards against is silent and total: saving a session
        // whose transcript was never fetched would replace it with nothing.
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::User, "keep me");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert!(!restored.sessions[0].detail_loaded);
        // Mark it dirty anyway, the worst case.
        let id = restored.sessions[0].id;
        restored.mark_session_dirty(id);
        reopened.save(&mut restored).unwrap();

        let checked = load_hydrated(&store_in(&directory));
        assert_eq!(checked.sessions[0].turns.len(), 1, "turns survived");
        assert!(
            checked.sessions[0]
                .messages
                .iter()
                .any(|message| message.content == "keep me"),
            "messages survived"
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn blob_sweep_keeps_images_of_sessions_that_are_not_loaded() {
        // Sweeping from memory would treat an unhydrated session as owning no
        // images and delete screenshots that are still referenced.
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let payload = vec![4u8; 32 * 1024];
        let data_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&payload)
        );
        let id = state.sessions[0].id;
        state.sessions[0].begin_turn("Screenshot");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state
            .session_mut(id)
            .unwrap()
            .transcript_blocks
            .push(TranscriptBlock {
                after_message: 0,
                turn_id: None,
                activities: vec![
                    ActivityItem::new(None, ActivityKind::Tool, "Screenshot", None, true)
                        .with_image_urls(vec![data_url]),
                ],
            });
        store.save(&mut state).unwrap();

        // Reopen without hydrating anything, then sweep.
        let reopened = store_in(&directory);
        let restored = reopened.load().unwrap();
        assert!(!restored.sessions[0].detail_loaded);
        reopened.blob_sweep()();

        let checked = load_hydrated(&store_in(&directory));
        let activities = &checked.sessions[0].transcript_blocks[0].activities;
        let path = store
            .blobs()
            .path_for(&activities[0].image_urls[0])
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), payload, "the image survived");

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn blob_sweep_keeps_clipboard_attachments_in_composer_drafts() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        // Open the database so the sweep has a migrated source to scan.
        store.load().unwrap();
        let payload = vec![9u8; 1024];
        let reference = store
            .blobs()
            .store_image_bytes("image/png", &payload)
            .unwrap();
        let path = store.blobs().path_for(&reference).unwrap();

        let project_id = Uuid::new_v4();
        let mut drafts = ComposerDrafts::default();
        drafts.set(
            ComposerDraftKey::NewSession(project_id),
            ComposerDraft {
                text: String::new(),
                attachments: vec![ComposerDraftAttachment {
                    path: path.clone(),
                    mention: path.display().to_string(),
                    name: "image.png".to_owned(),
                    is_dir: false,
                    is_image: true,
                    blob_reference: Some(reference),
                    pasted_text_preview: None,
                    session_id: None,
                }],
                annotations: Vec::new(),
                inline_atoms: Vec::new(),
            },
        );
        ComposerDraftStore::for_state_path(&directory.join("app.db"))
            .save(drafts, 1)
            .unwrap();

        store.blob_sweep()();

        assert_eq!(fs::read(path).unwrap(), payload);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn development_data_directory_override() {
        const PROBE: &str = "GODDARD_TEST_DATA_DIRECTORY";
        if let Some(directory) = std::env::var_os(PROBE) {
            assert_eq!(
                StateStore::default_path(),
                PathBuf::from(directory).join("app.db")
            );
            return;
        }

        // Run in a child so environment overrides cannot race other tests.
        // This test also runs under --release to cover the dev channel daemon.
        let directory = temporary_directory();
        let variable = if cfg!(debug_assertions) {
            "GODDARD_DATA_DIR"
        } else {
            "GODDARD_DEV_DATA_DIR"
        };
        let other_variable = if cfg!(debug_assertions) {
            "GODDARD_DEV_DATA_DIR"
        } else {
            "GODDARD_DATA_DIR"
        };
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::tests::development_data_directory_override",
                "--nocapture",
            ])
            .env(other_variable, directory.join("wrong-profile"))
            .env(variable, &directory)
            .env(PROBE, &directory)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::tests::default_path_is_build_specific",
                "--nocapture",
            ])
            .env(variable, "")
            .env(other_variable, &directory)
            .env_remove(PROBE)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn default_path_is_build_specific() {
        const PROBE: &str = "GODDARD_TEST_DEFAULT_PATH";
        if std::env::var_os(PROBE).is_none() {
            // Run in a child so data-dir overrides cannot race other
            // tests — the daemon exports GODDARD_DATA_DIR into employee
            // and dev shells.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "persistence::tests::default_path_is_build_specific",
                    "--nocapture",
                ])
                .env(PROBE, "1")
                .env_remove("GODDARD_DATA_DIR")
                .env_remove("GODDARD_DEV_DATA_DIR")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let path = StateStore::default_path();
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("app.db")));
        let directory = path.parent().and_then(Path::file_name);
        let store = StateStore::new(path.clone());
        assert_eq!(store.app_state_path, path.with_file_name("state.json"));

        // Debug files stay inside the checkout so development cannot read or
        // write the installed app's settings.
        #[cfg(debug_assertions)]
        {
            assert_eq!(directory, Some(std::ffi::OsStr::new("temp")));
            let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .unwrap();
            assert!(path.starts_with(checkout));
            assert_eq!(store.app_settings_path, path.with_file_name("app.json"));
            assert_eq!(
                store.legacy_settings_paths,
                [path.with_file_name("settings.json")]
            );
        }
        #[cfg(not(debug_assertions))]
        {
            assert_eq!(directory, Some(std::ffi::OsStr::new("Goddard")));
            let configuration_directory = dirs::home_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join(crate::identity::HOME_DIRECTORY_NAME);
            assert_eq!(
                store.app_settings_path,
                configuration_directory.join("app.json")
            );
            assert_eq!(
                store.legacy_settings_paths,
                [configuration_directory.join("settings.json")]
            );
        }
    }

    #[test]
    fn state_round_trips() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].model = Some("gpt-5.6-luna".into());
        state.last_model = Some("gpt-5.6-luna".into());
        state.sessions[0].reasoning_effort = Some("xhigh".into());
        state.last_reasoning_effort = Some("xhigh".into());
        state.sessions[0].service_tier = Some("fast".into());
        state.last_service_tier = Some("fast".into());
        state.sessions[0].context_window = Some("1m".into());
        state.last_context_window = Some("1m".into());
        state.remember_model_traits(
            ProviderKind::Codex,
            "gpt-5.6-luna",
            Some("xhigh".into()),
            Some("fast".into()),
            Some("1m".into()),
        );
        state.sessions[0].runtime_mode = crate::model::RuntimeMode::Auto;
        state.favorite_models.push(FavoriteModel {
            provider: ProviderKind::Codex,
            model: "gpt-5.6-luna".into(),
            effort: None,
            fast: false,
        });
        state.theme = ThemeSettings {
            mode: crate::theme::ThemeMode::Light,
            ..ThemeSettings::default()
        };
        state.projects[0].friend_peer_id = Some("peer-endpoint-id".into());
        state.projects[0].kind = Some(ProjectKind::Friends);
        state.sessions[0].friend_peer_id = Some("peer-endpoint-id".into());
        state.sessions[0].friend_peer_name = Some("maya".into());
        state.language = AppLanguage::SimplifiedChinese;
        state.sidebar_visible = false;
        state.right_panel_visible = false;
        state.sidebar_width = 318.0;
        state.right_panel_width = 612.0;
        state.computer_use_enabled = false;
        state.computer_use_allowed_apps.push(ComputerAppGrant {
            bundle_id: "com.apple.Safari".into(),
            app_name: "Safari".into(),
            verified: false,
        });
        state.sessions[0].begin_turn("Persist this session");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: None,
            activities: vec![
                ActivityItem::from_reasoning(
                    ReasoningBlock {
                        content: "Checking the source".into(),
                        started_at_ms: 1_000,
                        finished_at_ms: 2_500,
                    },
                    true,
                ),
                ActivityItem::new(
                    Some("tool-1".into()),
                    ActivityKind::Search,
                    "Read src/main.rs",
                    Some("{\"path\":\"src/main.rs\"}".into()),
                    true,
                ),
            ],
        });
        let daemon_settings = state.daemon_settings();
        store.save(&mut state).unwrap();

        let mut restored = load_hydrated(&store_in(&directory));
        restored.apply_daemon_settings(daemon_settings);
        assert_eq!(restored.projects[0].name, "project");
        assert_eq!(
            restored.projects[0].friend_peer_id.as_deref(),
            Some("peer-endpoint-id")
        );
        assert!(restored.projects[0].is_friends());
        assert_eq!(
            restored.sessions[0].friend_peer_id.as_deref(),
            Some("peer-endpoint-id")
        );
        assert_eq!(
            restored.sessions[0].friend_peer_name.as_deref(),
            Some("maya")
        );
        assert_eq!(restored.sessions.len(), 1);
        assert_eq!(restored.sessions[0].model.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(restored.last_model.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(restored.last_reasoning_effort.as_deref(), Some("xhigh"));
        assert_eq!(restored.last_service_tier.as_deref(), Some("fast"));
        assert_eq!(
            restored.sessions[0].reasoning_effort.as_deref(),
            Some("xhigh")
        );
        assert_eq!(restored.sessions[0].service_tier.as_deref(), Some("fast"));
        assert_eq!(restored.last_context_window.as_deref(), Some("1m"));
        assert_eq!(restored.sessions[0].context_window.as_deref(), Some("1m"));
        assert_eq!(
            restored.model_traits_for(ProviderKind::Codex, "gpt-5.6-luna"),
            (Some("xhigh".into()), Some("fast".into()), Some("1m".into()))
        );
        assert_eq!(
            restored.sessions[0].runtime_mode,
            crate::model::RuntimeMode::Auto
        );
        assert_eq!(restored.favorite_models, state.favorite_models);
        assert_eq!(restored.theme, state.theme);
        assert_eq!(restored.language, AppLanguage::SimplifiedChinese);
        assert!(!restored.sidebar_visible);
        assert!(!restored.right_panel_visible);
        assert_eq!(restored.sidebar_width, 318.0);
        assert_eq!(restored.right_panel_width, 612.0);
        assert!(!restored.computer_use_enabled);
        assert_eq!(
            restored.computer_use_allowed_apps,
            state.computer_use_allowed_apps
        );
        assert_eq!(restored.sessions[0].transcript_blocks.len(), 1);
        assert_eq!(
            restored.sessions[0].transcript_blocks[0].activities.len(),
            2
        );
        assert_eq!(
            restored.sessions[0].transcript_blocks[0].activities[0]
                .reasoning
                .as_ref()
                .map(|reasoning| reasoning.content.as_str()),
            Some("Checking the source")
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn unchanged_sessions_are_not_rewritten() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("First");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let quiet = {
            let mut session = state.new_session(state.projects[0].id, ProviderKind::Codex);
            session.begin_turn("Quiet");
            session.finish_active_turn(crate::model::TurnStatus::Completed);
            session
        };
        let quiet_id = quiet.id;
        state.sessions.push(quiet);
        store.save(&mut state).unwrap();

        // Stamp the quiet session's row so any write would overwrite the mark.
        let connection = Connection::open(directory.join("app.db")).unwrap();
        connection
            .execute(
                "UPDATE sessions SET title = 'untouched' WHERE id = ?1",
                params![quiet_id.to_string()],
            )
            .unwrap();

        // Change the other session, through the accessor that marks it dirty.
        let active_id = state.sessions[0].id;
        let session = state.session_mut(active_id).unwrap();
        session.begin_turn("Second");
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let quiet_title: String = connection
            .query_row(
                "SELECT title FROM sessions WHERE id = ?1",
                params![quiet_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            quiet_title, "untouched",
            "a session nobody touched was not rewritten"
        );
        drop(connection);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_session_changed_without_the_accessor_is_not_written() {
        // The dirty set is the contract: bypassing `session_mut` means the
        // change does not reach disk. This pins that so the invariant is
        // visible rather than discovered later as data loss.
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        state.sessions[0].begin_turn("First");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        state.sessions[0].title = "bypassed".into();
        store.save(&mut state).unwrap();
        assert_eq!(
            store_in(&directory).load().unwrap().sessions[0].title,
            "New task",
            "an unmarked change stays in memory"
        );

        // Going through the accessor persists it.
        state.session_mut(id).unwrap().title = "marked".into();
        store.save(&mut state).unwrap();
        assert_eq!(
            store_in(&directory).load().unwrap().sessions[0].title,
            "marked"
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn renaming_a_skeleton_updates_metadata_without_erasing_its_transcript() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        state.sessions[0].begin_turn("Keep this transcript");
        state.sessions[0].push_message(MessageRole::Assistant, "still here");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert!(!restored.sessions[0].detail_loaded);
        assert!(restored.session_mut(id).unwrap().set_title("Renamed task"));
        reopened.save(&mut restored).unwrap();

        let checked = load_hydrated(&store_in(&directory));
        assert_eq!(checked.sessions[0].title, "Renamed task");
        assert!(
            checked.sessions[0]
                .messages
                .iter()
                .any(|message| message.content == "still here")
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_new_session_is_written_even_without_being_marked() {
        // Safety net: a session with no row yet is always written, so a missed
        // mark can never lose a whole session.
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Unmarked");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.dirty_sessions.clear();

        store.save(&mut state).unwrap();

        assert_eq!(store_in(&directory).load().unwrap().sessions.len(), 1);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn app_settings_and_app_managed_state_live_in_separate_json_files() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.theme = ThemeSettings {
            mode: crate::theme::ThemeMode::Light,
            ..ThemeSettings::default()
        };
        state.language = AppLanguage::SimplifiedChinese;
        state.sidebar_width = 301.0;
        store.save(&mut state).unwrap();

        let settings = directory.join("app.json");
        let text = fs::read_to_string(&settings).unwrap();
        assert!(
            text.contains('\n'),
            "settings are pretty-printed for editing"
        );
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value["theme"],
            serde_json::json!({"mode": "light", "light": "light", "dark": "dark"})
        );
        assert_eq!(value["language"], "simplified-chinese");
        for daemon_key in [
            "computer_use_enabled",
            "computer_use_experiment_enabled",
            "computer_use_allowed_apps",
            "disabled_providers",
            "provider_binary_overrides",
        ] {
            assert!(
                value.get(daemon_key).is_none(),
                "{daemon_key} leaked into app.json"
            );
        }
        for app_managed_key in [
            "version",
            "app_state_version",
            "analytics_id",
            "selected_project",
            "selected_session",
            "last_provider",
            "last_model",
            "last_reasoning_effort",
            "last_service_tier",
            "last_context_window",
            "remembered_model_traits",
            "sidebar_visible",
            "right_panel_visible",
            "sidebar_width",
            "right_panel_width",
        ] {
            assert!(
                value.get(app_managed_key).is_none(),
                "{app_managed_key} leaked into app.json"
            );
        }

        let app_state: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("state.json")).unwrap()).unwrap();
        assert_eq!(app_state["sidebar_width"], 301.0);
        assert_eq!(app_state["app_state_version"], APP_STATE_VERSION);
        for setting_key in [
            "analytics_enabled",
            "favorite_models",
            "theme",
            "language",
            "computer_use_enabled",
            "computer_use_experiment_enabled",
            "computer_use_allowed_apps",
            "disabled_providers",
            "provider_binary_overrides",
        ] {
            assert!(
                app_state.get(setting_key).is_none(),
                "{setting_key} leaked into state.json"
            );
        }

        // A hand edit is picked up on the next load.
        let edited = text.replace("simplified-chinese", "english");
        fs::write(&settings, edited).unwrap();
        let restored = store_in(&directory).load().unwrap();
        assert_eq!(restored.language, AppLanguage::English);
        assert_eq!(restored.sidebar_width, 301.0);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn app_state_changes_do_not_rewrite_app_settings() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        store.save(&mut state).unwrap();

        let settings_path = directory.join("app.json");
        let mut user_document: serde_json::Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        user_document["future_setting"] = serde_json::Value::Bool(true);
        let user_document = serde_json::to_vec(&user_document).unwrap();
        fs::write(&settings_path, &user_document).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        restored.sidebar_width = 333.0;
        reopened.save(&mut restored).unwrap();

        assert_eq!(fs::read(&settings_path).unwrap(), user_document);
        let app_state: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("state.json")).unwrap()).unwrap();
        assert_eq!(app_state["sidebar_width"], 333.0);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn migrations_run_once_and_are_recorded() {
        let connection = Connection::open_in_memory().unwrap();

        assert_eq!(
            apply_migrations(&connection).unwrap(),
            MIGRATIONS.len(),
            "all run on a fresh database"
        );

        let recorded: Vec<String> = connection
            .prepare("SELECT tag FROM migrations ORDER BY tag")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(
            recorded,
            MIGRATIONS
                .iter()
                .map(|(tag, _)| tag.to_string())
                .collect::<Vec<_>>()
        );

        // Re-running is a no-op; a second CREATE TABLE would otherwise error.
        assert_eq!(apply_migrations(&connection).unwrap(), 0);
    }

    #[test]
    fn concurrent_migration_runners_do_not_reapply_schema_changes() {
        let directory = temporary_directory();
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("app.db");
        let first = Connection::open(&path).unwrap();
        first.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        let second = Connection::open(&path).unwrap();
        let start = std::sync::Barrier::new(2);
        let applied = std::thread::scope(|scope| {
            let worker_start = &start;
            let worker = scope.spawn(move || {
                worker_start.wait();
                apply_migrations(&second).unwrap()
            });
            start.wait();
            apply_migrations(&first).unwrap() + worker.join().unwrap()
        });
        assert_eq!(applied, MIGRATIONS.len());
        assert_eq!(apply_migrations(&first).unwrap(), 0);
        drop(first);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn recorded_migrations_are_skipped() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(MIGRATIONS_TABLE).unwrap();
        // Claim every migration already ran. The tables do not exist, so
        // anything that did run would fail loudly.
        for (tag, _) in MIGRATIONS {
            connection
                .execute(
                    "INSERT INTO migrations(tag, applied_at) VALUES(?1, 0)",
                    params![tag],
                )
                .unwrap();
        }

        assert_eq!(apply_migrations(&connection).unwrap(), 0);
        assert!(
            connection
                .query_row::<i64, _, _>("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
                .is_err(),
            "nothing ran, so the schema was never created"
        );
    }

    #[test]
    fn a_half_applied_run_resumes_from_where_it_stopped() {
        let connection = Connection::open_in_memory().unwrap();
        apply_migrations(&connection).unwrap();

        // The initial schema deliberately cannot replay over existing tables.
        // Later migrations may be idempotent (including standalone Boss setup),
        // so choosing the newest migration would not test failure reporting.
        let (last, _) = &MIGRATIONS[0];
        connection
            .execute("DELETE FROM migrations WHERE tag = ?1", params![last])
            .unwrap();

        // It re-runs and fails loudly rather than silently skipping, because
        // the tables it creates already exist.
        let error = apply_migrations(&connection).unwrap_err();
        assert!(
            error.to_string().contains(last),
            "the failure names the migration: {error}"
        );
    }

    #[test]
    fn auto_title_migration_preserves_existing_generated_titles_as_fallbacks() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(MIGRATIONS_TABLE).unwrap();
        connection.execute_batch(MIGRATIONS[0].1).unwrap();
        connection
            .execute(
                "INSERT INTO migrations(tag, applied_at) VALUES(?1, 0)",
                params![MIGRATIONS[0].0],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO sessions(
                    id, project_id, title, provider, model, status,
                    created_at, updated_at, last_reply_at
                 ) VALUES('session-1', 'project-1', 'Investigate the parser',
                          'codex', NULL, 'idle', 1, 1, NULL)",
                [],
            )
            .unwrap();

        assert_eq!(apply_migrations(&connection).unwrap(), MIGRATIONS.len() - 1);
        let (title, auto_title): (String, Option<String>) = connection
            .query_row(
                "SELECT title, auto_title FROM sessions WHERE id = 'session-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, AgentSession::DEFAULT_TITLE);
        assert_eq!(auto_title.as_deref(), Some("Investigate the parser"));
    }

    #[test]
    fn effort_migration_backfills_and_column_saves_survive_hydration() {
        let root = std::env::temp_dir().join(format!("effort-migration-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = StateStore::daemon(root.join("app.db"));
        let connection = Connection::open(store.path()).unwrap();
        connection.execute_batch(MIGRATIONS_TABLE).unwrap();
        let migration = MIGRATIONS
            .iter()
            .position(|(_, sql)| sql.contains("ADD `reasoning_effort`"))
            .unwrap();
        for (tag, sql) in &MIGRATIONS[..migration] {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO migrations(tag, applied_at) VALUES(?1, 0)",
                    params![tag],
                )
                .unwrap();
        }
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("Preserve transcript");
        session.reasoning_effort = Some("max".into());
        let data = serde_json::to_string(&session).unwrap();
        connection.execute("INSERT INTO sessions(id, project_id, title, provider, status, created_at, updated_at) VALUES(?1, ?2, 'Task', 'codex', 'working', 1, 1)", params![session.id.to_string(), session.project_id.to_string()]).unwrap();
        connection
            .execute(
                "INSERT INTO session_details(session_id, data) VALUES(?1, ?2)",
                params![session.id.to_string(), data],
            )
            .unwrap();
        assert_eq!(
            apply_migrations(&connection).unwrap(),
            MIGRATIONS.len() - migration
        );
        drop(connection);
        let mut state = store.load().unwrap();
        assert_eq!(state.sessions[0].reasoning_effort.as_deref(), Some("max"));
        assert!(!state.sessions[0].detail_loaded);
        // A list-only edit clears effort without rewriting the older blob.
        state.sessions[0].reasoning_effort = None;
        state.mark_session_dirty(session.id);
        store.save(&mut state).unwrap();
        let mut reloaded = store.load().unwrap();
        assert_eq!(reloaded.sessions[0].reasoning_effort, None);
        store.hydrate(&mut reloaded.sessions[0]).unwrap();
        assert_eq!(reloaded.sessions[0].reasoning_effort, None);
        assert!(reloaded.sessions[0].detail_loaded);
        // The store holds the database open; Windows cannot delete it first.
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_migration_backfills_the_column_from_session_details() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(MIGRATIONS_TABLE).unwrap();
        // Every migration except the one that adds the workspace column,
        // recorded as applied. Later migrations must keep running — the
        // workspace backfill is no longer the last entry.
        let workspace_migration = MIGRATIONS
            .iter()
            .position(|(_, sql)| sql.contains("ADD `workspace`"))
            .expect("a migration adds the workspace column");
        for (tag, sql) in MIGRATIONS
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != workspace_migration)
            .map(|(_, migration)| migration)
        {
            connection.execute_batch(sql).unwrap();
            connection
                .execute(
                    "INSERT INTO migrations(tag, applied_at) VALUES(?1, 0)",
                    params![tag],
                )
                .unwrap();
        }
        for id in ["session-1", "session-2"] {
            connection
                .execute(
                    "INSERT INTO sessions(
                        id, project_id, title, provider, status,
                        created_at, updated_at
                     ) VALUES(?1, 'project-1', 'Task', 'codex', 'idle', 1, 1)",
                    params![id],
                )
                .unwrap();
        }
        // A stored worktree session carries the workspace inside the detail
        // blob; a local session omits the field entirely.
        connection
            .execute(
                "INSERT INTO session_details(session_id, data) VALUES(
                    'session-1',
                    '{\"workspace\":{\"kind\":\"worktree\",\"path\":\"/tmp/wt/task\",\"name\":\"task\",\"branch\":\"wt/task\"}}'
                 )",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO session_details(session_id, data) VALUES(
                    'session-2', '{}'
                 )",
                [],
            )
            .unwrap();

        assert_eq!(apply_migrations(&connection).unwrap(), 1);
        let workspace: Option<String> = connection
            .query_row(
                "SELECT workspace FROM sessions WHERE id = 'session-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let parsed: SessionWorkspace =
            serde_json::from_str(&workspace.expect("workspace backfilled")).unwrap();
        assert_eq!(
            parsed,
            SessionWorkspace::Worktree {
                path: PathBuf::from("/tmp/wt/task"),
                name: "task".into(),
                branch: Some("wt/task".into()),
                base_branch: None,
                adopted_by: None,
                borrowed: false,
            }
        );
        let local: Option<String> = connection
            .query_row(
                "SELECT workspace FROM sessions WHERE id = 'session-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(local, None);
    }

    #[test]
    fn messages_round_trip_through_their_own_table() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::User, "how do I center a div");
        state.sessions[0].push_message(MessageRole::Assistant, "flexbox");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].begin_hidden_turn("Continue the current task if able.");
        state.sessions[0].push_message(MessageRole::Assistant, "kept going");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].messages[0].reference_context = Some(crate::model::ReferenceContext {
            project_root: "/employee-project".into(),
            worktree: Some("/employee-worktree".into()),
        });
        let expected = state.sessions[0].messages.clone();
        store.save(&mut state).unwrap();

        // The JSON column must not carry a second copy that could drift.
        let connection = Connection::open(directory.join("app.db")).unwrap();
        let data: String = connection
            .query_row("SELECT data FROM session_details LIMIT 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(
            !serde_json::from_str::<serde_json::Value>(&data)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("messages"),
            "messages live only in their own table"
        );
        // Old databases retain the retired cosmetic column. Its value must
        // not prevent loading the rest of the transcript.
        connection
            .execute(
                "UPDATE messages SET context_mark = ?1 WHERE id = ?2",
                params![r#"{"focus":"app"}"#, expected[1].id.to_string()],
            )
            .unwrap();
        drop(connection);

        let restored = load_hydrated(&store_in(&directory));
        let messages = &restored.sessions[0].messages;
        assert_eq!(messages.len(), expected.len());
        assert!(expected.len() >= 2, "the turn and both replies are present");
        for (restored, expected) in messages.iter().zip(&expected) {
            assert_eq!(restored.id, expected.id);
            assert_eq!(restored.role, expected.role);
            assert_eq!(restored.content, expected.content);
            assert_eq!(restored.turn_id, expected.turn_id);
            assert_eq!(restored.created_at, expected.created_at);
            assert_eq!(restored.streaming, expected.streaming);
            assert_eq!(restored.hidden, expected.hidden);
            assert_eq!(restored.reference_context, expected.reference_context);
        }
        assert!(messages[3].hidden, "the continue nudge survives the save");

        // Metadata-only changes must also invalidate the incremental message write.
        state.sessions[0].messages[0]
            .reference_context
            .as_mut()
            .unwrap()
            .worktree = None;
        state.mark_session_dirty(state.sessions[0].id);
        store.save(&mut state).unwrap();
        let restored = load_hydrated(&store_in(&directory));
        assert_eq!(
            restored.sessions[0].messages[0]
                .reference_context
                .as_ref()
                .unwrap()
                .worktree,
            None
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn message_search_reads_skeleton_history_and_prefers_user_matches() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        let user_match_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Older user needle at 100%_literal");
        state.sessions[0].push_message(MessageRole::Assistant, "Newer assistant needle");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);

        let mut assistant_match = AgentSession::new(project_id, ProviderKind::Codex);
        let assistant_match_id = assistant_match.id;
        assistant_match.begin_turn("Ordinary prompt");
        assistant_match.push_message(MessageRole::System, "System needle is private");
        assistant_match.push_message(MessageRole::Assistant, "Streaming needle");
        assistant_match.messages.last_mut().unwrap().streaming = true;
        assistant_match.push_message(MessageRole::Assistant, "Final assistant needle");
        assistant_match.finish_active_turn(crate::model::TurnStatus::Completed);
        assistant_match.push_notice_message(
            MessageRole::Assistant,
            "the Goddard daemon restarted and this turn could not be reattached",
            TranscriptNotice::Status {
                kind: TranscriptNoticeStatus::Error,
            },
        );
        assistant_match.begin_hidden_turn("Hidden continue needle");
        assistant_match.finish_active_turn(crate::model::TurnStatus::Interrupted);
        state.sessions.push(assistant_match);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let skeletons = reopened.load().unwrap();
        assert!(
            skeletons
                .sessions
                .iter()
                .all(|session| !session.detail_loaded)
        );
        assert!(
            skeletons
                .sessions
                .iter()
                .all(|session| session.messages.is_empty())
        );

        let matches = reopened.session_message_search(
            "needle".into(),
            50,
            SessionMessageSearchScope::Active,
            None,
            None,
        )()
        .unwrap();
        assert_eq!(
            matches
                .iter()
                .map(|matched| (matched.session_id, matched.source))
                .collect::<Vec<_>>(),
            vec![
                (user_match_id, MessageRole::User),
                (assistant_match_id, MessageRole::Assistant),
            ]
        );
        assert_eq!(
            matches[0].message_id, state.sessions[0].messages[0].id,
            "the hit names the matched user message"
        );
        assert!(matches[0].snippet.contains("user needle"));
        assert!(matches[1].snippet.contains("Final assistant needle"));
        assert!(!matches[1].snippet.contains("Streaming"));
        assert!(!matches[1].snippet.contains("System"));
        assert_eq!(
            reopened.session_message_search(
                "100%_literal".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None,
            )()
            .unwrap()
            .iter()
            .map(|matched| matched.session_id)
            .collect::<Vec<_>>(),
            vec![user_match_id],
            "SQL wildcard characters are searched literally"
        );
        assert!(
            reopened.session_message_search(
                "Hidden continue".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None,
            )()
            .unwrap()
            .is_empty(),
            "a hidden prompt never surfaces in search"
        );
        assert!(
            reopened.session_message_search(
                "reattached".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None,
            )()
            .unwrap()
            .is_empty(),
            "a synthesized notice never surfaces in search"
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn message_search_can_be_confined_to_the_last_turns() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("the needle opens the first turn");
        state.sessions[0].push_message(MessageRole::Assistant, "early answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].begin_turn("a quiet middle turn");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].begin_turn("the needle returns in the last turn");
        state.sessions[0].push_message(MessageRole::Assistant, "latest needle answer");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        // Pushed without a running turn, this row belongs to no turn at all.
        state.sessions[0].push_message(MessageRole::Assistant, "unturned needle");
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let hits = |needle: &str, last_turns: Option<usize>| {
            reopened.session_message_search(
                needle.into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                last_turns,
            )()
            .unwrap()
        };

        // The whole transcript matches either turn; the ranked excerpt is
        // the newest user hit — turn three's prompt.
        let matched = hits("needle", None);
        assert_eq!(matched.len(), 1);
        assert!(matched[0].snippet.contains("last turn"));
        // Only the last turn is scanned, and it still carries a needle.
        let matched = hits("needle", Some(1));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].session_id, session_id);
        assert!(matched[0].snippet.contains("last turn"));

        // A phrase unique to the first turn falls out of the last-one and
        // last-two windows and comes back once every turn is in scope.
        assert_eq!(hits("opens the first turn", None).len(), 1);
        assert!(hits("opens the first turn", Some(1)).is_empty());
        assert!(hits("opens the first turn", Some(2)).is_empty());
        assert_eq!(hits("opens the first turn", Some(3)).len(), 1);

        // An unturned message is never inside a last-N window, and a
        // zero-turn window matches nothing.
        assert_eq!(hits("unturned needle", None).len(), 1);
        assert!(hits("unturned needle", Some(3)).is_empty());
        assert!(hits("needle", Some(0)).is_empty());

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn message_search_requires_all_words_and_preserves_quoted_phrases() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Retry an expired\ntoken at src/auth.rs:100%_literal");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let mut split = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        split.begin_turn("retry");
        split.push_message(MessageRole::Assistant, "token");
        split.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(split);
        store.save(&mut state).unwrap();
        let hits = |query: &str| {
            store.session_message_search(
                query.into(),
                10,
                SessionMessageSearchScope::Active,
                None,
                None,
            )()
            .unwrap()
        };
        for query in [
            "retry token",
            "token retry",
            "token src/auth.rs:100%_literal",
        ] {
            let found = hits(query);
            assert_eq!(found.len(), 1, "{query}");
            assert!(found[0].snippet.contains("Retry an expired token"));
        }
        assert!(hits("retry missing").is_empty());
        assert!(hits("\"retry token\"").is_empty());
        assert_eq!(hits("\"Retry an expired\" token").len(), 1);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn message_search_ranks_the_best_passage_before_limiting_tasks() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let wanted = state.sessions[0].id;
        state.sessions[0].begin_turn("retry an expired token");
        state.sessions[0].push_message(MessageRole::Assistant, "retry token");
        let message_id = state.sessions[0].messages.last().unwrap().id;
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].updated_at = 1;
        for _ in 0..60 {
            let mut newer = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
            newer.begin_turn("retry an expired token");
            newer.finish_active_turn(crate::model::TurnStatus::Completed);
            newer.updated_at = 100;
            state.push_session(newer);
        }
        store.save(&mut state).unwrap();
        let hits = store.session_message_search(
            "retry token".into(),
            1,
            SessionMessageSearchScope::Active,
            None,
            None,
        )()
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, wanted);
        assert_eq!(hits[0].message_id, message_id);
        assert_eq!(hits[0].source, MessageRole::Assistant);
        assert_eq!(hits[0].snippet, "retry token");
        assert!(hits[0].relevance.unwrap() > 2000000);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn message_search_snippets_center_the_literal_query_and_stay_bounded() {
        let text = format!("{}100%_needle{}", "before ".repeat(80), " after".repeat(80));
        let snippet = build_session_search_snippet(
            &text,
            &parse_session_message_search("100%_needle"),
            false,
        );
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with('…'));
        assert!(snippet.contains("100%_needle"));
        assert!(snippet.chars().count() <= SESSION_SEARCH_SNIPPET_CHARS);
    }

    #[test]
    fn message_search_prefers_all_whole_terms_before_selecting_passages_and_limiting_tasks() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let whole = state.sessions[0].id;
        state.sessions[0].begin_turn("preflight checking");
        state.sessions[0].push_message(
            MessageRole::Assistant,
            format!(
                "preflight checking. {}(Flight), final check.",
                "text ".repeat(70)
            ),
        );
        let whole_message = state.sessions[0].messages.last().unwrap().id;
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].updated_at = 1;

        let mut loose = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        let loose_id = loose.id;
        loose.begin_turn("flight checking");
        loose.finish_active_turn(crate::model::TurnStatus::Completed);
        loose.updated_at = 100;
        state.push_session(loose);
        store.save(&mut state).unwrap();

        let search = |query: &str, limit| {
            store.session_message_search(
                query.into(),
                limit,
                SessionMessageSearchScope::Active,
                None,
                None,
            )()
            .unwrap()
        };
        let first = search("flight check", 1);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].session_id, whole);
        assert_eq!(first[0].message_id, whole_message);
        assert!(first[0].snippet.contains("(Flight), final check."));

        let both = search("flight check", 10);
        assert_eq!(
            both.iter().map(|hit| hit.session_id).collect::<Vec<_>>(),
            [whole, loose_id],
        );
        let quoted = search("\"flight check\"", 10);
        assert_eq!(quoted.len(), 2);
        assert!(
            quoted
                .iter()
                .all(|hit| hit.relevance.unwrap() < SESSION_SEARCH_WHOLE_WORD_BONUS)
        );
        fs::remove_dir_all(directory).ok();
    }

    /// History search is per-source: each retained record contributes one
    /// ranked excerpt, dates bound the matched messages, and the total
    /// survives paging so the caller can continue.
    #[test]
    fn history_search_ranks_terms_by_source_and_pages() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        // Fresh state already owns one session; make it the paraphrased
        // answer — "upstream" carries the idea without the literal terms.
        let paraphrased_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Pull the upstream editor release");
        state.sessions[0].push_message(
            MessageRole::Assistant,
            "Upstream highlights for Goddard: the new zed build ships a faster sync",
        );
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);

        // A title-only source: the terms live on the record, never in a
        // message — the excerpt stands in from the newest user prompt.
        let mut titled = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        titled.title = "zed highlights review".into();
        titled.begin_turn("unrelated chatter");
        titled.finish_active_turn(crate::model::TurnStatus::Completed);
        let titled_id = titled.id;
        state.push_session(titled);

        // A weak source matches one term only.
        let mut weak = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        weak.begin_turn("the weekly zed roundup");
        weak.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(weak);

        // A foreign record the allowlist excludes.
        let mut foreign = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        foreign.begin_turn("the zed tree in another forest");
        foreign.finish_active_turn(crate::model::TurnStatus::Completed);
        let foreign_id = foreign.id;
        state.push_session(foreign);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let search = |terms: &[&str],
                      after: Option<u64>,
                      before: Option<u64>,
                      limit: usize,
                      offset: usize,
                      ids: Option<Vec<Uuid>>| {
            reopened.history_message_search(
                terms.iter().map(|term| term.to_string()).collect(),
                after,
                before,
                limit,
                offset,
                ids,
            )()
            .unwrap()
        };

        // The paraphrased passage ranks first on distinct-term overlap,
        // and the excerpt carries the evidence — no whole transcript.
        let (matches, total) = search(&["zed", "highlights", "sync"], None, None, 10, 0, None);
        assert_eq!(total, 4);
        assert_eq!(matches[0].session_id, paraphrased_id);
        assert_eq!(
            matches
                .iter()
                .map(|matched| matched.session_id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        let paraphrased = &matches[0];
        assert!(paraphrased.excerpt.contains("Upstream highlights"));
        assert!(paraphrased.excerpt_matched);
        assert_eq!(paraphrased.source, MessageRole::Assistant);
        assert!(
            paraphrased
                .matched_terms
                .iter()
                .any(|term| term == "zed" || term == "highlights")
        );
        assert_eq!(paraphrased.matched_messages, 1);

        // The title-only source excerpts its newest user message, marked
        // so the reader knows the passage itself never matched.
        let (matches, _) = search(&["highlights", "review"], None, None, 10, 0, None);
        let titled = matches
            .iter()
            .find(|matched| matched.session_id == titled_id)
            .unwrap();
        assert!(titled.title_matched);
        assert!(!titled.excerpt_matched);
        assert_eq!(titled.matched_messages, 0);
        assert_eq!(titled.source, MessageRole::User);
        assert!(titled.excerpt.contains("unrelated chatter"));

        // The allowlist is the corpus — foreign stays out even matching.
        let (matches, total) = search(
            &["zed", "highlights"],
            None,
            None,
            10,
            0,
            Some(vec![paraphrased_id, titled_id]),
        );
        assert_eq!(total, 2);
        assert!(
            matches
                .iter()
                .all(|matched| matched.session_id != foreign_id)
        );

        // Paging walks distinct sources; the total does not shrink.
        let (first, total) = search(&[], None, None, 2, 0, None);
        let (second, _) = search(&[], None, None, 2, 2, None);
        assert_eq!(total, 4);
        assert_eq!(first.len(), 2);
        assert_eq!(second.len(), 2);
        assert_eq!(
            first
                .iter()
                .chain(second.iter())
                .map(|matched| matched.session_id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );

        // Date bounds cut the matched messages — the seeded rows are all
        // "now", so an older window empties the result.
        let now = waku_protocol::model::unix_time();
        assert!(
            search(&["zed"], None, Some(now - 60), 10, 0, None)
                .0
                .is_empty()
        );
        assert_eq!(search(&["zed"], Some(now - 60), None, 10, 0, None).1, 4);

        // A termless query lists every allowed source — the filter-only
        // search path — still one row per record.
        let (all, total) = search(&[], None, None, 10, 0, None);
        assert_eq!(total, 4);
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|matched| !matched.excerpt_matched));

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn competing_projections_replace_message_ids_without_leaving_duplicates() {
        let directory = temporary_directory();
        let first_store = store_in(&directory);
        let second_store = store_in(&directory);
        let mut first = PersistedState::fresh(PathBuf::from("/tmp/project"));
        first.sessions[0].begin_turn("Ask");
        first.sessions[0].push_message(MessageRole::Assistant, "answer");
        first.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let session_id = first.sessions[0].id;
        let mut second = first.clone();
        second.sessions[0].messages.last_mut().unwrap().id = Uuid::new_v4();

        first_store.save(&mut first).unwrap();
        second_store.save(&mut second).unwrap();
        let restored = load_hydrated(&store_in(&directory));
        assert_eq!(
            serde_json::to_value(&restored.sessions[0].messages).unwrap(),
            serde_json::to_value(&second.sessions[0].messages).unwrap()
        );

        // The first connection still caches its original message fingerprint.
        // Its next save must restore that row after the other writer removed it.
        first.mark_session_dirty(session_id);
        first_store.save(&mut first).unwrap();
        let restored = load_hydrated(&store_in(&directory));
        assert_eq!(
            serde_json::to_value(&restored.sessions[0].messages).unwrap(),
            serde_json::to_value(&first.sessions[0].messages).unwrap()
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn truncating_a_conversation_drops_the_orphaned_message_rows() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("First");
        state.sessions[0].push_message(MessageRole::User, "one");
        state.sessions[0].push_message(MessageRole::Assistant, "two");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let id = state.sessions[0].id;
        state.session_mut(id).unwrap().messages.truncate(1);
        store.save(&mut state).unwrap();

        let connection = Connection::open(directory.join("app.db")).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1, "the tail row was deleted, not left behind");
        drop(connection);

        assert_eq!(
            load_hydrated(&store_in(&directory)).sessions[0]
                .messages
                .len(),
            1
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn deleting_a_session_removes_its_messages() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Keep");
        state.sessions[0].push_message(MessageRole::User, "keep me");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let mut extra = state.new_session(state.projects[0].id, ProviderKind::Codex);
        extra.begin_turn("Remove");
        extra.push_message(MessageRole::User, "delete me");
        extra.finish_active_turn(crate::model::TurnStatus::Completed);
        let removed_id = extra.id;
        state.sessions.push(extra);
        store.save(&mut state).unwrap();

        state.sessions.retain(|session| session.id != removed_id);
        store.save(&mut state).unwrap();

        let connection = Connection::open(directory.join("app.db")).unwrap();
        let orphans: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                params![removed_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_message_edit_alone_marks_the_session_dirty() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Ask");
        state.sessions[0].push_message(MessageRole::User, "before");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();

        // Nothing outside the message list changes, so the session JSON is
        // identical; only the message row differs.
        let id = state.sessions[0].id;
        state.session_mut(id).unwrap().messages[0].content = "after".into();
        store.save(&mut state).unwrap();

        assert_eq!(
            load_hydrated(&store_in(&directory)).sessions[0].messages[0].content,
            "after"
        );
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn promoted_columns_match_the_json_payload() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].title = "Investigate the parser".into();
        state.sessions[0].auto_title = Some("Provider fallback".into());
        state.sessions[0].model = Some("gpt-5.6-luna".into());
        state.sessions[0].begin_turn("Go");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let session = state.sessions[0].clone();
        store.save(&mut state).unwrap();

        let connection = Connection::open(directory.join("app.db")).unwrap();
        let columns = connection
            .query_row(
                "SELECT title, auto_title, provider, model, status,
                        created_at, updated_at, last_reply_at
                 FROM sessions WHERE id = ?1",
                params![session.id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                    ))
                },
            )
            .unwrap();
        let (title, auto_title, provider, model, status, created, updated, last_reply) = columns;

        assert_eq!(title, "Investigate the parser");
        assert_eq!(auto_title.as_deref(), Some("Provider fallback"));
        assert_eq!(provider, tag_of(session.provider));
        assert_eq!(model.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(status, tag_of(session.status));
        assert_eq!(created as u64, session.created_at);
        assert_eq!(updated as u64, session.updated_at);
        assert_eq!(last_reply.map(|at| at as u64), session.last_reply_at);
        assert!(last_reply.is_some(), "a submitted turn sets last_reply_at");

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn last_reply_at_tracks_turn_activity_not_every_edit() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        assert!(session.last_reply_at.is_none(), "no turn yet");

        session.begin_turn("Ask");
        let submitted_at = session.last_reply_at.expect("submission recorded");
        assert_eq!(submitted_at, session.turns.last().unwrap().started_at);
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        let replied_at = session.last_reply_at.expect("reply recorded");
        assert!(replied_at >= submitted_at);

        // A later edit moves updated_at but must not look like a new reply.
        session.title = "Renamed".into();
        session.updated_at = replied_at + 500;
        assert_eq!(session.last_reply_at, Some(replied_at));

        // A second turn moves it immediately, before that turn finishes.
        session.begin_turn("Again");
        assert!(session.last_reply_at >= Some(replied_at));
        session.finish_active_turn(crate::model::TurnStatus::Failed);
        assert!(session.last_reply_at >= Some(replied_at));
    }

    #[test]
    fn resuming_an_interrupted_chat_updates_last_reply_at() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("Ask");
        session.mark_active_turn_provider_started();
        session
            .interrupt_active_turn(crate::model::TurnInterruption::You)
            .expect("the running turn is interrupted");
        session.last_reply_at = Some(1);

        let resumed_turn = session.begin_hidden_turn("Continue the current task if able.");

        assert_eq!(session.active_turn_id(), Some(resumed_turn));
        assert_eq!(
            session.last_reply_at,
            Some(session.turns.last().unwrap().started_at)
        );
        assert!(session.last_reply_at.unwrap() > 1);
    }

    #[test]
    fn last_reply_at_is_derived_for_sessions_stored_without_it() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("Ask");
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        let completed_at = session.turns.last().unwrap().completed_at.unwrap();

        // Drop the field, as a session written before it existed would be.
        session.last_reply_at = None;
        session.backfill_last_reply_at();
        assert_eq!(session.last_reply_at, Some(completed_at));

        // A session that never ran has nothing to derive.
        let mut fresh = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        fresh.backfill_last_reply_at();
        assert!(fresh.last_reply_at.is_none());

        // A running legacy turn still has submission activity to recover.
        fresh.begin_turn("Ask");
        let started_at = fresh.turns.last().unwrap().started_at;
        fresh.last_reply_at = None;
        fresh.backfill_last_reply_at();
        assert_eq!(fresh.last_reply_at, Some(started_at));
    }

    #[test]
    fn sessions_can_be_listed_without_deserializing_transcripts() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("First");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let mut second = state.new_session(state.projects[0].id, ProviderKind::Codex);
        second.title = "Newer".into();
        second.begin_turn("Second");
        second.finish_active_turn(crate::model::TurnStatus::Completed);
        second.updated_at = state.sessions[0].updated_at + 100;
        state.sessions.push(second);
        store.save(&mut state).unwrap();

        let connection = Connection::open(directory.join("app.db")).unwrap();
        let mut statement = connection
            .prepare("SELECT title FROM sessions ORDER BY updated_at DESC")
            .unwrap();
        let titles: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();

        assert_eq!(titles.first().map(String::as_str), Some("Newer"));
        assert_eq!(titles.len(), 2);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn archived_sessions_round_trip_and_leave_message_search() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("a needle prompt");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store.save(&mut state).unwrap();
        assert_eq!(
            store.session_message_search(
                "needle".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None
            )()
            .unwrap()
            .len(),
            1
        );

        let archived_at = 1_700_000_000;
        state.session_mut(session_id).unwrap().archived_at = Some(archived_at);
        store.save(&mut state).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert_eq!(restored.sessions[0].archived_at, Some(archived_at));
        assert!(
            reopened.session_message_search(
                "needle".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None
            )()
            .unwrap()
            .is_empty(),
            "archived sessions are hidden from the active transcript search"
        );
        assert_eq!(
            reopened.session_message_search(
                "needle".into(),
                50,
                SessionMessageSearchScope::Archived,
                None,
                None,
            )()
            .unwrap()
            .len(),
            1,
            "the archived scope finds the same transcript"
        );

        restored.session_mut(session_id).unwrap().archived_at = None;
        reopened.save(&mut restored).unwrap();

        let reopened = store_in(&directory);
        assert_eq!(reopened.load().unwrap().sessions[0].archived_at, None);
        assert_eq!(
            reopened.session_message_search(
                "needle".into(),
                50,
                SessionMessageSearchScope::Active,
                None,
                None
            )()
            .unwrap()
            .len(),
            1
        );
        assert!(
            reopened.session_message_search(
                "needle".into(),
                50,
                SessionMessageSearchScope::Archived,
                None,
                None,
            )()
            .unwrap()
            .is_empty(),
            "an unarchived session leaves the archived scope"
        );

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn archive_prune_strips_payloads_but_keeps_activity_skeletons() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let old_id = state.sessions[0].id;
        state.sessions[0].begin_turn("work");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions[0].transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: None,
            activities: vec![
                ActivityItem::from_reasoning(
                    ReasoningBlock {
                        content: "long chain of thought".into(),
                        started_at_ms: 0,
                        finished_at_ms: 1,
                    },
                    true,
                ),
                {
                    let mut tool = ActivityItem::new(
                        Some("tool-1".into()),
                        ActivityKind::Tool,
                        "Ran tests",
                        Some("first error line".into()),
                        true,
                    );
                    tool.arguments = Some("{\"cmd\":\"cargo test\"}".into());
                    tool.output = Some("pages of output".repeat(8192));
                    tool.output_truncated = true;
                    tool.file_changes.push(crate::model::ActivityFileChange {
                        path: "src/main.rs".into(),
                        additions: Some(3),
                        deletions: Some(1),
                        status: None,
                        diff: Some("@@ -1 +1 @@".into()),
                    });
                    tool
                },
            ],
        });
        let mut recent = state.new_session(state.projects[0].id, ProviderKind::Codex);
        let recent_id = recent.id;
        recent.begin_turn("recent");
        recent.finish_active_turn(crate::model::TurnStatus::Completed);
        recent.transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: None,
            activities: vec![
                ActivityItem::new(None, ActivityKind::Tool, "Kept output", None, true)
                    .with_output(Some("still here".into())),
            ],
        });
        state.sessions.push(recent);
        let mut active = state.new_session(state.projects[0].id, ProviderKind::Codex);
        let active_id = active.id;
        active.begin_turn("active");
        active.finish_active_turn(crate::model::TurnStatus::Completed);
        state.sessions.push(active);
        state.session_mut(old_id).unwrap().archived_at = Some(1_000_000);
        state.session_mut(recent_id).unwrap().archived_at = Some(crate::model::unix_time());
        store.save(&mut state).unwrap();

        let cutoff = crate::model::unix_time() - 7 * 24 * 60 * 60;
        assert_eq!(
            store
                .prune_archived_session_details(cutoff, 8, Uuid::nil(), &HashSet::new())
                .unwrap(),
            1
        );
        // A second sweep finds nothing eligible.
        assert_eq!(
            store
                .prune_archived_session_details(cutoff, 8, Uuid::nil(), &HashSet::new())
                .unwrap(),
            0
        );

        // The stored blob dropped the payloads and carries the marker.
        let connection = Connection::open(directory.join("app.db")).unwrap();
        let (data, tool_text_fields): (String, i64) = connection
            .query_row(
                "SELECT data, tool_text_fields FROM session_details WHERE session_id = ?1",
                params![old_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(tool_text_fields, 0);
        let payloads: i64 = connection
            .query_row(
                "SELECT count(*) FROM transcript_payloads WHERE session_id = ?1",
                [old_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(payloads, 0);
        drop(connection);
        assert!(!data.contains("pages of output"));
        assert!(!data.contains("long chain of thought"));
        assert!(data.contains("\"details_pruned\":true"));
        assert!(
            !data.contains("\"messages\""),
            "the blob stays message-free"
        );

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        let old = restored
            .sessions
            .iter_mut()
            .find(|session| session.id == old_id)
            .unwrap();
        reopened.hydrate(old).unwrap();
        assert!(old.details_pruned);
        let activities = &old.transcript_blocks[0].activities;
        assert_eq!(activities.len(), 2, "skeleton rows survive the prune");
        assert!(activities[0].reasoning.is_none());
        let tool = &activities[1];
        assert_eq!(tool.title, "Ran tests");
        assert_eq!(tool.source_id.as_deref(), Some("tool-1"));
        assert!(tool.complete);
        assert!(tool.detail.is_none());
        assert!(tool.arguments.is_none());
        assert!(tool.output.is_none());
        assert!(!tool.output_truncated);
        assert_eq!(tool.file_changes[0].path, "src/main.rs");
        assert!(tool.file_changes[0].diff.is_none());
        // The messages table is untouched by the detail prune.
        assert!(!old.messages.is_empty());

        let recent = restored
            .sessions
            .iter()
            .find(|session| session.id == recent_id)
            .unwrap();
        assert!(!recent.details_pruned);
        let active = restored
            .sessions
            .iter()
            .find(|session| session.id == active_id)
            .unwrap();
        assert!(!active.details_pruned);
        fs::remove_dir_all(directory).ok();
    }

    /// A boss chat lives in the Boss-owned project with no `planning` marker:
    /// rotation archives it while the user still reads its tool output, so the
    /// sweep leaves its payloads alone. Planning sessions in the same project
    /// and employee chats elsewhere still prune.
    #[test]
    fn archive_prune_keeps_boss_chat_payloads() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let boss_project = Uuid::new_v4();
        let archived_session = |project_id: Uuid| {
            let mut session = AgentSession::new(project_id, ProviderKind::Codex);
            session.begin_turn("work");
            session.finish_active_turn(crate::model::TurnStatus::Completed);
            session.transcript_blocks.push(TranscriptBlock {
                after_message: 1,
                turn_id: None,
                activities: vec![
                    ActivityItem::new(None, ActivityKind::Tool, "Ran command", None, true)
                        .with_output(Some("boss keeps this output".into())),
                ],
            });
            session.boss_managed = true;
            session.archived_at = Some(1_000_000);
            session
        };
        let boss_chat = archived_session(boss_project);
        let boss_chat_id = boss_chat.id;
        state.sessions.push(boss_chat);
        let mut planning = archived_session(boss_project);
        planning.planning = Some(SessionPlanning {
            plan_file: "plans/auth.md".into(),
            idea: "Auth".into(),
            label: waku_protocol::WireTranslation::new("boss.planning_label", []),
            finalized_at: Some(1_000_000),
        });
        let planning_id = planning.id;
        state.sessions.push(planning);
        let employee = archived_session(state.projects[0].id);
        let employee_id = employee.id;
        state.sessions.push(employee);
        store.save(&mut state).unwrap();

        let cutoff = crate::model::unix_time() - 7 * 24 * 60 * 60;
        assert_eq!(
            store
                .prune_archived_session_details(cutoff, 8, boss_project, &HashSet::new())
                .unwrap(),
            2,
            "the planning and employee sessions prune; the boss chat does not"
        );

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        for session in restored.sessions.iter_mut() {
            reopened.hydrate(session).unwrap();
        }
        let chat = restored
            .sessions
            .iter()
            .find(|session| session.id == boss_chat_id)
            .unwrap();
        assert!(!chat.details_pruned);
        assert_eq!(
            chat.transcript_blocks[0].activities[0].output.as_deref(),
            Some("boss keeps this output")
        );
        for id in [planning_id, employee_id] {
            assert!(
                restored
                    .sessions
                    .iter()
                    .find(|session| session.id == id)
                    .unwrap()
                    .details_pruned
            );
        }
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn reopening_does_not_rewrite_untouched_sessions() {
        let directory = temporary_directory();
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Stored");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        store_in(&directory).save(&mut state).unwrap();

        // A fresh store reloads and then saves without any edits in between.
        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        assert!(
            restored.dirty_sessions.is_empty(),
            "loading marks nothing dirty"
        );

        let connection = Connection::open(directory.join("app.db")).unwrap();
        connection
            .execute_batch("UPDATE sessions SET title = 'untouched'")
            .unwrap();
        reopened.save(&mut restored).unwrap();

        let title: String = connection
            .query_row("SELECT title FROM sessions LIMIT 1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            title, "untouched",
            "no row was rewritten after a plain load"
        );
        drop(connection);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn large_images_are_externalized_and_referenced() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let payload = vec![9u8; 64 * 1024];
        let data_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&payload)
        );
        state.sessions[0].begin_turn("Screenshot");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let id = state.sessions[0].id;
        state
            .session_mut(id)
            .unwrap()
            .transcript_blocks
            .push(TranscriptBlock {
                after_message: 0,
                turn_id: None,
                activities: vec![
                    ActivityItem::new(None, ActivityKind::Tool, "Screenshot", None, true)
                        .with_image_urls(vec![data_url]),
                ],
            });

        store.save(&mut state).unwrap();

        let restored = load_hydrated(&store_in(&directory));
        let activities = &restored.sessions[0].transcript_blocks[0].activities;
        let reference = &activities[0].image_urls[0];
        assert!(crate::blob_store::is_blob_reference(reference));
        let path = store.blobs().path_for(reference).unwrap();
        assert_eq!(fs::read(path).unwrap(), payload);

        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn legacy_signed_computer_grants_migrate_to_bundle_ids() {
        let legacy = serde_json::json!({
            "bundleId": "net.imput.helium",
            "teamId": "S4Q33XPHB4",
            "appName": "Helium"
        });
        let grant: ComputerAppGrant = serde_json::from_value(legacy).unwrap();
        assert_eq!(grant.key(), "net.imput.helium");

        let mut grants = vec![
            grant,
            ComputerAppGrant {
                bundle_id: "net.imput.helium".into(),
                app_name: "Helium Preview".into(),
                verified: false,
            },
            ComputerAppGrant {
                bundle_id: String::new(),
                app_name: "Missing identity".into(),
                verified: false,
            },
        ];
        normalize_computer_app_grants(&mut grants);
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].app_name, "Helium");

        let saved = serde_json::to_value(&grants[0]).unwrap();
        assert_eq!(
            saved.get("bundleId").and_then(|value| value.as_str()),
            Some("net.imput.helium")
        );
        assert!(saved.get("teamId").is_none());
    }

    #[test]
    fn blank_sessions_stay_runtime_only() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));

        store.save(&mut state).unwrap();
        let restored = store_in(&directory).load().unwrap();

        assert!(restored.sessions.is_empty());
        assert!(restored.selected_session.is_none());
        assert_eq!(restored.selected_project, state.selected_project);
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn quitting_on_a_draft_relaunches_to_the_new_session_page() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let started_id = state.sessions[0].id;
        state.sessions[0].begin_turn("Persist this session");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let draft = state.new_session(state.projects[0].id, ProviderKind::Codex);
        state.selected_session = Some(draft.id);
        state.sessions.push(draft);

        store.save(&mut state).unwrap();
        let restored = store_in(&directory).load().unwrap();

        // Only the started session earned a row, and the draft selection was
        // stored as no selection so launch recreates the new-session page.
        assert_eq!(restored.sessions.len(), 1);
        assert_eq!(restored.sessions[0].id, started_id);
        assert_eq!(restored.selected_session, None);

        let relaunched = store_in(&directory).load_or_fresh(PathBuf::from("/tmp/project"));
        let selected = relaunched.selected_session.expect("draft selected");
        assert_ne!(selected, started_id);
        let session = relaunched
            .sessions
            .iter()
            .find(|session| session.id == selected)
            .expect("draft exists");
        assert!(!session.has_started());
        assert_eq!(session.project_id, relaunched.selected_project.unwrap());
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn deleted_sessions_lose_their_row() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.sessions[0].begin_turn("Keep");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let mut extra = state.new_session(state.projects[0].id, ProviderKind::Codex);
        extra.begin_turn("Remove");
        extra.finish_active_turn(crate::model::TurnStatus::Completed);
        let removed_id = extra.id;
        state.sessions.push(extra);
        store.save(&mut state).unwrap();

        state.sessions.retain(|session| session.id != removed_id);
        store.save(&mut state).unwrap();

        let restored = store_in(&directory).load().unwrap();
        assert_eq!(restored.sessions.len(), 1);
        assert!(restored.sessions.iter().all(|s| s.id != removed_id));
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn sessions_without_transcript_blocks_remain_compatible() {
        let session = AgentSession::new(Uuid::new_v4(), ProviderKind::Grok);
        let mut value = serde_json::to_value(session).unwrap();
        value.as_object_mut().unwrap().remove("transcript_blocks");

        let restored = serde_json::from_value::<AgentSession>(value).unwrap();
        assert!(restored.transcript_blocks.is_empty());
    }

    #[test]
    fn selected_model_and_traits_are_used_for_new_sessions() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.last_provider = ProviderKind::Grok;
        state.last_model = Some("grok-code-fast-1".into());
        state.last_reasoning_effort = Some("high".into());
        state.last_service_tier = Some("fast".into());

        let remembered = state.new_session(state.projects[0].id, ProviderKind::Grok);
        let other_provider = state.new_session(state.projects[0].id, ProviderKind::Codex);

        assert_eq!(remembered.model.as_deref(), Some("grok-code-fast-1"));
        assert_eq!(remembered.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(remembered.service_tier.as_deref(), Some("fast"));
        assert!(other_provider.model.is_none());
        assert!(other_provider.reasoning_effort.is_none());
        assert!(other_provider.service_tier.is_none());
    }

    #[test]
    fn model_traits_are_remembered_by_provider_and_model() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.remember_model_traits(
            ProviderKind::Codex,
            "gpt-5.6-sol",
            Some("max".into()),
            Some("fast".into()),
            None,
        );

        assert_eq!(
            state.model_traits_for(ProviderKind::Claude, "claude-opus-5"),
            (None, None, None),
            "a different provider starts from its own defaults"
        );
        assert_eq!(
            state.model_traits_for(ProviderKind::Codex, "gpt-5.6-terra"),
            (None, None, None),
            "a different model starts from its own defaults"
        );
        assert_eq!(
            state.model_traits_for(ProviderKind::Codex, "gpt-5.6-sol"),
            (Some("max".into()), Some("fast".into()), None),
            "switching back restores both explicit choices"
        );
    }

    #[test]
    fn missing_remembered_selection_is_backfilled_from_selected_session() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let id = state.sessions[0].id;
        state.sessions[0].begin_turn("Started");
        state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
        let session = state.session_mut(id).unwrap();
        session.model = Some("gpt-5.6-luna".into());
        session.reasoning_effort = Some("xhigh".into());
        session.service_tier = Some("fast".into());
        store.save(&mut state).unwrap();

        // Drop the remembered selection from app state, as a file written
        // before those fields existed would have.
        let app_state_path = directory.join("state.json");
        let mut app_state: serde_json::Value =
            serde_json::from_slice(&fs::read(&app_state_path).unwrap()).unwrap();
        for key in ["last_model", "last_reasoning_effort", "last_service_tier"] {
            app_state.as_object_mut().unwrap().remove(key);
        }
        fs::write(&app_state_path, serde_json::to_vec(&app_state).unwrap()).unwrap();

        let reopened = store_in(&directory);
        let mut restored = reopened.load().unwrap();
        reopened.hydrate(&mut restored.sessions[0]).unwrap();
        restored.backfill_remembered_selection();

        assert_eq!(restored.last_model.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(restored.last_reasoning_effort.as_deref(), Some("xhigh"));
        assert_eq!(restored.last_service_tier.as_deref(), Some("fast"));
        fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn app_bundle_root_directory_starts_with_onboarding() {
        let directory = temporary_directory();
        let state = store_in(&directory).load_or_fresh(PathBuf::from("/"));
        assert!(state.projects.is_empty());
        assert!(state.selected_session.is_none());
        fs::remove_dir_all(directory).ok();
    }
}
