//! Desktop-owned preferences and RPC proxies for daemon-owned task state.

#[cfg(test)]
#[path = "persistence/startup_tests.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "persistence/remote_tests.rs"]
mod remote_tests;

mod app_writer;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

use app_writer::{AppFileSnapshot, AppFileWriter};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A local read or unread action waiting for the owning daemon.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingTaskCompletionRead {
    pub turn_id: Uuid,
    pub read: bool,
}

use crate::daemons::{DaemonKey, DaemonMap};
use crate::{
    Command, DaemonExposureSettings, DaemonSettings, DaemonSupervisor, ResponsePayload,
    SessionDetailTail,
};
use waku_protocol::MAX_WIRE_MESSAGE_BYTES;
use waku_protocol::computer_use::ComputerAppGrant;
use waku_protocol::i18n::AppLanguage;
use waku_protocol::identity::DATA_DIRECTORY_NAME;
use waku_protocol::model::{
    AgentSession, FavoriteModel, Project, ProviderKind, ProviderResumeCursor,
    ProviderSessionCatalogStatus, ProviderSessionHistory, ProviderSessionSummary, RuntimeMode,
    SessionEnvironment, SessionWorkspace, detail_prefix_signature,
};
use waku_protocol::theme::ThemeSettings;

pub use waku_protocol::custom_commands::{CustomCommand, CustomCommandIcon};
pub use waku_protocol::persistence::{
    ComposerDraft, ComposerDraftAnnotation, ComposerDraftAnnotationSpan, ComposerDraftAttachment,
    ComposerDraftChange, ComposerDraftFileAnnotation, ComposerDraftInlineAtom,
    ComposerDraftInlineAtomKind, ComposerDraftKey, ComposerDraftTarget, ComposerDrafts,
    SessionMessageMatch, SessionMessageSearchQuery, SessionMessageSearchScope,
    parse_session_message_search, resolve_named_search_project, session_message_match_ranges,
};

/// A globally ranked snapshot as independent transcript-search requests reply.
#[derive(Clone, Debug)]
pub struct SessionMessageSearchProgress {
    pub matches: Vec<SessionMessageMatch>,
    pub pending: usize,
    pub failed: usize,
    pub total: usize,
}

const STATE_VERSION: u32 = 5;
const APP_STATE_VERSION: u32 = 1;

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 252.0;
pub const DEFAULT_RIGHT_PANEL_WIDTH: f32 = 460.0;
/// The Git panel remembers its own width separately; its default matches
/// the shared slot's.
pub const DEFAULT_GIT_PANEL_WIDTH: f32 = DEFAULT_RIGHT_PANEL_WIDTH;
pub const DEFAULT_GIT_PANEL_TOP_HEIGHT: f32 = 280.0;

/// How the desktop groups task history in the sidebar.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarGrouping {
    Project,
    #[default]
    #[serde(alias = "updated")]
    Date,
}

/// Which timestamp orders task history inside the sidebar's current grouping,
/// always most recent first.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarOrdering {
    /// The task's last agent reply, falling back to its creation.
    #[default]
    #[serde(alias = "newest")]
    LastUpdated,
    /// The task's creation.
    #[serde(alias = "oldest")]
    LastCreated,
}

/// How project groups are ordered when task history is grouped by project.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarProjectOrdering {
    /// Projects follow the task ordering selected in sidebar options; starred projects stay first.
    #[default]
    Recent,
    /// The order chosen by the user in the sidebar.
    Manual,
}

/// One entry in the sidebar's manual project-group order. Project UUIDs keep
/// their original serialized form; Chats uses a reserved string entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SidebarProjectOrderEntry {
    Project(Uuid),
    Chats,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SidebarProjectOrderEntryRepr {
    Project(Uuid),
    Chats(SidebarProjectOrderMarker),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum SidebarProjectOrderMarker {
    Chats,
}

impl Serialize for SidebarProjectOrderEntry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Project(project_id) => project_id.serialize(serializer),
            Self::Chats => SidebarProjectOrderMarker::Chats.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SidebarProjectOrderEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        match SidebarProjectOrderEntryRepr::deserialize(deserializer)? {
            SidebarProjectOrderEntryRepr::Project(project_id) => Ok(Self::Project(project_id)),
            SidebarProjectOrderEntryRepr::Chats(_) => Ok(Self::Chats),
        }
    }
}

/// The color the sidebar's draft preview line wears.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarDraftPreviewColor {
    /// The same tertiary ink as the row's detail line — a draft reads as
    /// metadata, not an alert.
    #[default]
    Subtle,
    /// The theme's accent.
    Accent,
    /// The theme's alert color — the treatment the preview shipped with.
    Loud,
}

impl SidebarDraftPreviewColor {
    pub const ALL: [Self; 3] = [Self::Subtle, Self::Accent, Self::Loud];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Subtle => "settings.sidebar_draft_preview_color_subtle",
            Self::Accent => "settings.sidebar_draft_preview_color_accent",
            Self::Loud => "settings.sidebar_draft_preview_color_loud",
        }
    }
}

/// The key that opens links and file paths in the integrated terminal.
/// Only one key owns the gesture at a time — the other keeps its
/// plain-click meaning, so the pick is a partition rather than an extra
/// binding.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalLinkModifier {
    /// ⌘ on macOS, Ctrl on Linux and Windows.
    #[default]
    #[serde(alias = "cmd", alias = "ctrl")]
    CmdOrCtrl,
    /// ⌥ on macOS, Alt on Linux and Windows.
    Alt,
}

impl TerminalLinkModifier {
    /// Every pick in dropdown order.
    pub const ALL: [Self; 2] = [Self::CmdOrCtrl, Self::Alt];
}

/// Which workspace a fresh task draft opens with.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultWorkspace {
    /// The mode last chosen for the project — Local when no choice was
    /// ever made there.
    #[default]
    LastUsed,
    /// The project's own checkout, whatever mode was last chosen there.
    Local,
    /// A new worktree forked from the base branch last picked for the
    /// project — the repository's default branch when none was.
    NewWorktree,
}

impl DefaultWorkspace {
    pub const ALL: [Self; 3] = [Self::LastUsed, Self::Local, Self::NewWorktree];

    /// Local and New worktree are the picker's own row names, so they share
    /// its keys; only Last used is settings-specific.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::LastUsed => "settings.default_workspace_last_used",
            Self::Local => "workspace.local",
            Self::NewWorktree => "workspace.new_worktree",
        }
    }
}

/// How the model picker's Auto route behaves — the Jev eval backend picks
/// the provider/model a routed task starts on.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoModelRouting {
    /// Auto sits in the model picker as an opt-in row.
    #[default]
    ShowInModelPicker,
    /// Every fresh draft starts on Auto, whatever was used last.
    DefaultModel,
    /// Auto is hidden and routing never runs.
    Disabled,
}

impl AutoModelRouting {
    pub const ALL: [Self; 3] = [Self::ShowInModelPicker, Self::DefaultModel, Self::Disabled];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::ShowInModelPicker => "jev.auto_routing_picker",
            Self::DefaultModel => "jev.auto_routing_default",
            Self::Disabled => "jev.auto_routing_disabled",
        }
    }
}

/// Which appcast the updater checks: released builds from GitHub Releases, or
/// builds published by a dev worktree serving `dev.goddardai.org`
/// (`bun run dev --serve`). macOS only — the Windows and Linux updaters keep
/// their own fixed feeds.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Dev,
}

impl UpdateChannel {
    pub const ALL: [Self; 2] = [Self::Stable, Self::Dev];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Stable => "settings.update_channel_stable",
            Self::Dev => "settings.update_channel_dev",
        }
    }
}

/// Which engine transcribes VoicePad audio — the streaming Vercel AI
/// Gateway session (the existing behavior and the default) or the
/// daemon-owned on-device Whistle model, which works in bounded clips and
/// reports no interim text.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTranscriptionBackend {
    #[default]
    AiGateway,
    Whistle,
}

impl VoiceTranscriptionBackend {
    pub const ALL: [Self; 2] = [Self::AiGateway, Self::Whistle];

    /// Engine names are product names and stay untranslated.
    pub fn label(self) -> &'static str {
        match self {
            Self::AiGateway => "AI Gateway",
            Self::Whistle => "Whistle",
        }
    }
}

/// One of the bundled sounds the desktop can play when a task the user is
/// not looking at finishes its turn. `Crystal` is reserved for starred
/// projects' completions — it plays in place of the configured sound and is
/// not a picker choice.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionSound {
    Bleep,
    #[default]
    Gentle,
    Bubble,
    Chime,
    Retro,
    Crystal,
}

impl CompletionSound {
    pub const ALL: [Self; 5] = [
        Self::Bleep,
        Self::Gentle,
        Self::Bubble,
        Self::Chime,
        Self::Retro,
    ];

    /// Sound names are product names and stay untranslated.
    pub fn label(self) -> &'static str {
        match self {
            Self::Bleep => "Bleep",
            Self::Gentle => "Gentle",
            Self::Bubble => "Bubble",
            Self::Chime => "Chime",
            Self::Retro => "Retro",
            Self::Crystal => "Crystal",
        }
    }
}

/// The summary models offered by the voice briefing selector. The string in
/// app settings remains the source of truth so custom gateway model IDs keep
/// working across releases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceBriefingSummaryModel {
    Gemini38Flash,
    Gemini37Flash,
    Gemini35FlashLite,
    Gemini31FlashLite,
    Gemini3Flash,
    Gemini25FlashLite,
    Custom,
}

impl VoiceBriefingSummaryModel {
    pub const ALL: [Self; 7] = [
        Self::Gemini38Flash,
        Self::Gemini37Flash,
        Self::Gemini35FlashLite,
        Self::Gemini31FlashLite,
        Self::Gemini3Flash,
        Self::Gemini25FlashLite,
        Self::Custom,
    ];

    pub fn from_model_id(model: &str) -> Self {
        match model {
            "google/gemini-3.8-flash" => Self::Gemini38Flash,
            "google/gemini-3.7-flash" => Self::Gemini37Flash,
            "google/gemini-3.5-flash-lite" => Self::Gemini35FlashLite,
            "google/gemini-3.1-flash-lite" => Self::Gemini31FlashLite,
            "google/gemini-3-flash" => Self::Gemini3Flash,
            "google/gemini-2.5-flash-lite" => Self::Gemini25FlashLite,
            _ => Self::Custom,
        }
    }

    pub fn model_id(self) -> Option<&'static str> {
        match self {
            Self::Gemini38Flash => Some("google/gemini-3.8-flash"),
            Self::Gemini37Flash => Some("google/gemini-3.7-flash"),
            Self::Gemini35FlashLite => Some("google/gemini-3.5-flash-lite"),
            Self::Gemini31FlashLite => Some("google/gemini-3.1-flash-lite"),
            Self::Gemini3Flash => Some("google/gemini-3-flash"),
            Self::Gemini25FlashLite => Some("google/gemini-2.5-flash-lite"),
            Self::Custom => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gemini38Flash => "Gemini 3.8 Flash",
            Self::Gemini37Flash => "Gemini 3.7 Flash",
            Self::Gemini35FlashLite => "Gemini 3.5 Flash-Lite",
            Self::Gemini31FlashLite => "Gemini 3.1 Flash-Lite",
            Self::Gemini3Flash => "Gemini 3 Flash",
            Self::Gemini25FlashLite => "Gemini 2.5 Flash-Lite",
            Self::Custom => "Custom model",
        }
    }

    pub fn is_custom(self) -> bool {
        matches!(self, Self::Custom)
    }
}

/// The speech models offered by the voice briefing selector. The custom
/// entry keeps arbitrary gateway speech model IDs available across releases.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceBriefingTtsModel {
    #[default]
    Flash,
    FlashLite,
    OpenAi,
    OpenAiHd,
    Grok,
    FishAudio,
    FishAudioS1,
    FishAudioS2Pro,
    FishAudioS21ProFree,
    /// On-device English speech.
    #[serde(alias = "piper")]
    Phonon,
    Custom,
}

impl VoiceBriefingTtsModel {
    pub const ALL: [Self; 11] = [
        Self::Flash,
        Self::FlashLite,
        Self::OpenAi,
        Self::OpenAiHd,
        Self::Grok,
        Self::FishAudio,
        Self::FishAudioS1,
        Self::FishAudioS2Pro,
        Self::FishAudioS21ProFree,
        Self::Phonon,
        Self::Custom,
    ];

    /// The gateway slug carried in the speech endpoint's `ai-model-id`
    /// header.
    pub fn model_id(self) -> Option<&'static str> {
        match self {
            Self::Flash => Some("google/gemini-3.8-flash-tts"),
            Self::FlashLite => Some("google/gemini-3.8-flash-lite-tts"),
            Self::OpenAi => Some("openai/tts-1"),
            Self::OpenAiHd => Some("openai/tts-1-hd"),
            Self::Grok => Some("spacexai/grok-tts"),
            Self::FishAudio => Some("fish-audio/s2.1-pro"),
            Self::FishAudioS1 => Some("fish-audio/s1"),
            Self::FishAudioS2Pro => Some("fish-audio/s2-pro"),
            Self::FishAudioS21ProFree => Some("fish-audio/s2.1-pro-free"),
            Self::Phonon | Self::Custom => None,
        }
    }

    /// The provider's slug for this model — `None` where the provider does
    /// not serve it, so a provider switch drops those rows from the picker.
    /// OpenRouter's catalog shares the `google/*-tts` and `fish-audio/*`
    /// slugs but spells Grok differently and carries no `openai/tts-*`.
    pub fn model_id_for(
        self,
        provider: waku_protocol::inference::InferenceProvider,
    ) -> Option<&'static str> {
        use waku_protocol::inference::InferenceProvider;
        match provider {
            InferenceProvider::VercelGateway => self.model_id(),
            InferenceProvider::OpenRouter => match self {
                Self::OpenAi | Self::OpenAiHd => None,
                Self::Grok => Some("x-ai/grok-voice-tts-1.0"),
                Self::FishAudioS21ProFree => Some("fish-audio/s2.1-pro-free:free"),
                _ => self.model_id(),
            },
            _ => None,
        }
    }

    /// The selector rows for one provider — everything it serves, plus the
    /// local and custom entries, which carry no provider slug.
    pub fn for_provider(
        provider: waku_protocol::inference::InferenceProvider,
    ) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |model| {
            model.is_custom() || model.is_local() || model.model_id_for(provider).is_some()
        })
    }

    /// Model names are product names and stay untranslated.
    pub fn label(self) -> &'static str {
        match self {
            Self::Flash => "Gemini 3.8 Flash TTS",
            Self::FlashLite => "Gemini 3.8 Flash-Lite TTS",
            Self::OpenAi => "OpenAI TTS-1",
            Self::OpenAiHd => "OpenAI TTS-1 HD",
            Self::Grok => "Grok TTS",
            Self::FishAudio => "Fish Audio S2.1 Pro",
            Self::FishAudioS1 => "Fish Audio S1",
            Self::FishAudioS2Pro => "Fish Audio S2 Pro",
            Self::FishAudioS21ProFree => "Fish Audio S2.1 Pro Free",
            Self::Phonon => "Phonon (local)",
            Self::Custom => "Custom model",
        }
    }

    pub fn is_custom(self) -> bool {
        matches!(self, Self::Custom)
    }

    pub fn is_local(self) -> bool {
        matches!(self, Self::Phonon)
    }
}

/// A daily quiet interval in local wall-clock minutes. Equal endpoints disable
/// the interval; start > end wraps across midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceBriefingSleepWindow {
    pub start_minute: u16,
    pub end_minute: u16,
}

impl Default for VoiceBriefingSleepWindow {
    fn default() -> Self {
        Self {
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        }
    }
}

impl VoiceBriefingSleepWindow {
    pub fn contains(self, minute: u16) -> bool {
        let start = self.start_minute.min(1440);
        let end = self.end_minute.min(1440);
        if start < end {
            (start..end).contains(&minute)
        } else if start > end {
            minute >= start || minute < end
        } else {
            false
        }
    }
}

fn default_notification_enabled() -> bool {
    true
}

fn default_composer_paste_submit_word() -> String {
    "bo".to_owned()
}

fn default_dictation_enabled() -> bool {
    true
}

/// The briefing writer's default gateway model — a cheap, fast tier fits a
/// ~45-second summary; the settings field accepts any chat slug.
pub fn default_voice_briefing_summary_model() -> String {
    "google/gemini-3-flash".to_owned()
}

fn default_voice_briefing_eager() -> bool {
    true
}

/// Briefings default to the Vercel AI Gateway — the provider the feature
/// shipped on.
fn default_voice_briefing_provider() -> waku_protocol::inference::InferenceProvider {
    waku_protocol::inference::InferenceProvider::VercelGateway
}

fn default_sidebar_visibility() -> bool {
    true
}

/// The launch fold set — `Waku` seeds the same two groups at construction.
/// Used only when the field is absent entirely: a saved `[]` is a user who
/// expanded everything, not a fresh install, so it must not re-fold.
fn default_sidebar_collapsed_groups() -> Vec<PersistedSidebarGroup> {
    vec![
        PersistedSidebarGroup::Terminals,
        PersistedSidebarGroup::Dormant,
        PersistedSidebarGroup::Errands,
    ]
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

fn default_employee_chat_search_days() -> u32 {
    waku_protocol::settings::DEFAULT_EMPLOYEE_CHAT_SEARCH_DAYS
}

/// Graduated features default on — their real gate is a configured eval
/// backend, not a flag.
fn default_enabled() -> bool {
    true
}

/// Guided reading's fixation level: how much of each word is emphasized.
/// 1–5, defaulting to 3.
fn default_guided_reading_fixation() -> u8 {
    3
}

/// Guided reading's saccade distance — the letters the eye jumps between
/// emphasized words. 10–50 in steps of ten; 10 anchors nearly every word.
fn default_guided_reading_saccade() -> u8 {
    10
}

/// Opacity percent applied to guided reading's unemphasized text. 100 keeps
/// full contrast; lower values fade trailing letters.
fn default_guided_reading_opacity() -> u8 {
    100
}

fn default_speed_reader_wpm() -> u32 {
    300
}

fn default_ui_font_size() -> f32 {
    DEFAULT_UI_FONT_SIZE
}

fn default_code_font_size() -> f32 {
    DEFAULT_CODE_FONT_SIZE
}

fn default_recent_transcript_limit() -> usize {
    3
}

fn default_render_math() -> bool {
    true
}

fn default_auto_fetch_remotes() -> bool {
    true
}

/// Sidebar transparency rides on macOS Sidebar vibrancy — a real backdrop
/// blur. It's opt-in everywhere: off by default even where blur exists.
fn default_sidebar_transparency() -> bool {
    false
}

fn default_sidebar_transparency_amount() -> f32 {
    DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT
}

fn default_border_intensity() -> f32 {
    DEFAULT_BORDER_INTENSITY
}

fn default_sidebar_shortcut_tags() -> bool {
    true
}

fn default_local_workspace_accent() -> bool {
    true
}

fn default_sidebar_day_start_hour() -> u32 {
    DEFAULT_SIDEBAR_DAY_START_HOUR
}

fn default_dormant_after_days() -> Option<u32> {
    Some(DEFAULT_DORMANT_AFTER_DAYS)
}

fn default_terminal_open_links_in_mouse_mode() -> bool {
    true
}

fn default_terminal_copy_on_select() -> bool {
    true
}

fn default_analytics_enabled() -> bool {
    true
}

fn default_agent_settings_enabled() -> bool {
    true
}

fn default_qa_branch() -> String {
    waku_protocol::settings::DEFAULT_QA_BRANCH.to_owned()
}

fn default_provider() -> ProviderKind {
    ProviderKind::Codex
}

/// The remembered environment pick, resolved. State written before
/// `SessionEnvironment` existed carries only the `last_sandboxed` bool.
fn resolve_last_environment(
    environment: SessionEnvironment,
    legacy_sandboxed: bool,
) -> SessionEnvironment {
    if environment == SessionEnvironment::Local && legacy_sandboxed {
        SessionEnvironment::Sandbox
    } else {
        environment
    }
}

fn default_completion_sound_volume() -> f32 {
    DEFAULT_COMPLETION_SOUND_VOLUME
}

fn default_prefer_starred_when_nothing_unread() -> bool {
    true
}

fn default_starred_completion_sound() -> bool {
    true
}

fn default_sidebar_width() -> f32 {
    DEFAULT_SIDEBAR_WIDTH
}

fn default_right_panel_width() -> f32 {
    DEFAULT_RIGHT_PANEL_WIDTH
}

fn default_git_panel_width() -> f32 {
    DEFAULT_GIT_PANEL_WIDTH
}

fn default_git_panel_top_height() -> f32 {
    DEFAULT_GIT_PANEL_TOP_HEIGHT
}

/// A daemon reachable over the network, shown in the same window as the
/// local catalog. The record id is the stable identity the merged catalog
/// claims rows against, so renames and re-pointed addresses never orphan
/// projects. `token` is a bearer secret; it lives in app.json beside the
/// local daemon's `daemon_exposure` token, which the file's 0600 write mode
/// already covers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RemoteHost {
    pub id: Uuid,
    pub name: String,
    /// A WebSocket URL or `host:port` for a daemon reachable directly. Sits
    /// empty on SSH hosts — their forwarded endpoint is ephemeral.
    pub address: String,
    /// The daemon's bearer token. Empty on SSH hosts: the token lives on the
    /// remote in `~/.waku/daemon-token` and is read during provisioning.
    pub token: String,
    /// A `user@host` destination (or `~/.ssh/config` Host alias). When set,
    /// the connection runs over the platform `ssh` binary instead of a
    /// direct WebSocket and `address`/`token` are unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_destination: Option<String>,
}

/// One daemon's catalog contribution: its project list plus the list-only
/// session projection carried by `LoadTaskState`. Cached per remote host so
/// an unreachable daemon's rows still render, marked offline.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct TaskCatalog {
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub sessions: Vec<AgentSession>,
}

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

/// A project script recently run from the command palette, newest first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RecentProjectScript {
    pub project_id: Uuid,
    pub key: String,
}

/// How many selections the picker keeps in its recent section.
const RECENT_MODEL_USES_LIMIT: usize = 32;

/// The remembered (effort, tier, window) triple for a provider/model, from a
/// snapshot — the same lookup [`PersistedState::model_traits_for`] performs,
/// usable where the whole state is not at hand.
pub fn remembered_model_traits_for(
    traits: &[RememberedModelTraits],
    provider: ProviderKind,
    model: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    traits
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

/// Remote composer-draft proxy. Draft bytes and attachments remain owned by
/// the daemon even though the desktop keeps an in-memory editing snapshot.
/// With several daemons connected, each draft routes to the daemon that owns
/// its session or project; the snapshot is kept per daemon so diffs never
/// cross hosts.
#[derive(Clone)]
pub struct ComposerDraftStore {
    daemons: DaemonMap,
    save_state: Arc<Mutex<ComposerDraftSaveState>>,
}

#[derive(Default)]
struct ComposerDraftSaveState {
    snapshots: HashMap<DaemonKey, ComposerDrafts>,
    latest_generation: u64,
}

impl ComposerDraftStore {
    pub fn remote(daemons: DaemonMap) -> Self {
        Self {
            daemons,
            save_state: Arc::new(Mutex::new(ComposerDraftSaveState::default())),
        }
    }

    /// The subset of `drafts` whose targets `key` owns.
    fn drafts_for(&self, key: DaemonKey, drafts: &ComposerDrafts) -> ComposerDrafts {
        ComposerDrafts {
            sessions: drafts
                .sessions
                .iter()
                .filter(|(id, _)| self.daemons.session_owner(**id) == key)
                .map(|(id, draft)| (*id, draft.clone()))
                .collect(),
            new_sessions: drafts
                .new_sessions
                .iter()
                .filter(|(id, _)| self.daemons.project_owner(**id) == key)
                .map(|(id, draft)| (*id, draft.clone()))
                .collect(),
            // Deliverable preview pages mount only on the local daemon, so
            // deliverable drafts always route local.
            deliverables: if key == DaemonKey::Local {
                drafts.deliverables.clone()
            } else {
                HashMap::new()
            },
        }
    }

    pub fn load(&self) -> io::Result<ComposerDrafts> {
        let mut merged = ComposerDrafts::default();
        let mut loaded = HashMap::new();
        let mut first_error = None;
        for (key, daemon) in self.daemons.connected() {
            // A daemon with the experiment off owns no drafts; asking it
            // only earns the gate's rejection.
            if !daemon.settings().composer_drafts_experiment_enabled {
                continue;
            }
            match daemon
                .client()
                .request(Uuid::nil(), Uuid::nil(), Command::LoadComposerDrafts)
                .map_err(to_io_error)
            {
                Ok(ResponsePayload::ComposerDrafts { drafts }) => {
                    merged
                        .sessions
                        .extend(drafts.sessions.iter().map(|(k, v)| (*k, v.clone())));
                    merged
                        .new_sessions
                        .extend(drafts.new_sessions.iter().map(|(k, v)| (*k, v.clone())));
                    merged
                        .deliverables
                        .extend(drafts.deliverables.iter().map(|(k, v)| (*k, v.clone())));
                    loaded.insert(key, drafts);
                }
                Ok(_) => {
                    return Err(io::Error::other(
                        "Goddard daemon returned an invalid composer-drafts response",
                    ));
                }
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        self.save_state.lock().snapshots = loaded;
        match first_error {
            // A daemon that is still connecting contributes nothing yet; its
            // drafts diff in on the first save after its snapshot arrives.
            Some(error)
                if merged.sessions.is_empty()
                    && merged.new_sessions.is_empty()
                    && merged.deliverables.is_empty() =>
            {
                Err(error)
            }
            _ => Ok(merged),
        }
    }

    pub fn save(&self, drafts: ComposerDrafts, generation: u64) -> io::Result<()> {
        // Serialize this client's detached background saves and compare only
        // against its last local snapshot. A second client may add or remove
        // other keys without those changes being interpreted as ours.
        let mut state = self.save_state.lock();
        if generation < state.latest_generation {
            return Ok(());
        }
        let mut first_error = None;
        for (key, daemon) in self.daemons.connected() {
            // Same gate as `load`: skip rather than collect a rejection on
            // every debounced save. The stale snapshot stays so accumulated
            // drafts still diff out if the flag flips back on.
            if !daemon.settings().composer_drafts_experiment_enabled {
                continue;
            }
            let owned = self.drafts_for(key, &drafts);
            let previous = state.snapshots.get(&key).cloned().unwrap_or_default();
            let changes = composer_draft_changes(&previous, &owned);
            if changes.is_empty() {
                state.snapshots.insert(key, owned);
                continue;
            }
            match daemon
                .client()
                .request(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::ApplyComposerDraftChanges { changes },
                )
                .map_err(to_io_error)
            {
                Ok(ResponsePayload::Ack) => {
                    state.snapshots.insert(key, owned);
                }
                Ok(_) => {
                    return Err(io::Error::other(
                        "Goddard daemon returned an invalid composer-drafts save response",
                    ));
                }
                // Keep this daemon's previous snapshot so its missed changes
                // diff out again on the next save.
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        state.latest_generation = generation;
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn composer_draft_changes(
    previous: &ComposerDrafts,
    next: &ComposerDrafts,
) -> Vec<ComposerDraftChange> {
    let mut changes = Vec::new();
    collect_composer_draft_changes(
        &previous.new_sessions,
        &next.new_sessions,
        |project_id| ComposerDraftTarget::NewSession { project_id },
        &mut changes,
    );
    collect_composer_draft_changes(
        &previous.sessions,
        &next.sessions,
        |session_id| ComposerDraftTarget::Session { session_id },
        &mut changes,
    );
    collect_composer_draft_changes(
        &previous.deliverables,
        &next.deliverables,
        |deliverable_id| ComposerDraftTarget::Deliverable { deliverable_id },
        &mut changes,
    );
    changes
}

fn collect_composer_draft_changes(
    previous: &HashMap<Uuid, ComposerDraft>,
    next: &HashMap<Uuid, ComposerDraft>,
    target: impl Fn(Uuid) -> ComposerDraftTarget,
    changes: &mut Vec<ComposerDraftChange>,
) {
    for (id, draft) in next {
        if previous.get(id) != Some(draft) {
            changes.push(ComposerDraftChange {
                target: target(*id),
                draft: Some(draft.clone()),
            });
        }
    }
    for id in previous.keys() {
        if !next.contains_key(id) {
            changes.push(ComposerDraftChange {
                target: target(*id),
                draft: None,
            });
        }
    }
}

/// A draft parked from a composer or recovered after an offline send, listed on the
/// Drafts page until it is used or deleted. Unlike the automatic
/// per-composer draft — which belongs to a session's slot and silently
/// reappears there — a saved draft is named user data with its own
/// lifetime, so it is app-local like the rest of `AppState`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedDraft {
    pub id: Uuid,
    /// The composer slot the text was written in: a started task, or a
    /// project's new-task draft.
    pub target: ComposerDraftTarget,
    /// The owning task's project — the card's context label and the
    /// fallback landing spot when `target`'s task no longer exists.
    pub project_id: Uuid,
    pub draft: ComposerDraft,
    pub created_at: u64,
    /// Hidden drafts leave the default list and the composer's count badge;
    /// the page's Hidden view is the only way back to them.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub hidden: bool,
}

/// Last observed main-window frame in logical pixels. GPUI window bounds are
/// relative to the display the window sits on, so the frame only means
/// something together with `display` — the stable display UUID (Zed persists
/// the same pair; display *ids* renumber across reboots and replugs). While
/// the window is maximized or fullscreen these bounds keep the floating frame
/// the window returns to, not the screen-filling one.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct PersistedWindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Uuid>,
}

/// A spot in the main column's back/forward history that survives relaunch.
/// Terminals never appear: their PTYs die with the process, so a stored
/// entry could only point at a dead surface.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedNavigationLocation {
    Task(Uuid),
    ProjectsPage(Uuid),
    DraftsPage,
    AutomationsPage,
    Inbox,
}

/// A collapsible sidebar section the user folded — mirrors
/// `app::sidebar::SidebarGroup`. `Date` carries `SessionDateGroup::index()`:
/// the bucket, not its contents, so "This week" still means this week after
/// days away.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedSidebarGroup {
    Landed,
    Pinned,
    Terminals,
    Dormant,
    Errands,
    Outcomes,
    Employees,
    Waiting,
    Planning,
    Date(usize),
    Project(Uuid),
    Projectless,
    /// State files predate the rename — the stored token stays `bundles`.
    #[serde(rename = "bundles")]
    Deliverables,
    Rushed,
}

/// A virtualized list's logical scroll position — row index plus the pixel
/// offset inside that row. Mirrors `gpui::ListOffset` without the gpui type.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct PersistedListOffset {
    pub item_ix: usize,
    pub offset_in_item: f32,
}

/// A transcript's parked scroll position. `tail_while_busy` marks a reader
/// who left a busy session while the viewport showed the live turn: a
/// session still working on return rejoins the tail instead of this spot.
/// Missing on state files written before the flag existed, where every
/// position is an exact restore.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct PersistedTranscriptScrollPosition {
    pub item_ix: usize,
    pub offset_in_item: f32,
    #[serde(default)]
    pub tail_while_busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<Uuid>,
}

/// A right-panel tab that can be reopened without runtime objects. Browser
/// and background-work surfaces are omitted because their runtime state dies
/// with the app. Terminal ids persist separately with their launch directory;
/// side chats persist because the session outlives the window.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedRightPanelSurface {
    Files,
    Diff,
    File(String),
    /// A file's blob at a git ref — the read-only `FileAtRef` view.
    FileAtRef {
        path: String,
        git_ref: String,
    },
    PullRequest {
        number: u64,
    },
    GitHub(Uuid),
    /// The side-chat session's id; the tab restores only while that session
    /// still lives under this panel's owner.
    SideChat(Uuid),
    /// A terminal's id; the tab restores only while its terminal record lives.
    Terminal(Uuid),
}

/// A terminal group's directional splits. Leaves refer to stable terminal ids.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum TerminalPaneLayout {
    Pane(Uuid),
    Split {
        down: bool,
        first: Box<TerminalPaneLayout>,
        second: Box<TerminalPaneLayout>,
    },
}

/// The durable part of an open terminal. Goddard reopens a fresh shell at the
/// last reported cwd; it does not resume the interrupted process.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PersistedTerminal {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Uuid>,
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub pinned: bool,
    /// `None` means follow the owning session's workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<PathBuf>,
    /// The shell's most recently reported directory, including `cd`s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_working_directory: Option<PathBuf>,
    #[serde(default)]
    pub opened_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    /// The split group's anchor — the terminal whose surface the pane
    /// renders inside. Absent for standalone terminals and anchors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_of: Option<Uuid>,
    /// Ordered pane ids splitting this terminal beyond the anchor —
    /// empty unless the record anchors a split group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_layout: Option<TerminalPaneLayout>,
}

/// A right-panel surface maximized over the window, if one was.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PersistedFullscreenSurface {
    pub surface: PersistedRightPanelSurface,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The Settings page left open across a relaunch, if any. Mirrors
/// `app::SettingsPage`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedSettingsPage {
    General,
    Boss,
    Providers,
    Skills,
    Friends,
    Archived,
    Usage,
    Daemon,
    ComputerUse,
    Commands,
    Terminal,
    Appearance,
    Git,
    Memory,
    Jev,
    Experiments,
    Integrations,
    Keybindings,
    Diagnostics,
}

/// The Review surface's chosen diff source — mirrors `review_diff::Source`
/// so the app crate can keep its own enum.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedDiffSource {
    LastTurn {
        session_id: Uuid,
        turn_id: Uuid,
        turn_count: usize,
    },
    Uncommitted,
    Unstaged,
    Staged,
    Committed,
    Branch,
    Commit,
}

/// The right panel's per-session state that survives relaunch: which tabs
/// were open and the file-tree/diff browsing state around them. Editor
/// contents and diff snapshots reload from disk on demand.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PersistedRightPanelState {
    pub visible: bool,
    /// Whether the slot was showing the Git panel for this task — the
    /// panel's contents rebuild on mount; only the flag persists.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub git_panel_open: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<PersistedRightPanelSurface>,
    /// Index into `surfaces` — already remapped past dropped runtime tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_surface: Option<usize>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub expanded_paths: HashSet<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_selected_path: Option<String>,
    /// `None` keeps the default width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_tree_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_selected_file: Option<usize>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub diff_expanded_paths: HashSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_source: Option<PersistedDiffSource>,
    /// The surface maximized over the window when the strip parked, if one
    /// was — replaced the top-level `fullscreen_surface`, which only the
    /// strip live at quit could use. Surfaces that cannot persist
    /// (terminals, browsers, background work) drop the flag instead of
    /// dangling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<PersistedFullscreenSurface>,
}

/// Independent GitHub experiments. The flattened wire keys preserve the old
/// `github_enabled` preference as a fallback only for features not yet saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "GitHubFeaturesRepr")]
pub struct GitHubFeatures {
    #[serde(rename = "github_references_enabled")]
    pub references_enabled: bool,
    #[serde(rename = "github_task_pull_requests_enabled")]
    pub task_pull_requests_enabled: bool,
    #[serde(rename = "github_browser_enabled")]
    pub browser_enabled: bool,
    #[serde(rename = "github_inbox_enabled")]
    pub inbox_enabled: bool,
    #[serde(rename = "github_activity_enabled")]
    pub activity_enabled: bool,
}

impl Default for GitHubFeatures {
    fn default() -> Self {
        let enabled = default_experiment_enabled();
        Self {
            references_enabled: enabled,
            task_pull_requests_enabled: enabled,
            browser_enabled: enabled,
            inbox_enabled: enabled,
            activity_enabled: enabled,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct GitHubFeaturesRepr {
    github_enabled: Option<bool>,
    github_references_enabled: Option<bool>,
    github_task_pull_requests_enabled: Option<bool>,
    github_browser_enabled: Option<bool>,
    github_inbox_enabled: Option<bool>,
    github_activity_enabled: Option<bool>,
}

impl From<GitHubFeaturesRepr> for GitHubFeatures {
    fn from(value: GitHubFeaturesRepr) -> Self {
        let legacy = value
            .github_enabled
            .unwrap_or_else(default_experiment_enabled);
        Self {
            references_enabled: value.github_references_enabled.unwrap_or(legacy),
            task_pull_requests_enabled: value.github_task_pull_requests_enabled.unwrap_or(legacy),
            browser_enabled: value.github_browser_enabled.unwrap_or(legacy),
            inbox_enabled: value.github_inbox_enabled.unwrap_or(legacy),
            activity_enabled: value.github_activity_enabled.unwrap_or(legacy),
        }
    }
}

impl GitHubFeatures {
    /// References and inbox threads can open shared details without the browser.
    pub fn details_enabled(self) -> bool {
        self.references_enabled || self.browser_enabled || self.inbox_enabled
    }

    /// Inbox fix actions need the same PR ownership discovery as task badges.
    pub fn task_discovery_enabled(self) -> bool {
        self.task_pull_requests_enabled || self.inbox_enabled
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskReadDelay {
    #[default]
    Immediately,
    Short,
    TwoSeconds,
    Long,
    EightSeconds,
    FifteenSeconds,
}

impl TaskReadDelay {
    pub fn duration(self) -> Duration {
        match self {
            Self::Immediately => Duration::ZERO,
            Self::Short => Duration::from_millis(1500),
            Self::TwoSeconds => Duration::from_secs(2),
            Self::Long => Duration::from_secs(3),
            Self::EightSeconds => Duration::from_secs(8),
            Self::FifteenSeconds => Duration::from_secs(15),
        }
    }
}

fn deserialize_task_read_delay<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TaskReadDelay, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SavedDelay {
        Choice(TaskReadDelay),
        Seconds(u32),
    }

    Ok(match SavedDelay::deserialize(deserializer)? {
        SavedDelay::Choice(choice) => choice,
        SavedDelay::Seconds(2) => TaskReadDelay::TwoSeconds,
        SavedDelay::Seconds(4) => TaskReadDelay::Long,
        SavedDelay::Seconds(8) => TaskReadDelay::EightSeconds,
        SavedDelay::Seconds(15) => TaskReadDelay::FifteenSeconds,
        SavedDelay::Seconds(_) => TaskReadDelay::Immediately,
    })
}

/// Local presentation preference for desktop transcripts.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallVisibility {
    #[default]
    ShowAll,
    HideSuccessful,
    HideAll,
    Zen,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct AppSettings {
    pub analytics_enabled: bool,
    #[serde(
        default,
        alias = "task_read_delay_seconds",
        deserialize_with = "deserialize_task_read_delay"
    )]
    pub task_read_delay: TaskReadDelay,
    pub favorite_models: Vec<FavoriteModel>,
    /// Auto routing occupies this slot in the combined favorite order.
    #[serde(default)]
    pub auto_favorite_position: Option<usize>,
    /// Last configured/enabled state; preserves an explicit unstar across restarts.
    #[serde(default)]
    pub auto_favorite_eligible: bool,
    pub theme: ThemeSettings,
    pub language: AppLanguage,
    /// Base text size for the interface, in pixels: chrome and prose are
    /// authored against the 14px default and scale from it. Hand-edited
    /// values are clamped when applied.
    pub ui_font_size: f32,
    /// Text size for code surfaces — the file editor, diffs, code blocks,
    /// and tool output — in pixels. Hand-edited values are clamped when
    /// applied.
    pub code_font_size: f32,
    /// Text size for the integrated terminal, in pixels. `None` — and any
    /// value equal to `code_font_size` — follows the code size; the terminal
    /// keeps its own size only once the two differ. Hand-edited values are
    /// clamped when applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_font_size: Option<f32>,
    /// Family name for the interface face: chrome and markdown prose.
    /// `None` keeps the platform's system UI font.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_font_family: Option<String>,
    /// Family name for every monospace surface — the file editor, diffs,
    /// code blocks, tool output, and the terminal. `None` keeps the bundled
    /// JetBrains Mono.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_font_family: Option<String>,
    pub render_math: bool,
    /// Most recently visited desktop transcripts retained, including the current task.
    /// Zero disables retention of previously visited tasks.
    #[serde(default = "default_recent_transcript_limit")]
    pub recent_transcript_limit: usize,
    /// Append an estimated "N tok/s" readout to settled response footers.
    pub show_response_token_speed: bool,
    /// Last reading speed selected in the transient speed reader.
    #[serde(default = "default_speed_reader_wpm")]
    pub speed_reader_wpm: u32,
    /// Integrate upstream changes with `git pull --no-rebase` (a merge)
    /// instead of `git pull --rebase` when a checkout is synced from the new
    /// task area.
    pub sync_with_merge: bool,
    /// Fetch a branch's remote-tracking ref in the background so sync
    /// strips and push affordances describe the remote as it is now, not
    /// as of the last manual fetch.
    pub auto_fetch_remotes: bool,
    /// A sync that stops on conflicts skips the Resolve-in-chat button and
    /// starts a fresh chat on the checkout with the resolution prompt
    /// already sent.
    pub auto_resolve_in_chat: bool,
    /// When a land stops on rebase or merge conflicts, send the resolution
    /// prompt to the owning task's chat instead of showing the conflict
    /// dialog.
    pub auto_resolve_land_conflicts: bool,
    /// When a land reports the base already contains every commit, send the
    /// owning task's chat a commit reminder — unless its last message
    /// already names a commit.
    pub auto_commit_reminder_on_land: bool,
    /// The appcast the updater checks. Stable reads the bundle's SUFeedURL;
    /// Dev overrides it with the dev worktree's feed.
    pub update_channel: UpdateChannel,
    /// Which workspace a fresh task draft opens with: the mode last chosen
    /// for the project, always the local checkout, or always a new
    /// worktree.
    pub default_workspace: DefaultWorkspace,
    /// Fork a planned worktree from the repository's default branch instead
    /// of reopening the base branch last picked for the project.
    pub new_worktree_default_branch: bool,
    /// Fast-forward the local default branch to its tracking branch before a
    /// new worktree bases on it.
    pub new_worktree_sync_default_branch: bool,
    /// Additional local branches that get the same fast-forward when one is
    /// a new worktree's base.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_worktree_sync_branches: Vec<String>,
    /// Tint the composer's workspace chip with the accent color while a
    /// fresh task targets the local checkout instead of a new worktree.
    pub local_workspace_accent: bool,
    /// macOS-only: blend the desktop behind the sidebar through vibrancy
    /// instead of painting a solid fill.
    pub sidebar_transparency: bool,
    /// How much of the vibrancy shows through the sidebar's tint when
    /// `sidebar_transparency` is on: 0.0 is a solid fill, higher values let
    /// more of the desktop blur through. Hand-edited values are clamped to
    /// `MAX_SIDEBAR_TRANSPARENCY` when applied.
    pub sidebar_transparency_amount: f32,
    /// Draw borders and separators a full pixel thick instead of the default
    /// half-pixel hairline.
    pub thick_borders: bool,
    /// How strongly borders and separators read: 1.0 is the solved contrast
    /// the palettes ship with, 0.0 erases the lines entirely. Hand-edited
    /// values are clamped to `MAX_BORDER_INTENSITY` when applied.
    pub border_intensity: f32,
    /// Solve border tiers against wider contrast floors, putting component
    /// outlines on WCAG's 3:1 non-text floor.
    pub high_contrast: bool,
    /// macOS-only: move back and forward between tasks with a three-finger
    /// horizontal trackpad swipe.
    pub three_finger_swipe_navigation: bool,
    pub shortcut_selects_no_project: bool,
    /// Tag the sidebar's first tasks with their ⌘n chords while the shortcut
    /// modifier is held. The chords keep working with the tags off.
    pub sidebar_shortcut_tags: bool,
    /// Show a task's unsent composer draft on its own line under the sidebar
    /// row's title.
    pub sidebar_composer_drafts: bool,
    /// Show purpose and queue headers for Boss employees in the sidebar.
    #[serde(default = "default_enabled")]
    pub sidebar_employee_groups: bool,
    /// Attach a project reference to the Boss draft with the New Task shortcut.
    #[serde(default)]
    pub boss_project_context_shortcut: bool,
    #[serde(default)]
    pub boss_unread_modal: bool,
    /// Swap the composer's Enter chords: Enter steers into the running turn
    /// and ⌘⏎ submits the draft instead of the other way around.
    pub composer_enter_steers: bool,
    /// Enable sending and navigating when a paste ends with the configured word.
    #[serde(default)]
    pub composer_paste_submit_enabled: bool,
    #[serde(default = "default_composer_paste_submit_word")]
    pub composer_paste_submit_word: String,
    /// Sending a prompt leaves a scrolled-up transcript where the reader left
    /// it instead of jumping to the new message.
    pub transcript_keep_scroll_on_send: bool,
    #[serde(default)]
    pub tool_call_visibility: ToolCallVisibility,
    /// Place sent prompts at the transcript tail without reserving a viewport.
    #[serde(default)]
    pub transcript_compact_on_send: bool,
    /// Show the desktop composer's local Whistle dictation control.
    #[serde(default = "default_dictation_enabled")]
    pub composer_dictation_enabled: bool,
    /// Opt in to local composer dictation from Settings → Experiments.
    #[serde(default)]
    pub composer_dictation_experiment_enabled: bool,
    /// The color the sidebar's draft preview line wears.
    pub sidebar_draft_preview_color: SidebarDraftPreviewColor,
    /// Days without a reply before a session groups as dormant; `None`
    /// disables auto-dormancy.
    pub dormant_after_days: Option<u32>,
    /// Local hour at which Today and Yesterday roll over in the sidebar (0–6).
    #[serde(default = "default_sidebar_day_start_hour")]
    pub sidebar_day_start_hour: u32,
    /// Group parent tasks with the tasks they spawn in the sidebar.
    #[serde(default)]
    pub sidebar_group_related_tasks: bool,
    #[serde(default)]
    pub sidebar_show_landed: bool,
    /// ⌘-click (Ctrl-click on Linux and Windows) keeps opening links and
    /// file paths in the integrated terminal even while the running program
    /// reports mouse input. Off forwards those clicks to the program
    /// instead, and Shift-⌘-click still opens links.
    pub terminal_open_links_in_mouse_mode: bool,
    /// The key that opens links and file paths in the integrated terminal
    /// when clicked — ⌘ or ⌥ on macOS, Ctrl or Alt elsewhere.
    pub terminal_link_modifier: TerminalLinkModifier,
    /// Finishing a text selection in the integrated terminal copies it to
    /// the clipboard, like iTerm2's "Copy to pasteboard on selection".
    pub terminal_copy_on_select: bool,
    pub daemon_exposure: DaemonExposureSettings,
    /// Preferred target of the header's "open project in app" control, by
    /// catalog id. `None` — and an id no longer installed — fall back to the
    /// platform file manager.
    pub open_in_app: Option<String>,
    /// Play `completion_sound` when a session that is not selected finishes
    /// its turn.
    pub completion_sound_enabled: bool,
    pub completion_sound: CompletionSound,
    /// Volume the completion sound plays at relative to its recorded level:
    /// 1.0 is the sound as bundled, up to 2.0 plays it louder. Hand-edited
    /// values are clamped when applied.
    pub completion_sound_volume: f32,
    /// Whether a finished turn sends an OS notification while the app is
    /// in the background.
    pub notify_turn_finished: bool,
    /// Whether a session blocked on a permission or a question sends an OS
    /// notification while the app is in the background.
    pub notify_waiting_input: bool,
    /// A task in a starred project plays `CompletionSound::Crystal` instead
    /// of `completion_sound` when it finishes its turn.
    pub starred_completion_sound: bool,
    /// ⌘D prefers a starred project's seen-but-idle tasks over other
    /// projects' unseen completions — a starred project drains fully before
    /// unread elsewhere leads. Off keeps the star leading inside each
    /// attention tier only.
    pub starred_idle_before_unseen: bool,
    /// Prefer starred projects in the idle rotation after fresh attention is drained.
    #[serde(default = "default_prefer_starred_when_nothing_unread")]
    pub prefer_starred_when_nothing_unread: bool,
    /// User-owned terminal commands surfaced in the command palette.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_commands: Vec<CustomCommand>,
    /// Experimental: ⌘0 full-window grid of session cards with live
    /// transcripts. Defaults on in debug builds.
    pub big_picture_enabled: bool,
    /// Experimental: the Git panel (⌘⌥G) commit graph and diffs. Defaults on
    /// in debug builds.
    pub git_panel_enabled: bool,
    /// Experimental: the Git settings page's worktree and branch management.
    #[serde(default = "default_experiment_enabled")]
    pub git_worktree_management_enabled: bool,
    /// Independent GitHub experiment preferences. Defaults on in debug builds.
    #[serde(flatten)]
    pub github: GitHubFeatures,
    /// Experimental: the Projects page (⌘⇧P) — a project's worktrees,
    /// branches, issues, and pull requests in one place. Defaults on in
    /// debug builds.
    pub projects_page_enabled: bool,
    /// Experimental: the Projects page's Review tab — the `qa` branch's
    /// proposed-commit queue with approve, reject, and promote. Defaults
    /// on in debug builds.
    pub review_queue_enabled: bool,
    /// Experimental: the Settings → Friends page and friend-to-friend file
    /// transfers. Defaults on in debug builds.
    pub friends_enabled: bool,
    /// Experimental: starting and configuring isolated QA sessions. Defaults
    /// on in debug builds.
    #[serde(default = "default_experiment_enabled")]
    pub qa_sessions_enabled: bool,
    /// Legacy form of `auto_model_routing`: the experiment toggle's
    /// recorded answer. Still written so older builds keep the same
    /// behavior; resolved reads go through the tri-state.
    pub model_router_enabled: bool,
    /// How the model picker's Auto route behaves. `None` predates the
    /// tri-state — the effective mode then resolves through
    /// `model_router_enabled`, where a recorded `false` was an opt-out.
    /// Runs only with a configured Jev backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_model_routing: Option<AutoModelRouting>,
    /// Each assistant turn that ends while its session is on screen is
    /// scored by the evaluation model against a fixed marker set; markers
    /// that clear their threshold render as chips on the response footer.
    /// Runs only with a configured Jev backend.
    pub status_markers_enabled: bool,
    /// Settled turns get a next-action prediction from the evaluation
    /// model, journaled user actions resolve it, and every verdict is
    /// logged for calibration. Runs only with a configured Jev backend.
    pub action_predictions_enabled: bool,
    /// "Move fast, break things": Jev's next-action suggestions lean toward
    /// forward-momentum picks — land, push, commit, fix — and those picks
    /// clear an easier render gate. Suggestion chips only; automatic runs
    /// keep their per-action opt-in floors. Off by default.
    pub move_fast_break_things: bool,
    /// Experimental: before follow-up prompts, Auto tasks that started on
    /// Hard may hand off to Medium or return to Hard when needed. Requires
    /// distinct approved models on the same provider. Off by default,
    /// including debug builds.
    pub phase_routing_enabled: bool,
    /// Allow Jev to rewrite automatic task titles. Off by default.
    #[serde(default)]
    pub title_rewrites_enabled: bool,
    /// Desktop-owned overrides for the fixed suggested-prompt actions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub suggested_prompts: BTreeMap<String, String>,
    #[serde(default)]
    pub suggested_prompt_labels: BTreeMap<String, String>,
    #[serde(default)]
    pub suggested_prompt_conditions: BTreeMap<String, String>,
    /// Action id -> minimum Jev probability (80–100). Presence is opt-in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub automatic_suggested_actions: BTreeMap<String, u8>,
    /// Suggested-action ids the user turned off — never shown as chips and
    /// never invoked automatically, whatever threshold they carry.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_suggested_actions: BTreeSet<String>,
    /// Experimental: the Automations page — daemon-scheduled prompts that
    /// run as tasks whether or not the app is open. Defaults on in debug
    /// builds.
    pub automations_enabled: bool,
    /// Experimental: the quick-action dock that rises above the sidebar
    /// footer on hover. Defaults on in debug builds.
    pub sidebar_dock_enabled: bool,
    /// Experimental: the "Go fast" reader that plays Markdown prose one
    /// word at a time. Defaults on in debug builds.
    pub speed_reader_enabled: bool,
    /// Guided reading emphasizes word-leading graphemes in transcript prose.
    pub guided_reading_enabled: bool,
    /// How much of each word is emphasized: 1–5 mapping to ~20–60% of the
    /// word's graphemes.
    pub guided_reading_fixation: u8,
    /// Emphasis cadence — the letter distance between fixated words: 10–50
    /// in steps of ten.
    pub guided_reading_saccade: u8,
    /// Opacity percent for the unemphasized text; 100 keeps full contrast.
    pub guided_reading_opacity: u8,
    /// Experimental: landing on a task whose latest reply is long speaks a
    /// ~45-second "what happened / what you decide" briefing aloud.
    /// Defaults on in debug builds.
    pub voice_briefing_enabled: bool,
    /// Experimental: the composer's VS button opens a dictation scratchpad
    /// that transcribes mic audio into a sendable message. Off by default,
    /// including debug builds.
    pub voice_scratchpad_enabled: bool,
    /// Experimental: hold ⌥Space to dictate one VoicePad paragraph
    /// without opening the panel. Subordinate to `voice_scratchpad_enabled`.
    /// Off by default.
    pub press_to_talk_enabled: bool,
    /// Which engine transcribes VoicePad dictation and press-to-talk
    /// holds: the streaming AI Gateway session, or the daemon-owned
    /// on-device Whistle model.
    #[serde(default)]
    pub voice_transcription_backend: VoiceTranscriptionBackend,
    /// Double-clicking the blank transcript margins toggles an open VoicePad.
    pub voice_scratchpad_margin_double_click_enabled: bool,
    /// The pinned microphone's CoreAudio device UID — empty follows the
    /// system default input.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_input_device_uid: String,
    /// Legacy briefing credential — moved into the daemon's inference
    /// secret store under the Vercel provider at launch. Kept only so
    /// documents written before the move still carry it into migration.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_gateway_key: String,
    /// Which inference provider answers the briefing's summarize and speech
    /// calls — must serve both `text` and `speech` contexts.
    #[serde(default = "default_voice_briefing_provider")]
    pub voice_briefing_provider: waku_protocol::inference::InferenceProvider,
    /// Gateway chat model that writes the spoken transcript.
    pub voice_briefing_summary_model: String,
    /// True when the summary selector is on its custom-model entry. Kept
    /// separately so an empty custom field is still distinguishable from the
    /// built-in default while the user is editing it.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_summary_custom: bool,
    /// Which speech model voices the transcript.
    pub voice_briefing_tts_model: VoiceBriefingTtsModel,
    /// Gateway model ID used when the TTS selector is set to Custom.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_tts_custom_model: String,
    /// Voice overrides keyed by the built-in model slug, or `custom` for the custom model.
    /// Missing entries retain the model's default voice.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voice_briefing_tts_voices: BTreeMap<String, String>,
    /// Voice ID for the local Phonon model. An empty ID selects its default voice.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_phonon_voice: String,
    /// Full system instructions used by the transcript writer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_summary_instructions: String,
    /// Older versions stored only extra guidance in the instructions field.
    /// This flag distinguishes a saved full prompt from that legacy value.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_summary_instructions_full_prompt: bool,
    /// Play the finished clip as soon as its task is opened. Off leaves
    /// generation to the response footer's on-demand button — nothing
    /// prefetches.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_autoplay: bool,
    /// Prepare summary text and one audio clip while a chat is away, so an
    /// eligible arrival can speak immediately. Subordinate to autoplay —
    /// it never plays or generates on its own.
    #[serde(default = "default_voice_briefing_eager")]
    pub voice_briefing_eager: bool,
    /// Relative briefing playback volume, from silence (0) to full volume (1).
    #[serde(default = "default_completion_sound_volume")]
    pub voice_briefing_volume: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_briefing_sleep_window: Option<VoiceBriefingSleepWindow>,
    /// Let Jev decide whether an automatic briefing is worth generating.
    /// Eval failures fail open — the briefing still runs.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_gate_enabled: bool,
    /// The gate question's user criteria, appended to the default prompt.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_gate_instructions: String,
    /// Saved remote daemons connected alongside the local one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_hosts: Vec<RemoteHost>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            analytics_enabled: default_analytics_enabled(),
            task_read_delay: TaskReadDelay::default(),
            favorite_models: Vec::new(),
            auto_favorite_position: None,
            auto_favorite_eligible: false,
            theme: ThemeSettings::default(),
            language: AppLanguage::default(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            code_font_size: DEFAULT_CODE_FONT_SIZE,
            terminal_font_size: None,
            ui_font_family: None,
            code_font_family: None,
            render_math: true,
            recent_transcript_limit: default_recent_transcript_limit(),
            show_response_token_speed: false,
            speed_reader_wpm: default_speed_reader_wpm(),
            sync_with_merge: false,
            auto_fetch_remotes: true,
            auto_resolve_in_chat: false,
            auto_resolve_land_conflicts: false,
            auto_commit_reminder_on_land: false,
            update_channel: UpdateChannel::default(),
            default_workspace: DefaultWorkspace::default(),
            new_worktree_default_branch: false,
            new_worktree_sync_default_branch: false,
            new_worktree_sync_branches: Vec::new(),
            local_workspace_accent: true,
            sidebar_transparency: default_sidebar_transparency(),
            sidebar_transparency_amount: DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT,
            thick_borders: false,
            border_intensity: DEFAULT_BORDER_INTENSITY,
            high_contrast: false,
            three_finger_swipe_navigation: false,
            shortcut_selects_no_project: false,
            sidebar_shortcut_tags: true,
            sidebar_composer_drafts: false,
            sidebar_employee_groups: true,
            boss_project_context_shortcut: false,
            boss_unread_modal: false,
            composer_enter_steers: false,
            composer_paste_submit_enabled: false,
            composer_paste_submit_word: default_composer_paste_submit_word(),
            transcript_keep_scroll_on_send: false,
            tool_call_visibility: ToolCallVisibility::default(),
            transcript_compact_on_send: false,
            composer_dictation_enabled: default_dictation_enabled(),
            composer_dictation_experiment_enabled: false,
            sidebar_draft_preview_color: SidebarDraftPreviewColor::default(),
            dormant_after_days: default_dormant_after_days(),
            sidebar_day_start_hour: DEFAULT_SIDEBAR_DAY_START_HOUR,
            sidebar_group_related_tasks: false,
            sidebar_show_landed: false,
            terminal_open_links_in_mouse_mode: true,
            terminal_link_modifier: TerminalLinkModifier::default(),
            terminal_copy_on_select: true,
            daemon_exposure: DaemonExposureSettings::default(),
            open_in_app: None,
            completion_sound_enabled: false,
            completion_sound: CompletionSound::default(),
            completion_sound_volume: DEFAULT_COMPLETION_SOUND_VOLUME,
            notify_turn_finished: default_notification_enabled(),
            notify_waiting_input: default_notification_enabled(),
            starred_completion_sound: true,
            starred_idle_before_unseen: false,
            prefer_starred_when_nothing_unread: true,
            custom_commands: Vec::new(),
            big_picture_enabled: default_experiment_enabled(),
            git_panel_enabled: default_experiment_enabled(),
            git_worktree_management_enabled: default_experiment_enabled(),
            github: GitHubFeatures::default(),
            projects_page_enabled: default_experiment_enabled(),
            review_queue_enabled: default_experiment_enabled(),
            friends_enabled: default_experiment_enabled(),
            qa_sessions_enabled: default_experiment_enabled(),
            model_router_enabled: true,
            auto_model_routing: None,
            status_markers_enabled: true,
            action_predictions_enabled: true,
            move_fast_break_things: false,
            phase_routing_enabled: false,
            title_rewrites_enabled: false,
            suggested_prompts: BTreeMap::new(),
            suggested_prompt_labels: BTreeMap::new(),
            suggested_prompt_conditions: BTreeMap::new(),
            automatic_suggested_actions: BTreeMap::new(),
            disabled_suggested_actions: BTreeSet::new(),
            automations_enabled: default_experiment_enabled(),
            sidebar_dock_enabled: default_experiment_enabled(),
            speed_reader_enabled: default_experiment_enabled(),
            guided_reading_enabled: false,
            guided_reading_fixation: default_guided_reading_fixation(),
            guided_reading_saccade: default_guided_reading_saccade(),
            guided_reading_opacity: default_guided_reading_opacity(),
            voice_briefing_enabled: default_experiment_enabled(),
            voice_scratchpad_enabled: false,
            press_to_talk_enabled: false,
            voice_transcription_backend: VoiceTranscriptionBackend::default(),
            voice_scratchpad_margin_double_click_enabled: false,
            voice_input_device_uid: String::new(),
            voice_briefing_gateway_key: String::new(),
            voice_briefing_provider: default_voice_briefing_provider(),
            voice_briefing_summary_model: default_voice_briefing_summary_model(),
            voice_briefing_summary_custom: false,
            voice_briefing_tts_model: VoiceBriefingTtsModel::default(),
            voice_briefing_tts_custom_model: String::new(),
            voice_briefing_tts_voices: BTreeMap::new(),
            voice_briefing_phonon_voice: String::new(),
            voice_briefing_summary_instructions: String::new(),
            voice_briefing_summary_instructions_full_prompt: false,
            voice_briefing_autoplay: false,
            voice_briefing_eager: default_voice_briefing_eager(),
            voice_briefing_volume: DEFAULT_COMPLETION_SOUND_VOLUME,
            voice_briefing_sleep_window: None,
            voice_briefing_gate_enabled: false,
            voice_briefing_gate_instructions: String::new(),
            remote_hosts: Vec::new(),
        }
    }
}

pub const DEFAULT_UI_FONT_SIZE: f32 = 14.0;
pub const DEFAULT_CODE_FONT_SIZE: f32 = 13.0;
pub const DEFAULT_COMPLETION_SOUND_VOLUME: f32 = 1.0;

/// Days without a reply before a session folds into the sidebar's Dormant
/// group — the default for `dormant_after_days`.
pub const DEFAULT_DORMANT_AFTER_DAYS: u32 = 7;

/// Keep late-night work in the same sidebar day by default.
pub const DEFAULT_SIDEBAR_DAY_START_HOUR: u32 = 4;

/// The choices the dormancy-threshold picker offers, in days; `None` is its
/// "Never" row, which disables auto-dormancy.
pub const DORMANT_AFTER_DAYS_OPTIONS: [Option<u32>; 7] =
    [Some(1), Some(2), Some(3), Some(7), Some(14), Some(30), None];

/// The choices the employee-chat search window picker offers, in days;
/// `0` is its "Off" row, which hides the palette command.
pub const EMPLOYEE_CHAT_SEARCH_DAYS_OPTIONS: [u32; 6] = [1, 3, 7, 14, 30, 0];

/// The completion sound's relative volume tops out at twice its recorded level.
pub const MAX_COMPLETION_SOUND_VOLUME: f32 = 2.0;
/// Fraction of the Sidebar vibrancy let through the sidebar's tint by
/// default — visible without competing with row text.
pub const DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT: f32 = 0.25;
/// At 100% the tint contributes nothing — the sidebar is pure desktop
/// material, legibility on busy backdrops notwithstanding.
pub const MAX_SIDEBAR_TRANSPARENCY: f32 = 1.0;
/// Border weight out of the box: visibly fainter than the solved floors the
/// slider's 100% restores — chrome stays quiet by default.
pub const DEFAULT_BORDER_INTENSITY: f32 = 0.6;
/// The slider tops out at the palettes' authored border contrast.
pub const MAX_BORDER_INTENSITY: f32 = 1.0;

/// Bounds a possibly hand-edited font size to something the layout survives.
fn sanitized_font_size(size: f32, fallback: f32) -> f32 {
    if size.is_finite() {
        size.clamp(9.0, 24.0)
    } else {
        fallback
    }
}

pub fn sanitized_ui_font_size(size: f32) -> f32 {
    sanitized_font_size(size, DEFAULT_UI_FONT_SIZE)
}

pub fn sanitized_code_font_size(size: f32) -> f32 {
    sanitized_font_size(size, DEFAULT_CODE_FONT_SIZE)
}

/// `None` stays unset — the terminal then follows the code font size.
pub fn sanitized_terminal_font_size(size: Option<f32>) -> Option<f32> {
    size.filter(|size| size.is_finite())
        .map(|size| size.clamp(9.0, 24.0))
}

/// Bounds a possibly hand-edited volume to the slider's relative range.
pub fn sanitized_completion_sound_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, MAX_COMPLETION_SOUND_VOLUME)
    } else {
        DEFAULT_COMPLETION_SOUND_VOLUME
    }
}

/// Bounds a possibly hand-edited amount to the slider's range.
pub fn sanitized_sidebar_transparency_amount(amount: f32) -> f32 {
    if amount.is_finite() {
        amount.clamp(0.0, MAX_SIDEBAR_TRANSPARENCY)
    } else {
        DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT
    }
}

/// Bounds a possibly hand-edited intensity to the slider's range.
pub fn sanitized_border_intensity(intensity: f32) -> f32 {
    if intensity.is_finite() {
        intensity.clamp(0.0, MAX_BORDER_INTENSITY)
    } else {
        DEFAULT_BORDER_INTENSITY
    }
}

/// A blank family name is no choice at all — treat it as unset so a
/// whitespace-only `app.json` value still resolves to the default face.
/// An unknown name is kept: font resolution falls back per glyph anyway.
pub fn sanitized_font_family(family: Option<String>) -> Option<String> {
    family.and_then(|family| {
        let family = family.trim();
        (!family.is_empty()).then(|| family.to_owned())
    })
}

/// Desktop QA window identity, retained when its server is stopped.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct QaSessionRecord {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub checkout: waku_protocol::workspace::QaCheckout,
    pub config: waku_protocol::workspace::QaConfig,
}

/// A client-local frequency counter whose score decays with time.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PickerUse {
    score: f64,
    updated_at: u64,
}

impl PickerUse {
    pub fn record(&mut self, now: u64) {
        self.score = self.score_at(now) + 1.0;
        self.updated_at = now.max(self.updated_at);
    }

    pub fn rank_key(&self, now: u64) -> std::cmp::Reverse<u64> {
        // Nonnegative finite floats sort in the same order as their bits.
        std::cmp::Reverse(self.score_at(now).max(0.0).to_bits())
    }

    fn score_at(&self, now: u64) -> f64 {
        const HALF_LIFE_SECONDS: f64 = 30.0 * 24.0 * 60.0 * 60.0;
        if !self.score.is_finite() || self.score < 0.0 {
            return 0.0;
        }
        self.score * (-((now.saturating_sub(self.updated_at)) as f64) / HALF_LIFE_SECONDS).exp2()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct AppState {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    qa_configs: HashMap<Uuid, waku_protocol::workspace::QaConfig>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    qa_sessions: HashMap<Uuid, QaSessionRecord>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    qa_session_ids: HashSet<Uuid>,
    app_state_version: u32,
    #[serde(default = "Uuid::new_v4")]
    analytics_id: Uuid,
    #[serde(default)]
    selected_project: Option<Uuid>,
    #[serde(default)]
    selected_session: Option<Uuid>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    unseen_completions: HashMap<Uuid, u64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pending_task_completion_reads: HashMap<Uuid, PendingTaskCompletionRead>,
    /// Tasks in last-activated order, newest first — the shared "recently
    /// used" source for the task and project switchers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_sessions: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_projects: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_project_scripts: Vec<RecentProjectScript>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    mention_uses: HashMap<Uuid, HashMap<String, u64>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    new_task_project_uses: HashMap<Uuid, PickerUse>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    sync_branch_uses: HashMap<String, HashMap<String, PickerUse>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    sync_branch_project_uses: HashMap<Uuid, PickerUse>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    slash_command_uses: HashMap<String, PickerUse>,
    /// Replies the voice briefing already played, so a restart does not
    /// re-speak them. Bounded by the runtime cap; dead ids are inert.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    briefed_messages: Vec<Uuid>,
    #[serde(default = "default_provider")]
    last_provider: ProviderKind,
    /// The last model pick was the router's Auto row — the next draft keeps
    /// Auto selected instead of inheriting the routed provider/model.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    last_auto_route: bool,
    /// Fallback for projects without a saved access mode.
    #[serde(default)]
    last_runtime_mode: RuntimeMode,
    /// Last selected access mode for each project.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    project_runtime_modes: HashMap<Uuid, RuntimeMode>,
    /// Whether the user has confirmed the one-time Full access warning. Gates
    /// the modal, not the mode — see `last_runtime_mode` and `project_runtime_modes`.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    full_access_acknowledged: bool,
    /// Whether the user has confirmed that Incognito is a throwaway chat,
    /// not an added security or privacy boundary.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    incognito_disclosure_acknowledged: bool,
    #[serde(default)]
    boss_intro_dismissed: bool,
    #[serde(default)]
    counsel_intro_dismissed: bool,
    /// The environment the last session ran in, seeded into the next draft.
    #[serde(default, skip_serializing_if = "SessionEnvironment::is_local")]
    last_environment: SessionEnvironment,
    /// Read-only compatibility field for state saved before
    /// `last_environment` existed. New saves omit it.
    #[serde(default, skip_serializing)]
    last_sandboxed: bool,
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
    /// The workspace mode last chosen for a draft in each project, applied
    /// to that project's next fresh task.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    project_workspaces: HashMap<Uuid, SessionWorkspace>,
    /// The base branch last picked for a planned worktree in each project.
    /// Kept apart from the workspace-mode memory so picking Local on one
    /// draft does not erase it.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    project_worktree_bases: HashMap<Uuid, String>,
    #[serde(default = "default_sidebar_visibility")]
    sidebar_visible: bool,
    #[serde(default = "default_right_panel_visibility")]
    right_panel_visible: bool,
    /// Read-only compatibility field for saves written while the Git panel's
    /// open flag was global — `apply_app_state` moves it onto the selected
    /// task's strip. New saves omit it.
    #[serde(default, skip_serializing)]
    git_panel_visible: bool,
    #[serde(default = "default_sidebar_width")]
    sidebar_width: f32,
    #[serde(default)]
    sidebar_grouping: SidebarGrouping,
    #[serde(default)]
    sidebar_ordering: SidebarOrdering,
    #[serde(default)]
    sidebar_project_ordering: SidebarProjectOrdering,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sidebar_project_order: Vec<SidebarProjectOrderEntry>,
    /// Sidebar sections the user folded, kept sorted for stable file bytes.
    /// Deliberately not `skip_serializing_if`: an empty list means "expanded
    /// everything", which must not fall back to the launch defaults.
    #[serde(default = "default_sidebar_collapsed_groups")]
    sidebar_collapsed_groups: Vec<PersistedSidebarGroup>,
    #[serde(default)]
    /// Seed the new Errands fold once without refolding an explicitly expanded group.
    sidebar_errands_initialized: bool,
    /// Expired employees the user archived out of the sidebar listing.
    /// The dismissal is sidebar-only — the daemon roster still carries the
    /// record, so the brain page's employee history keeps listing them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    sidebar_archived_employees: BTreeSet<Uuid>,
    #[serde(default = "default_right_panel_width")]
    right_panel_width: f32,
    #[serde(default = "default_right_panel_width")]
    boss_deliverable_width: f32,
    /// `None` on state files written before the Git panel remembered its
    /// own width — the shared `right_panel_width` was serving as it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    git_panel_width: Option<f32>,
    /// Whether markdown files in the right panel open as a rendered preview
    /// instead of source. One global mode, not per file.
    #[serde(default)]
    markdown_preview: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_state: Option<PersistedWindowState>,
    /// Main-column back/forward history. `Terminal` entries are dropped on
    /// save — see [`PersistedNavigationLocation`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    navigation_back: Vec<PersistedNavigationLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    navigation_forward: Vec<PersistedNavigationLocation>,
    /// Reading position each task's transcript held when last on screen.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    transcript_scroll_positions: HashMap<Uuid, PersistedTranscriptScrollPosition>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    boss_chat_seen_events: HashSet<Uuid>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    boss_chat_received_results: HashSet<Uuid>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    cleared_boss_outcomes: HashMap<Uuid, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_scroll: Option<PersistedListOffset>,
    /// The Projects page claiming the main column, if it was on screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    projects_page: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings_page: Option<PersistedSettingsPage>,
    /// The Drafts page claiming the main column — same restore contract as
    /// `projects_page`.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    drafts_page: bool,
    /// Same for the Automations page's list. The detail pane is not
    /// persisted: it points at daemon-owned rows that may not have loaded
    /// yet at restore, so the page reopens on its list.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    automations_page: bool,
    /// The GitHub inbox claiming the main column.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    inbox_open: bool,
    /// Parked right-panel state per task, plus the selected task's live one.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    right_panel_sessions: HashMap<Uuid, PersistedRightPanelState>,
    /// Open terminal records in sidebar order. Their scrollback lives in
    /// bounded sidecar files beside the app state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    terminals: Vec<PersistedTerminal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_terminal: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_visible_terminal: Option<Uuid>,
    /// A main-area terminal owns its own right-panel strip, like a task does.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    right_panel_terminals: HashMap<Uuid, PersistedRightPanelState>,
    /// Read-only compatibility field for saves written while the maximized
    /// surface was global — `apply_app_state` moves it onto the selected
    /// task's strip. New saves omit it.
    #[serde(default, skip_serializing)]
    fullscreen_surface: Option<PersistedFullscreenSurface>,
    /// Drafts parked from a composer via "Create draft", newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_drafts: Vec<SavedDraft>,
    /// Local recovery copies of remote submissions not yet confirmed started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    remote_submission_drafts: Vec<SavedDraft>,
    /// Payloads a composer submitted, newest first, capped by the app — the
    /// "Restore recent prompt" menu's source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_prompts: Vec<ComposerDraft>,
}

impl AppState {
    /// Recover each interrupted send independently. A crash may have happened
    /// after delivery, so expose drafts for review instead of replaying them.
    fn recover_remote_submission_drafts(&mut self) -> bool {
        if self.remote_submission_drafts.is_empty() {
            return false;
        }
        let mut known: HashSet<_> = self.saved_drafts.iter().map(|draft| draft.id).collect();
        for draft in self.remote_submission_drafts.drain(..) {
            if known.insert(draft.id) {
                self.saved_drafts.insert(0, draft);
            }
        }
        true
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PersistedState {
    #[serde(default)]
    pub qa_configs: HashMap<Uuid, waku_protocol::workspace::QaConfig>,
    #[serde(default)]
    pub qa_sessions: HashMap<Uuid, QaSessionRecord>,
    /// All QA conversations, including finished reviews whose checkout record
    /// has been removed. Keep them out of the main window's task history.
    #[serde(default)]
    pub qa_session_ids: HashSet<Uuid>,
    pub version: u32,
    #[serde(default = "Uuid::new_v4")]
    pub analytics_id: Uuid,
    #[serde(default = "default_analytics_enabled")]
    pub analytics_enabled: bool,
    #[serde(
        default,
        alias = "task_read_delay_seconds",
        deserialize_with = "deserialize_task_read_delay"
    )]
    pub task_read_delay: TaskReadDelay,
    pub projects: Vec<Project>,
    pub sessions: Vec<AgentSession>,
    pub selected_project: Option<Uuid>,
    pub selected_session: Option<Uuid>,
    /// Tasks whose turn settled while another task was on screen, stamped
    /// with the finish time; the sidebar draws an unread dot until the task
    /// is read. This local display cache also covers dots without a shared
    /// completion, such as incoming transfers.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub unseen_completions: HashMap<Uuid, u64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub pending_task_completion_reads: HashMap<Uuid, PendingTaskCompletionRead>,
    /// Tasks in last-activated order, newest first — the "recently used"
    /// ordering the task and project switchers restore from. App-local
    /// like the selection, not task state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_sessions: Vec<Uuid>,
    /// Projects the user last opened a task in or sent a prompt to, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_projects: Vec<Uuid>,
    /// Project scripts run from the command palette, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_project_scripts: Vec<RecentProjectScript>,
    /// Accepted @ suggestions, keyed by project and stable mention identity.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub mention_uses: HashMap<Uuid, HashMap<String, u64>>,
    #[serde(skip)]
    pub mention_uses_revision: u64,
    /// Explicit new-task picker choices, with a 30-day frequency half-life.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub new_task_project_uses: HashMap<Uuid, PickerUse>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub sync_branch_uses: HashMap<String, HashMap<String, PickerUse>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub sync_branch_project_uses: HashMap<Uuid, PickerUse>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub slash_command_uses: HashMap<String, PickerUse>,
    #[serde(skip)]
    pub slash_command_uses_revision: u64,
    /// Replies the voice briefing already played, so a restart does not
    /// re-speak them. Bounded by the runtime cap; dead ids are inert.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub briefed_messages: Vec<Uuid>,
    pub last_provider: ProviderKind,
    /// The last model pick was the router's Auto row — the next draft keeps
    /// Auto selected instead of inheriting the routed provider/model.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub last_auto_route: bool,
    /// Fallback for projects without a saved access mode.
    #[serde(default)]
    pub last_runtime_mode: RuntimeMode,
    /// Last selected access mode for each project.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub project_runtime_modes: HashMap<Uuid, RuntimeMode>,
    /// Whether the user has confirmed the one-time Full access warning. Gates
    /// the modal, not the mode — see `last_runtime_mode` and `project_runtime_modes`.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub full_access_acknowledged: bool,
    /// Whether the user has confirmed that Incognito is a throwaway chat,
    /// not an added security or privacy boundary.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub incognito_disclosure_acknowledged: bool,
    pub boss_intro_dismissed: bool,
    pub counsel_intro_dismissed: bool,
    /// The environment the last session ran in, seeded into the next draft.
    /// Read through [`Self::last_environment`], which folds in the legacy
    /// `last_sandboxed` flag.
    #[serde(default, skip_serializing_if = "SessionEnvironment::is_local")]
    pub last_environment: SessionEnvironment,
    /// Read-only compatibility field for state saved before
    /// `last_environment` existed. New saves omit it.
    #[serde(default, skip_serializing)]
    pub last_sandboxed: bool,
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
    /// The workspace mode last chosen for a draft in each project, applied
    /// to that project's next fresh task. Only `Local` and `NewWorktree`
    /// are stored; a materialized worktree is a result, not a choice.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub project_workspaces: HashMap<Uuid, SessionWorkspace>,
    /// The base branch last picked for a planned worktree in each project.
    /// Kept apart from `project_workspaces` so picking Local on one draft
    /// does not erase it.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub project_worktree_bases: HashMap<Uuid, String>,
    #[serde(default)]
    pub favorite_models: Vec<FavoriteModel>,
    /// Auto routing occupies this slot in the combined favorite order.
    #[serde(default)]
    pub auto_favorite_position: Option<usize>,
    /// Last configured/enabled state; preserves an explicit unstar across restarts.
    #[serde(default)]
    pub auto_favorite_eligible: bool,
    #[serde(default)]
    pub theme: ThemeSettings,
    #[serde(default)]
    pub language: AppLanguage,
    #[serde(default = "default_ui_font_size")]
    pub ui_font_size: f32,
    #[serde(default = "default_code_font_size")]
    pub code_font_size: f32,
    /// `None` — and any value equal to `code_font_size` — follows the code
    /// size; a different value is the terminal's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_font_size: Option<f32>,
    /// Family name for the interface face; `None` is the system UI font.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_font_family: Option<String>,
    /// Family name for monospace surfaces; `None` is the bundled
    /// JetBrains Mono.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_font_family: Option<String>,
    #[serde(default = "default_render_math")]
    pub render_math: bool,
    /// Most recently visited desktop transcripts retained, including the current task.
    /// Zero disables retention of previously visited tasks.
    #[serde(default = "default_recent_transcript_limit")]
    pub recent_transcript_limit: usize,
    /// Append an estimated "N tok/s" readout to settled response footers.
    #[serde(default)]
    pub show_response_token_speed: bool,
    #[serde(default = "default_speed_reader_wpm")]
    pub speed_reader_wpm: u32,
    /// Integrate upstream changes with `git pull --no-rebase` (a merge)
    /// instead of `git pull --rebase` when a checkout is synced from the new
    /// task area.
    #[serde(default)]
    pub sync_with_merge: bool,
    /// Fetch a branch's remote-tracking ref in the background so sync
    /// strips and push affordances describe the remote as it is now, not
    /// as of the last manual fetch.
    #[serde(default = "default_auto_fetch_remotes")]
    pub auto_fetch_remotes: bool,
    /// A sync that stops on conflicts skips the Resolve-in-chat button and
    /// starts a fresh chat on the checkout with the resolution prompt
    /// already sent.
    #[serde(default)]
    pub auto_resolve_in_chat: bool,
    /// When a land stops on rebase or merge conflicts, send the resolution
    /// prompt to the owning task's chat instead of showing the conflict
    /// dialog.
    #[serde(default)]
    pub auto_resolve_land_conflicts: bool,
    /// When a land reports the base already contains every commit, send the
    /// owning task's chat a commit reminder — unless its last message
    /// already names a commit.
    #[serde(default)]
    pub auto_commit_reminder_on_land: bool,
    /// The appcast the updater checks. Stable reads the bundle's SUFeedURL;
    /// Dev overrides it with the dev worktree's feed.
    #[serde(default)]
    pub update_channel: UpdateChannel,
    /// Which workspace a fresh task draft opens with: the mode last chosen
    /// for the project, always the local checkout, or always a new
    /// worktree.
    #[serde(default)]
    pub default_workspace: DefaultWorkspace,
    /// Fork a planned worktree from the repository's default branch instead
    /// of reopening the base branch last picked for the project.
    #[serde(default)]
    pub new_worktree_default_branch: bool,
    /// Fast-forward the local default branch to its tracking branch before a
    /// new worktree bases on it.
    #[serde(default)]
    pub new_worktree_sync_default_branch: bool,
    /// Additional local branches that get the same fast-forward when one is
    /// a new worktree's base.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_worktree_sync_branches: Vec<String>,
    /// Whether the composer's workspace chip tints with the accent color
    /// while a fresh task targets the local checkout instead of a new
    /// worktree.
    #[serde(default = "default_local_workspace_accent")]
    pub local_workspace_accent: bool,
    /// macOS-only: blend the desktop behind the sidebar through vibrancy
    /// instead of painting a solid fill.
    #[serde(default = "default_sidebar_transparency")]
    pub sidebar_transparency: bool,
    /// How much of the vibrancy shows through the sidebar's tint when
    /// `sidebar_transparency` is on.
    #[serde(default = "default_sidebar_transparency_amount")]
    pub sidebar_transparency_amount: f32,
    /// Draw borders and separators a full pixel thick instead of the default
    /// half-pixel hairline.
    #[serde(default)]
    pub thick_borders: bool,
    /// How strongly borders and separators read: 1.0 is the solved contrast
    /// the palettes ship with, 0.0 erases the lines entirely.
    #[serde(default = "default_border_intensity")]
    pub border_intensity: f32,
    /// Solve border tiers against wider contrast floors, putting component
    /// outlines on WCAG's 3:1 non-text floor.
    #[serde(default)]
    pub high_contrast: bool,
    /// macOS-only, opt-in: move back and forward between tasks with a
    /// three-finger horizontal trackpad swipe.
    #[serde(default)]
    pub three_finger_swipe_navigation: bool,
    #[serde(default)]
    pub shortcut_selects_no_project: bool,
    /// Whether holding the shortcut modifier tags the sidebar's first tasks
    /// with their ⌘n chords. The chords keep working with the tags off.
    #[serde(default = "default_sidebar_shortcut_tags")]
    pub sidebar_shortcut_tags: bool,
    /// Whether a task's unsent composer draft shows on its own line under
    /// the sidebar row's title.
    #[serde(default)]
    pub sidebar_composer_drafts: bool,
    /// Show purpose and queue headers for Boss employees in the sidebar.
    #[serde(default = "default_enabled")]
    pub sidebar_employee_groups: bool,
    /// Attach a project reference to the Boss draft with the New Task shortcut.
    #[serde(default)]
    pub boss_project_context_shortcut: bool,
    #[serde(default)]
    pub boss_unread_modal: bool,
    /// Whether the composer's Enter chords are swapped: Enter steers into
    /// the running turn and ⌘⏎ submits the draft.
    #[serde(default)]
    pub composer_enter_steers: bool,
    /// Enable sending and navigating when a paste ends with the configured word.
    #[serde(default)]
    pub composer_paste_submit_enabled: bool,
    #[serde(default = "default_composer_paste_submit_word")]
    pub composer_paste_submit_word: String,
    /// Whether sending a prompt leaves a scrolled-up transcript where the
    /// reader left it instead of jumping to the new message.
    #[serde(default)]
    pub transcript_keep_scroll_on_send: bool,
    #[serde(default)]
    pub tool_call_visibility: ToolCallVisibility,
    /// Place sent prompts at the transcript tail without reserving a viewport.
    #[serde(default)]
    pub transcript_compact_on_send: bool,
    /// Whether the desktop composer shows its local Whistle dictation control.
    #[serde(default = "default_dictation_enabled")]
    pub composer_dictation_enabled: bool,
    /// Opt in to local composer dictation from Settings → Experiments.
    #[serde(default)]
    pub composer_dictation_experiment_enabled: bool,
    /// The color the sidebar's draft preview line wears.
    #[serde(default)]
    pub sidebar_draft_preview_color: SidebarDraftPreviewColor,
    /// Days without a reply before a session groups as dormant; `None`
    /// disables auto-dormancy.
    #[serde(default = "default_dormant_after_days")]
    pub dormant_after_days: Option<u32>,
    /// Local hour at which Today and Yesterday roll over in the sidebar (0–6).
    #[serde(default = "default_sidebar_day_start_hour")]
    pub sidebar_day_start_hour: u32,
    #[serde(default)]
    pub sidebar_group_related_tasks: bool,
    #[serde(default)]
    pub sidebar_show_landed: bool,
    /// ⌘-click (Ctrl-click on Linux and Windows) keeps opening links and
    /// file paths in the integrated terminal even while the running program
    /// reports mouse input.
    #[serde(default = "default_terminal_open_links_in_mouse_mode")]
    pub terminal_open_links_in_mouse_mode: bool,
    /// The key that opens links and file paths in the integrated terminal
    /// when clicked.
    #[serde(default)]
    pub terminal_link_modifier: TerminalLinkModifier,
    /// Finishing a text selection in the integrated terminal copies it to
    /// the clipboard.
    #[serde(default = "default_terminal_copy_on_select")]
    pub terminal_copy_on_select: bool,
    #[serde(default)]
    pub daemon_exposure: DaemonExposureSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_in_app: Option<String>,
    #[serde(default)]
    pub completion_sound_enabled: bool,
    #[serde(default)]
    pub completion_sound: CompletionSound,
    #[serde(default = "default_completion_sound_volume")]
    pub completion_sound_volume: f32,
    #[serde(default = "default_notification_enabled")]
    pub notify_turn_finished: bool,
    #[serde(default = "default_notification_enabled")]
    pub notify_waiting_input: bool,
    #[serde(default = "default_starred_completion_sound")]
    pub starred_completion_sound: bool,
    /// ⌘D prefers a starred project's seen-but-idle tasks over other
    /// projects' unseen completions.
    #[serde(default)]
    pub starred_idle_before_unseen: bool,
    /// Prefer starred projects in the idle rotation after fresh attention is drained.
    #[serde(default = "default_prefer_starred_when_nothing_unread")]
    pub prefer_starred_when_nothing_unread: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_commands: Vec<CustomCommand>,
    /// Experimental feature opt-ins from the Experiments settings page —
    /// most default on in debug builds and phase routing defaults off —
    /// plus the graduated Jev features that moved to the Jev page, which
    /// default on and gate on a configured eval backend instead. An
    /// explicit saved preference still wins either way.
    #[serde(default = "default_experiment_enabled")]
    pub big_picture_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub git_panel_enabled: bool,
    /// Experimental: the Git settings page's worktree and branch management.
    #[serde(default = "default_experiment_enabled")]
    pub git_worktree_management_enabled: bool,
    #[serde(flatten)]
    pub github: GitHubFeatures,
    #[serde(default = "default_experiment_enabled")]
    pub projects_page_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub review_queue_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub friends_enabled: bool,
    /// Experimental: starting and configuring isolated QA sessions. Defaults
    /// on in debug builds.
    #[serde(default = "default_experiment_enabled")]
    pub qa_sessions_enabled: bool,
    /// The Auto-routing experiment toggle's recorded answer — the
    /// migration input for `auto_model_routing` and the field older
    /// builds still read. Resolved reads go through
    /// [`PersistedState::auto_model_routing`].
    #[serde(default = "default_enabled")]
    pub model_router_enabled: bool,
    /// How the model picker's Auto route behaves; `None` predates the
    /// tri-state and resolves through `model_router_enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_model_routing: Option<AutoModelRouting>,
    #[serde(default = "default_enabled")]
    pub status_markers_enabled: bool,
    #[serde(default = "default_enabled")]
    pub action_predictions_enabled: bool,
    /// "Move fast, break things": momentum picks clear an easier suggestion
    /// gate. App-owned; suggestion chips only, never automatic runs.
    #[serde(default)]
    pub move_fast_break_things: bool,
    /// Customized text for stable suggested-prompt action ids.
    #[serde(default)]
    pub suggested_prompts: BTreeMap<String, String>,
    #[serde(default)]
    pub suggested_prompt_labels: BTreeMap<String, String>,
    #[serde(default)]
    pub suggested_prompt_conditions: BTreeMap<String, String>,
    #[serde(default)]
    pub automatic_suggested_actions: BTreeMap<String, u8>,
    /// Suggested-action ids switched off in Settings — they cannot surface
    /// as chips or run automatically.
    #[serde(default)]
    pub disabled_suggested_actions: BTreeSet<String>,
    #[serde(default)]
    pub phase_routing_enabled: bool,
    /// Allow Jev to rewrite automatic task titles. Off by default.
    #[serde(default)]
    pub title_rewrites_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub automations_enabled: bool,
    #[serde(default = "default_experiment_enabled")]
    pub sidebar_dock_enabled: bool,
    /// Experimental: the "Go fast" reader that plays Markdown prose one
    /// word at a time. Defaults on in debug builds.
    #[serde(default = "default_experiment_enabled")]
    pub speed_reader_enabled: bool,
    #[serde(default)]
    pub guided_reading_enabled: bool,
    #[serde(default = "default_guided_reading_fixation")]
    pub guided_reading_fixation: u8,
    #[serde(default = "default_guided_reading_saccade")]
    pub guided_reading_saccade: u8,
    #[serde(default = "default_guided_reading_opacity")]
    pub guided_reading_opacity: u8,
    /// Experimental: landing on a task whose latest reply is long speaks a
    /// ~45-second "what happened / what you decide" briefing. App-owned —
    /// the audio plays on this client and the calls ride the gateway
    /// credential below, so the daemon never sees either.
    #[serde(default = "default_experiment_enabled")]
    pub voice_briefing_enabled: bool,
    /// Experimental: the composer's VS button opens a dictation scratchpad
    /// that transcribes mic audio into a sendable message. App-owned like
    /// the briefing — capture and playback never reach the daemon. Off by
    /// default, including debug builds.
    #[serde(default)]
    pub voice_scratchpad_enabled: bool,
    /// Experimental: hold ⌥Space to dictate one VoicePad paragraph
    /// without opening the panel. App-owned like the scratchpad; inert
    /// while `voice_scratchpad_enabled` is off. Off by default.
    #[serde(default)]
    pub press_to_talk_enabled: bool,
    /// Which engine transcribes VoicePad dictation and press-to-talk
    /// holds — see the AppSettings twin.
    #[serde(default)]
    pub voice_transcription_backend: VoiceTranscriptionBackend,
    /// Double-clicking the blank transcript margins toggles an open VoicePad.
    #[serde(default)]
    pub voice_scratchpad_margin_double_click_enabled: bool,
    /// The pinned microphone's CoreAudio device UID — empty follows the
    /// system default input. App-owned like the scratchpad.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_input_device_uid: String,
    /// AI Gateway bearer the briefing's summarize and speech calls share.
    /// App-local like the remote-host tokens.
    /// Legacy briefing credential — migrates into the daemon's inference
    /// secret store at launch; see the AppSettings twin.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_gateway_key: String,
    #[serde(default = "default_voice_briefing_provider")]
    pub voice_briefing_provider: waku_protocol::inference::InferenceProvider,
    /// Gateway chat model that writes the spoken transcript.
    #[serde(default = "default_voice_briefing_summary_model")]
    pub voice_briefing_summary_model: String,
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_summary_custom: bool,
    #[serde(default)]
    pub voice_briefing_tts_model: VoiceBriefingTtsModel,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_tts_custom_model: String,
    /// Voice overrides keyed by the built-in model slug, or `custom` for the custom model.
    /// Missing entries retain the model's default voice.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voice_briefing_tts_voices: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_phonon_voice: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_summary_instructions: String,
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_summary_instructions_full_prompt: bool,
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_autoplay: bool,
    /// Prepare summaries and one audio clip while a chat is away —
    /// subordinate to `voice_briefing_autoplay`; see the AppSettings twin.
    #[serde(default = "default_voice_briefing_eager")]
    pub voice_briefing_eager: bool,
    /// Relative briefing playback volume, from silence (0) to full volume (1).
    #[serde(default = "default_completion_sound_volume")]
    pub voice_briefing_volume: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_briefing_sleep_window: Option<VoiceBriefingSleepWindow>,
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub voice_briefing_gate_enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_briefing_gate_instructions: String,
    /// Whether the user has confirmed the Experiments page's warning
    /// interstitial. Gates the page's toggles, not the flags themselves —
    /// an experiment already on stays on.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub experiments_warning_acknowledged: bool,
    /// Saved remote daemons connected alongside the local one; app-owned,
    /// persisted through `app_settings`/`apply_app_settings`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_hosts: Vec<RemoteHost>,
    #[serde(default = "default_sidebar_visibility")]
    pub sidebar_visible: bool,
    #[serde(default = "default_right_panel_visibility")]
    pub right_panel_visible: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default)]
    pub sidebar_grouping: SidebarGrouping,
    #[serde(default)]
    pub sidebar_ordering: SidebarOrdering,
    #[serde(default)]
    pub sidebar_project_ordering: SidebarProjectOrdering,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidebar_project_order: Vec<SidebarProjectOrderEntry>,
    /// Sidebar sections the user folded, kept sorted for stable file bytes.
    /// Deliberately not `skip_serializing_if`: an empty list means "expanded
    /// everything", which must not fall back to the launch defaults.
    #[serde(default = "default_sidebar_collapsed_groups")]
    pub sidebar_collapsed_groups: Vec<PersistedSidebarGroup>,
    #[serde(default)]
    pub sidebar_errands_initialized: bool,
    /// Expired employees the user archived out of the sidebar listing —
    /// see the AppState twin. The brain page's roster is unaffected.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub sidebar_archived_employees: BTreeSet<Uuid>,
    #[serde(default = "default_right_panel_width")]
    pub right_panel_width: f32,
    #[serde(default = "default_right_panel_width")]
    pub boss_deliverable_width: f32,
    /// The Git panel shares the right panel's slot but remembers its own
    /// width.
    #[serde(default = "default_git_panel_width")]
    pub git_panel_width: f32,
    /// Height of the Git panel's top region — the commit box, or an open
    /// commit's file tree — split from the commit log by a drag handle.
    #[serde(default = "default_git_panel_top_height")]
    pub git_panel_top_height: f32,
    /// Whether markdown files in the right panel open as a rendered preview
    /// instead of source. One global mode, not per file.
    #[serde(default)]
    pub markdown_preview: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_state: Option<PersistedWindowState>,
    /// Main-column back/forward history, sans terminal entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation_back: Vec<PersistedNavigationLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation_forward: Vec<PersistedNavigationLocation>,
    /// Reading position each task's transcript held when last on screen.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub transcript_scroll_positions: HashMap<Uuid, PersistedTranscriptScrollPosition>,
    pub boss_chat_seen_events: HashSet<Uuid>,
    /// Assignment reports already handled by this desktop, even if the user
    /// hasn't read them or banners were disabled. A read event needs no receipt.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub boss_chat_received_results: HashSet<Uuid>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub cleared_boss_outcomes: HashMap<Uuid, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_scroll: Option<PersistedListOffset>,
    /// The Projects page claiming the main column, if it was on screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects_page: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_page: Option<PersistedSettingsPage>,
    /// The Drafts page claiming the main column — same restore contract as
    /// `projects_page`.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub drafts_page: bool,
    /// Same for the Automations page's list. The detail pane is not
    /// persisted: it points at daemon-owned rows that may not have loaded
    /// yet at restore, so the page reopens on its list.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub automations_page: bool,
    /// The GitHub inbox claiming the main column.
    #[serde(default, skip_serializing_if = "waku_protocol::model::is_false")]
    pub inbox_open: bool,
    /// Parked right-panel state per task, plus the selected task's live one.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub right_panel_sessions: HashMap<Uuid, PersistedRightPanelState>,
    /// Open terminal records in sidebar order. Their scrollback lives in
    /// bounded sidecar files beside the app state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminals: Vec<PersistedTerminal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_terminal: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_visible_terminal: Option<Uuid>,
    /// A main-area terminal owns its own right-panel strip, like a task does.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub right_panel_terminals: HashMap<Uuid, PersistedRightPanelState>,
    /// Drafts parked from a composer via "Create draft", newest first.
    /// App-local — they persist through `AppState`, not the daemon.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_drafts: Vec<SavedDraft>,
    /// Recovery copies of offline remote sends, keyed by their message id.
    /// App-local; never shipped to the remote daemon. Incognito is excluded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_submission_drafts: Vec<SavedDraft>,
    /// Payloads a composer submitted, newest first — the "Restore recent
    /// prompt" menu's source. App-local like `saved_drafts`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_prompts: Vec<ComposerDraft>,
    #[serde(default = "default_computer_use_enabled")]
    pub computer_use_enabled: bool,
    /// Experimental opt-in gating Computer Use entirely. Daemon-owned;
    /// mirrored here so clients can render the toggle and the gated page.
    #[serde(default = "default_experiment_enabled")]
    pub computer_use_experiment_enabled: bool,
    #[serde(default)]
    pub computer_use_allowed_apps: Vec<ComputerAppGrant>,
    #[serde(default)]
    pub disabled_providers: Vec<ProviderKind>,
    #[serde(default)]
    pub provider_binary_overrides: HashMap<ProviderKind, String>,
    #[serde(default)]
    pub agent_tools_enabled: bool,
    #[serde(default = "default_agent_settings_enabled")]
    pub agent_settings_enabled: bool,
    /// Whether the daemon's host refuses sleep so remote clients stay
    /// reachable. Daemon-owned; mirrored here so clients can render the
    /// toggle.
    #[serde(default)]
    pub keep_awake: bool,
    /// The branch the daemon's review queue treats as the proposed-work
    /// train. Daemon-owned; mirrored here so the settings field can edit
    /// it. Empty resolves to `qa` daemon-side.
    #[serde(default = "default_qa_branch")]
    pub qa_branch: String,
    /// Experimental: whether sessions get named subagents injected. Daemon-
    /// owned; mirrored here so clients can render the toggle.
    #[serde(default = "default_experiment_enabled")]
    pub subagents_enabled: bool,
    /// Experimental Boss surface and daemon feature flag, mirrored from the daemon.
    #[serde(default = "default_experiment_enabled")]
    pub boss_experiment_enabled: bool,
    /// Experimental Counsel surface and daemon feature flag, mirrored from
    /// the daemon. Counsel rides on the Boss experiment — both flags must
    /// be on — and unlike Boss it defaults off in every build, development
    /// included.
    #[serde(default)]
    pub counsel_experiment_enabled: bool,
    /// Days of employee-chat history the command palette's employee-chat
    /// search reaches back. Daemon-owned; mirrored here so the palette and
    /// the settings surface read the same window. `0` hides the command.
    #[serde(default = "default_employee_chat_search_days")]
    pub employee_chat_search_days: u32,
    /// Experimental: whether cross-session composer drafts are enabled.
    /// Daemon-owned; mirrored here so clients can render the toggle.
    #[serde(default = "default_experiment_enabled")]
    pub composer_drafts_experiment_enabled: bool,
    #[serde(skip)]
    pub title_models: std::collections::BTreeMap<ProviderKind, String>,
    /// Hosted evaluation-model settings. Daemon-owned; mirrored in memory so
    /// the settings surface can read and edit it. Never written into the
    /// client's own state — the credential-bearing document is the daemon's
    /// `settings.json`.
    #[serde(skip)]
    pub eval: Option<waku_protocol::eval::EvalSettings>,
    /// The shared inference-provider section: credential status flags and
    /// non-secret provider config, daemon-owned and mirrored. Entries'
    /// `api_key` slots are write-only — a client sets one to configure a
    /// credential; the daemon stores the secret and never echoes it.
    #[serde(skip)]
    pub inference: std::collections::BTreeMap<
        waku_protocol::inference::InferenceProvider,
        waku_protocol::inference::InferenceProviderSettings,
    >,
    /// The user's class-level routing map (provider/model/effort per task
    /// class). Daemon-owned; mirrored so the Jev page can read and edit it.
    #[serde(skip)]
    pub route_classes: waku_protocol::routing::RouteClassMap,
    /// Per-provider class maps bounding mid-session model moves.
    /// Daemon-owned; mirrored so the Jev page can read and edit it.
    #[serde(skip)]
    pub provider_route_classes: waku_protocol::routing::ProviderRouteClassMap,
    /// Daemon-owned auto prompt rules, mirrored for the Jev settings editor.
    #[serde(skip)]
    pub auto_prompts: Vec<waku_protocol::auto_prompts::AutoPromptRule>,
    /// Experimental opt-in for MCP integrations. Daemon-owned; mirrored here
    /// so clients can render the pane.
    #[serde(default = "default_experiment_enabled")]
    pub integrations_enabled: bool,
    /// Experimental opt-in for the sandbox environment surface. Daemon-owned;
    /// mirrored here so clients can gate the environment choice.
    #[serde(default = "default_experiment_enabled")]
    pub sandbox_experiment_enabled: bool,
    /// Whether fresh tasks start in the Sandbox VM environment by default.
    /// Daemon-owned; mirrored here so new-task seeding can read it.
    #[serde(default)]
    pub sandbox_default_enabled: bool,
    /// Experimental opt-in for planning-session wireframes. Daemon-owned;
    /// mirrored here so clients can render the toggle and gate the emit
    /// and preview surfaces.
    #[serde(default = "default_experiment_enabled")]
    pub wireframes_experiment_enabled: bool,
    /// Daemon-owned. Enabling this only changes new, compatible launches.
    #[serde(default)]
    pub stable_runtime_experiment_enabled: bool,
    /// Connected integrations. Daemon-owned; mirrored in memory so a client
    /// `UpdateSettings` round-trips them instead of wiping the list. Writes
    /// go through the integration commands.
    #[serde(skip)]
    pub integrations: Vec<waku_protocol::integrations::IntegrationSetting>,
    /// The local proxy bearer. Daemon-owned; mirrored only so it survives a
    /// client `UpdateSettings` round-trip.
    #[serde(skip)]
    pub integrations_proxy_token: String,
    /// User-declared MCP servers. Daemon-owned; mirrored so clients render
    /// the Integrations page and `UpdateSettings` round-trips the list —
    /// writes go through that same whole-document save.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<waku_protocol::integrations::McpServerSetting>,
    /// Idle-runtime eviction timeout. Daemon-owned; mirrored only so it
    /// survives a client `UpdateSettings` round-trip.
    #[serde(skip)]
    pub runtime_idle_timeout_secs: Option<u64>,
    #[serde(skip)]
    pub agent_memory_limit_mb: Option<u64>,
    #[serde(skip)]
    daemon_settings_extra: BTreeMap<String, serde_json::Value>,
    #[serde(skip)]
    dirty_sessions: HashSet<Uuid>,
}

/// A transcript [`PersistedState::trim_idle_transcripts`] released: which
/// session was skeletonized and which ids its detail keyed, so caches that
/// outlive the session's turn on screen — parsed markdown is the big one —
/// can drop their matching entries.
#[derive(Debug, Default)]
pub struct ReleasedTranscript {
    pub session_id: Uuid,
    pub message_ids: Vec<Uuid>,
    pub activity_ids: Vec<Uuid>,
}

/// Boss Chat and delegated work keep their settings on the session itself.
pub fn updates_new_task_defaults(session: &AgentSession) -> bool {
    !session.agent_created && !session.boss_managed
}

impl PersistedState {
    pub fn session_mut(&mut self, id: Uuid) -> Option<&mut AgentSession> {
        let session = self.sessions.iter_mut().find(|session| session.id == id)?;
        self.dirty_sessions.insert(id);
        Some(session)
    }

    /// The terminal's effective text size — its own once it differs from
    /// `code_font_size`, the code size while they match.
    pub fn terminal_font_size(&self) -> f32 {
        self.terminal_font_size.unwrap_or(self.code_font_size)
    }

    pub fn mark_session_dirty(&mut self, id: Uuid) {
        self.dirty_sessions.insert(id);
    }

    pub fn push_session(&mut self, session: AgentSession) {
        self.dirty_sessions.insert(session.id);
        self.sessions.push(session);
    }

    /// Frees the resident transcripts of hydrated sessions that are persisted,
    /// unmodified, and not among the newest `keep` by `updated_at`.
    ///
    /// Hydration is a cache: a released session reloads through
    /// `hydrate_session` on the next selection, so the app keeps only a
    /// recency window resident instead of every transcript it has ever
    /// fetched. Pinned sessions and dirty sessions (unsaved work) are never
    /// released.
    ///
    /// Returns what was dropped so the caller can evict the released
    /// messages' render caches too.
    pub fn trim_idle_transcripts(
        &mut self,
        pinned: &HashSet<Uuid>,
        keep: usize,
    ) -> Vec<ReleasedTranscript> {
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
            return Vec::new();
        }
        // Newest by `updated_at` first; stable order keeps ties deterministic.
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        candidates
            .into_iter()
            .skip(keep)
            .map(|(index, _)| {
                let session = &mut self.sessions[index];
                let released = ReleasedTranscript {
                    session_id: session.id,
                    message_ids: session.messages.iter().map(|message| message.id).collect(),
                    activity_ids: session
                        .transcript_blocks
                        .iter()
                        .flat_map(|block| block.activities.iter().map(|activity| activity.id))
                        .collect(),
                };
                session.release_transcript();
                released
            })
            .collect()
    }

    pub fn empty() -> Self {
        Self {
            qa_configs: HashMap::new(),
            qa_sessions: HashMap::new(),
            qa_session_ids: HashSet::new(),
            version: STATE_VERSION,
            analytics_id: Uuid::new_v4(),
            analytics_enabled: true,
            task_read_delay: TaskReadDelay::default(),
            projects: Vec::new(),
            sessions: Vec::new(),
            selected_project: None,
            selected_session: None,
            unseen_completions: HashMap::new(),
            pending_task_completion_reads: HashMap::new(),
            recent_sessions: Vec::new(),
            recent_projects: Vec::new(),
            recent_project_scripts: Vec::new(),
            mention_uses: HashMap::new(),
            mention_uses_revision: 0,
            new_task_project_uses: HashMap::new(),
            sync_branch_uses: HashMap::new(),
            sync_branch_project_uses: HashMap::new(),
            slash_command_uses: HashMap::new(),
            slash_command_uses_revision: 0,
            briefed_messages: Vec::new(),
            last_provider: ProviderKind::Codex,
            last_auto_route: false,
            last_runtime_mode: RuntimeMode::default(),
            project_runtime_modes: HashMap::new(),
            full_access_acknowledged: false,
            incognito_disclosure_acknowledged: false,
            boss_intro_dismissed: false,
            counsel_intro_dismissed: false,
            last_environment: SessionEnvironment::Local,
            last_sandboxed: false,
            last_model: None,
            last_reasoning_effort: None,
            last_service_tier: None,
            last_context_window: None,
            remembered_model_traits: Vec::new(),
            recent_model_uses: Vec::new(),
            project_workspaces: HashMap::new(),
            project_worktree_bases: HashMap::new(),
            favorite_models: Vec::new(),
            auto_favorite_position: None,
            auto_favorite_eligible: false,
            theme: ThemeSettings::default(),
            language: AppLanguage::default(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            code_font_size: DEFAULT_CODE_FONT_SIZE,
            terminal_font_size: None,
            ui_font_family: None,
            code_font_family: None,
            render_math: true,
            recent_transcript_limit: default_recent_transcript_limit(),
            show_response_token_speed: false,
            speed_reader_wpm: default_speed_reader_wpm(),
            sync_with_merge: false,
            auto_fetch_remotes: true,
            auto_resolve_in_chat: false,
            auto_resolve_land_conflicts: false,
            auto_commit_reminder_on_land: false,
            update_channel: UpdateChannel::default(),
            default_workspace: DefaultWorkspace::default(),
            new_worktree_default_branch: false,
            new_worktree_sync_default_branch: false,
            new_worktree_sync_branches: Vec::new(),
            local_workspace_accent: true,
            sidebar_transparency: default_sidebar_transparency(),
            sidebar_transparency_amount: DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT,
            thick_borders: false,
            border_intensity: DEFAULT_BORDER_INTENSITY,
            high_contrast: false,
            three_finger_swipe_navigation: false,
            shortcut_selects_no_project: false,
            sidebar_shortcut_tags: true,
            sidebar_composer_drafts: false,
            sidebar_employee_groups: true,
            boss_project_context_shortcut: false,
            boss_unread_modal: false,
            composer_enter_steers: false,
            composer_paste_submit_enabled: false,
            composer_paste_submit_word: default_composer_paste_submit_word(),
            transcript_keep_scroll_on_send: false,
            tool_call_visibility: ToolCallVisibility::default(),
            transcript_compact_on_send: false,
            composer_dictation_enabled: default_dictation_enabled(),
            composer_dictation_experiment_enabled: false,
            sidebar_draft_preview_color: SidebarDraftPreviewColor::default(),
            dormant_after_days: default_dormant_after_days(),
            sidebar_day_start_hour: DEFAULT_SIDEBAR_DAY_START_HOUR,
            sidebar_group_related_tasks: false,
            sidebar_show_landed: false,
            terminal_open_links_in_mouse_mode: true,
            terminal_link_modifier: TerminalLinkModifier::default(),
            terminal_copy_on_select: true,
            daemon_exposure: DaemonExposureSettings::default(),
            open_in_app: None,
            completion_sound_enabled: false,
            completion_sound: CompletionSound::default(),
            completion_sound_volume: DEFAULT_COMPLETION_SOUND_VOLUME,
            notify_turn_finished: default_notification_enabled(),
            notify_waiting_input: default_notification_enabled(),
            starred_completion_sound: true,
            starred_idle_before_unseen: false,
            prefer_starred_when_nothing_unread: true,
            custom_commands: Vec::new(),
            big_picture_enabled: default_experiment_enabled(),
            git_panel_enabled: default_experiment_enabled(),
            git_worktree_management_enabled: default_experiment_enabled(),
            github: GitHubFeatures::default(),
            projects_page_enabled: default_experiment_enabled(),
            review_queue_enabled: default_experiment_enabled(),
            friends_enabled: default_experiment_enabled(),
            qa_sessions_enabled: default_experiment_enabled(),
            model_router_enabled: true,
            auto_model_routing: None,
            status_markers_enabled: true,
            action_predictions_enabled: true,
            move_fast_break_things: false,
            phase_routing_enabled: false,
            title_rewrites_enabled: false,
            suggested_prompts: BTreeMap::new(),
            suggested_prompt_labels: BTreeMap::new(),
            suggested_prompt_conditions: BTreeMap::new(),
            automatic_suggested_actions: BTreeMap::new(),
            disabled_suggested_actions: BTreeSet::new(),
            automations_enabled: default_experiment_enabled(),
            sidebar_dock_enabled: default_experiment_enabled(),
            speed_reader_enabled: default_experiment_enabled(),
            guided_reading_enabled: false,
            guided_reading_fixation: default_guided_reading_fixation(),
            guided_reading_saccade: default_guided_reading_saccade(),
            guided_reading_opacity: default_guided_reading_opacity(),
            voice_briefing_enabled: default_experiment_enabled(),
            voice_scratchpad_enabled: false,
            press_to_talk_enabled: false,
            voice_transcription_backend: VoiceTranscriptionBackend::default(),
            voice_scratchpad_margin_double_click_enabled: false,
            voice_input_device_uid: String::new(),
            voice_briefing_gateway_key: String::new(),
            voice_briefing_provider: default_voice_briefing_provider(),
            voice_briefing_summary_model: default_voice_briefing_summary_model(),
            voice_briefing_summary_custom: false,
            voice_briefing_tts_model: VoiceBriefingTtsModel::default(),
            voice_briefing_tts_custom_model: String::new(),
            voice_briefing_tts_voices: BTreeMap::new(),
            voice_briefing_phonon_voice: String::new(),
            voice_briefing_summary_instructions: String::new(),
            voice_briefing_summary_instructions_full_prompt: false,
            voice_briefing_autoplay: false,
            voice_briefing_eager: default_voice_briefing_eager(),
            voice_briefing_volume: DEFAULT_COMPLETION_SOUND_VOLUME,
            voice_briefing_sleep_window: None,
            voice_briefing_gate_enabled: false,
            voice_briefing_gate_instructions: String::new(),
            experiments_warning_acknowledged: false,
            remote_hosts: Vec::new(),
            sidebar_visible: true,
            right_panel_visible: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_grouping: SidebarGrouping::Date,
            sidebar_ordering: SidebarOrdering::LastUpdated,
            sidebar_project_ordering: SidebarProjectOrdering::Recent,
            sidebar_project_order: Vec::new(),
            sidebar_collapsed_groups: default_sidebar_collapsed_groups(),
            sidebar_errands_initialized: true,
            sidebar_archived_employees: BTreeSet::new(),
            right_panel_width: DEFAULT_RIGHT_PANEL_WIDTH,
            boss_deliverable_width: DEFAULT_RIGHT_PANEL_WIDTH,
            git_panel_width: DEFAULT_GIT_PANEL_WIDTH,
            git_panel_top_height: DEFAULT_GIT_PANEL_TOP_HEIGHT,
            markdown_preview: false,
            window_state: None,
            navigation_back: Vec::new(),
            navigation_forward: Vec::new(),
            transcript_scroll_positions: HashMap::new(),
            boss_chat_seen_events: HashSet::new(),
            boss_chat_received_results: HashSet::new(),
            cleared_boss_outcomes: HashMap::new(),
            sidebar_scroll: None,
            projects_page: None,
            settings_page: None,
            drafts_page: false,
            automations_page: false,
            inbox_open: false,
            right_panel_sessions: HashMap::new(),
            terminals: Vec::new(),
            selected_terminal: None,
            last_visible_terminal: None,
            right_panel_terminals: HashMap::new(),
            saved_drafts: Vec::new(),
            remote_submission_drafts: Vec::new(),
            recent_prompts: Vec::new(),
            computer_use_enabled: false,
            computer_use_experiment_enabled: default_experiment_enabled(),
            computer_use_allowed_apps: Vec::new(),
            disabled_providers: Vec::new(),
            provider_binary_overrides: HashMap::new(),
            agent_tools_enabled: false,
            agent_settings_enabled: true,
            keep_awake: false,
            qa_branch: default_qa_branch(),
            subagents_enabled: default_experiment_enabled(),
            boss_experiment_enabled: default_experiment_enabled(),
            counsel_experiment_enabled: false,
            employee_chat_search_days: default_employee_chat_search_days(),
            composer_drafts_experiment_enabled: default_experiment_enabled(),
            title_models: Default::default(),
            eval: None,
            inference: Default::default(),
            route_classes: Default::default(),
            provider_route_classes: Default::default(),
            auto_prompts: Vec::new(),
            integrations_enabled: default_experiment_enabled(),
            integrations: Vec::new(),
            integrations_proxy_token: String::new(),
            mcp_servers: Vec::new(),
            sandbox_experiment_enabled: default_experiment_enabled(),
            sandbox_default_enabled: false,
            wireframes_experiment_enabled: default_experiment_enabled(),
            stable_runtime_experiment_enabled: false,
            runtime_idle_timeout_secs: None,
            agent_memory_limit_mb: None,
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

    /// The remembered environment pick, resolved through the legacy
    /// `last_sandboxed` flag — read this instead of the field.
    pub fn last_environment(&self) -> SessionEnvironment {
        resolve_last_environment(self.last_environment, self.last_sandboxed)
    }

    /// Add Auto only on a transition into configured, enabled routing.
    pub fn sync_auto_favorite(&mut self) -> bool {
        let previous = (self.auto_favorite_position, self.auto_favorite_eligible);
        let eligible = self.auto_model_routing() != AutoModelRouting::Disabled
            && self
                .eval
                .as_ref()
                .is_some_and(|eval| eval.ready(&self.inference));
        if eligible && !self.auto_favorite_eligible && self.auto_favorite_position.is_none() {
            self.auto_favorite_position = Some(self.favorite_models.len());
        }
        self.auto_favorite_eligible = eligible;
        self.auto_favorite_position = self
            .auto_favorite_position
            .map(|p| p.min(self.favorite_models.len()));
        previous != (self.auto_favorite_position, self.auto_favorite_eligible)
    }

    pub fn favorite_display_index(&self, concrete_index: usize) -> usize {
        concrete_index
            + usize::from(
                self.auto_favorite_position
                    .is_some_and(|p| p <= concrete_index),
            )
    }

    pub fn favorite_concrete_index(&self, display_index: usize) -> Option<usize> {
        match self.auto_favorite_position {
            Some(p) if p == display_index => None,
            Some(p) if p < display_index => Some(display_index - 1),
            _ => Some(display_index),
        }
    }

    /// Reorder the combined list without manufacturing a provider/model for Auto.
    pub fn move_model_favorite(&mut self, from: usize, to: usize) {
        let total = self.favorite_models.len() + usize::from(self.auto_favorite_position.is_some());
        if from == to || from >= total || to >= total {
            return;
        }
        if self.auto_favorite_position == Some(from) {
            self.auto_favorite_position = Some(to);
        } else {
            let Some(index) = self.favorite_concrete_index(from) else {
                return;
            };
            let favorite = self.favorite_models.remove(index);
            if let Some(position) = self.auto_favorite_position.as_mut() {
                if from < *position {
                    *position -= 1;
                }
                if to <= *position {
                    *position += 1;
                }
            }
            let index = self.favorite_concrete_index(to).unwrap_or(to);
            self.favorite_models
                .insert(index.min(self.favorite_models.len()), favorite);
        }
    }

    /// The effective Auto-routing mode — read this instead of the fields.
    /// `auto_model_routing` answers once set; before the tri-state existed
    /// the experiment toggle did, where a recorded `false` was an opt-out.
    pub fn auto_model_routing(&self) -> AutoModelRouting {
        self.auto_model_routing
            .unwrap_or(if self.model_router_enabled {
                AutoModelRouting::ShowInModelPicker
            } else {
                AutoModelRouting::Disabled
            })
    }

    pub fn new_session(&self, project_id: Uuid, provider: ProviderKind) -> AgentSession {
        let mut session = AgentSession::new(project_id, provider);
        session.runtime_mode = self.runtime_mode_for_project(project_id);
        session.environment = if !self.sandbox_experiment_enabled {
            SessionEnvironment::Local
        } else if self.sandbox_default_enabled {
            // The daemon pref arms the Sandbox VM for a fresh task even
            // when the picked provider cannot run there yet — the
            // environment menu explains the failure.
            SessionEnvironment::Sandbox
        } else {
            match self.last_environment() {
                SessionEnvironment::Cloud if provider.supports_cloud() => SessionEnvironment::Cloud,
                SessionEnvironment::Cloud => SessionEnvironment::Local,
                remembered => remembered,
            }
        };
        // An Auto pick carries to the next draft like the provider/model do;
        // the seeded provider/model stay as the route's last-used hint.
        // Forced routing makes every fresh draft Auto regardless.
        session.auto_route = match self.auto_model_routing() {
            AutoModelRouting::Disabled => false,
            AutoModelRouting::ShowInModelPicker => self.last_auto_route,
            AutoModelRouting::DefaultModel => true,
        };
        if provider == self.last_provider {
            session.model.clone_from(&self.last_model);
            session
                .reasoning_effort
                .clone_from(&self.last_reasoning_effort);
            session.service_tier.clone_from(&self.last_service_tier);
            session.context_window.clone_from(&self.last_context_window);
        }
        session.workspace = self.workspace_for_new_session(project_id);
        session
    }

    pub fn runtime_mode_for_project(&self, project_id: Uuid) -> RuntimeMode {
        self.project_runtime_modes
            .get(&project_id)
            .copied()
            .unwrap_or(self.last_runtime_mode)
    }

    pub fn remember_project_runtime_mode(&mut self, project_id: Uuid, mode: RuntimeMode) -> bool {
        if self.project_runtime_modes.get(&project_id) == Some(&mode) {
            return false;
        }
        self.project_runtime_modes.insert(project_id, mode);
        true
    }

    /// Records the workspace mode used to start a task in `project_id`; the
    /// project's next fresh task reopens with it. A materialized `Worktree`
    /// is the result of a choice, not a choice, so it is never stored. A
    /// picked base branch lands in `project_worktree_bases`, where choosing
    /// Local later cannot erase it.
    pub fn remember_workspace(&mut self, project_id: Uuid, workspace: &SessionWorkspace) {
        match workspace {
            SessionWorkspace::Local | SessionWorkspace::NewWorktree { .. } => {
                self.project_workspaces
                    .insert(project_id, workspace.clone());
            }
            SessionWorkspace::Worktree { .. } => {}
        }
        if let SessionWorkspace::NewWorktree {
            base_branch: Some(base),
        } = workspace
        {
            self.project_worktree_bases.insert(project_id, base.clone());
        }
    }

    /// Base branch a planned worktree in `project_id` reopens with, when one
    /// was picked before. `new_worktree_default_branch` keeps the
    /// repository's default branch in charge, so a remembered base does not
    /// apply while it is on.
    pub fn remembered_base_branch(&self, project_id: Uuid) -> Option<String> {
        if self.new_worktree_default_branch {
            return None;
        }
        self.project_worktree_bases.get(&project_id).cloned()
    }

    /// The workspace mode a fresh draft for `project_id` opens with — the
    /// `default_workspace` setting, which `LastUsed` resolves to the mode
    /// last chosen for the project. Projectless and unknown projects stay
    /// local: they have no repository to fork a worktree from.
    pub fn workspace_for_new_session(&self, project_id: Uuid) -> SessionWorkspace {
        let has_repository = self
            .projects
            .iter()
            .any(|project| project.id == project_id && !project.is_projectless());
        if !has_repository {
            return SessionWorkspace::Local;
        }
        let worktree = || SessionWorkspace::NewWorktree {
            // `None` resolves the repository's default branch on the
            // daemon; `new_worktree_default_branch` empties the remembered
            // base so a fresh task always forks from it.
            base_branch: self.remembered_base_branch(project_id),
        };
        match self.default_workspace {
            DefaultWorkspace::Local => SessionWorkspace::Local,
            DefaultWorkspace::NewWorktree => worktree(),
            DefaultWorkspace::LastUsed => match self.project_workspaces.get(&project_id) {
                Some(SessionWorkspace::NewWorktree { .. }) => worktree(),
                Some(SessionWorkspace::Local) | None => SessionWorkspace::Local,
                Some(SessionWorkspace::Worktree { .. }) => SessionWorkspace::Local,
            },
        }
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
        remembered_model_traits_for(&self.remembered_model_traits, provider, model)
    }

    /// Every remembered triple, for callers that must look up a model they
    /// do not know yet — a routed start resolves its target off-thread.
    pub fn remembered_model_traits(&self) -> &[RememberedModelTraits] {
        &self.remembered_model_traits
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
                used_at: waku_protocol::model::unix_time(),
            },
        );
        self.recent_model_uses.truncate(RECENT_MODEL_USES_LIMIT);
    }

    pub fn record_new_task_project_pick(&mut self, project_id: Uuid, now: u64) {
        let usage = self.new_task_project_uses.entry(project_id).or_default();
        usage.record(now);
    }

    pub fn new_task_project_score(&self, project_id: Uuid, now: u64) -> f64 {
        self.new_task_project_uses
            .get(&project_id)
            .map_or(0.0, |usage| usage.score_at(now))
    }

    /// Count an accepted mention without wrapping a frequently used entry.
    pub fn record_mention_use(&mut self, project_id: Uuid, key: String) {
        let count = self
            .mention_uses
            .entry(project_id)
            .or_default()
            .entry(key)
            .or_default();
        *count = count.saturating_add(1);
        self.mention_uses_revision = self.mention_uses_revision.wrapping_add(1);
    }

    pub fn record_project_access(&mut self, project_id: Uuid) {
        if self
            .projects
            .iter()
            .any(|project| project.id == project_id && project.is_projectless())
        {
            return;
        }
        self.recent_projects.retain(|id| *id != project_id);
        self.recent_projects.insert(0, project_id);
    }

    /// Records a script run, moving its project-scoped key to the front.
    pub fn record_project_script_use(&mut self, project_id: Uuid, key: &str) {
        self.recent_project_scripts
            .retain(|script| script.project_id != project_id || script.key != key);
        self.recent_project_scripts.insert(
            0,
            RecentProjectScript {
                project_id,
                key: key.to_owned(),
            },
        );
        self.recent_project_scripts.truncate(128);
    }

    /// Rank of this project-scoped script, with lower ranks being more recent.
    pub fn recent_project_script_rank(&self, project_id: Uuid, key: &str) -> Option<usize> {
        self.recent_project_scripts
            .iter()
            .position(|script| script.project_id == project_id && script.key == key)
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

    pub fn daemon_settings(&self) -> DaemonSettings {
        DaemonSettings {
            computer_use_enabled: self.computer_use_enabled,
            computer_use_experiment_enabled: self.computer_use_experiment_enabled,
            computer_use_allowed_apps: self.computer_use_allowed_apps.clone(),
            disabled_providers: self.disabled_providers.clone(),
            provider_binary_overrides: self.provider_binary_overrides.clone(),
            agent_tools_enabled: self.agent_tools_enabled,
            agent_settings_enabled: self.agent_settings_enabled,
            keep_awake: self.keep_awake,
            qa_branch: self.qa_branch.clone(),
            subagents_enabled: self.subagents_enabled,
            boss_experiment_enabled: self.boss_experiment_enabled,
            counsel_experiment_enabled: self.counsel_experiment_enabled,
            employee_chat_search_days: self.employee_chat_search_days,
            composer_drafts_experiment_enabled: self.composer_drafts_experiment_enabled,
            title_models: self.title_models.clone(),
            custom_commands: self.custom_commands.clone(),
            eval: self.eval.clone(),
            inference: self.inference.clone(),
            route_classes: self.route_classes.clone(),
            provider_route_classes: self.provider_route_classes.clone(),
            auto_prompts: self.auto_prompts.clone(),
            integrations_enabled: self.integrations_enabled,
            integrations: self.integrations.clone(),
            integrations_proxy_token: self.integrations_proxy_token.clone(),
            mcp_servers: self.mcp_servers.clone(),
            sandbox_experiment_enabled: self.sandbox_experiment_enabled,
            sandbox_default_enabled: self.sandbox_default_enabled,
            wireframes_experiment_enabled: self.wireframes_experiment_enabled,
            stable_runtime_experiment_enabled: self.stable_runtime_experiment_enabled,
            runtime_idle_timeout_secs: self.runtime_idle_timeout_secs,
            agent_memory_limit_mb: self.agent_memory_limit_mb,
            extra: self.daemon_settings_extra.clone(),
        }
    }

    /// Merge the daemon's settings document into this state. Custom commands
    /// move with it: they are daemon-owned, so whatever the document carries
    /// replaces the local mirror — including an empty list after another
    /// client or an agent removed the last one.
    pub fn apply_daemon_settings(&mut self, settings: DaemonSettings) {
        self.computer_use_enabled = settings.computer_use_enabled;
        self.computer_use_experiment_enabled = settings.computer_use_experiment_enabled;
        self.computer_use_allowed_apps = settings.computer_use_allowed_apps;
        self.disabled_providers = settings.disabled_providers;
        self.provider_binary_overrides = settings.provider_binary_overrides;
        self.agent_tools_enabled = settings.agent_tools_enabled;
        self.agent_settings_enabled = settings.agent_settings_enabled;
        self.keep_awake = settings.keep_awake;
        self.qa_branch = settings.qa_branch;
        self.subagents_enabled = settings.subagents_enabled;
        self.boss_experiment_enabled = settings.boss_experiment_enabled;
        self.counsel_experiment_enabled = settings.counsel_experiment_enabled;
        self.employee_chat_search_days = settings.employee_chat_search_days;
        self.composer_drafts_experiment_enabled = settings.composer_drafts_experiment_enabled;
        self.title_models = settings.title_models;
        self.custom_commands = settings.custom_commands;
        self.eval = settings.eval;
        self.inference = settings.inference;
        self.route_classes = settings.route_classes;
        self.provider_route_classes = settings.provider_route_classes;
        self.auto_prompts = settings.auto_prompts;
        self.integrations_enabled = settings.integrations_enabled;
        self.integrations = settings.integrations;
        self.integrations_proxy_token = settings.integrations_proxy_token;
        self.mcp_servers = settings.mcp_servers;
        self.sandbox_experiment_enabled = settings.sandbox_experiment_enabled;
        self.sandbox_default_enabled = settings.sandbox_default_enabled;
        self.wireframes_experiment_enabled = settings.wireframes_experiment_enabled;
        self.stable_runtime_experiment_enabled = settings.stable_runtime_experiment_enabled;
        self.runtime_idle_timeout_secs = settings.runtime_idle_timeout_secs;
        self.agent_memory_limit_mb = settings.agent_memory_limit_mb;
        self.daemon_settings_extra = settings.extra;
    }

    fn app_settings(&self) -> AppSettings {
        AppSettings {
            analytics_enabled: self.analytics_enabled,
            task_read_delay: self.task_read_delay,
            favorite_models: self.favorite_models.clone(),
            auto_favorite_position: self.auto_favorite_position,
            auto_favorite_eligible: self.auto_favorite_eligible,
            theme: self.theme,
            language: self.language,
            ui_font_size: self.ui_font_size,
            code_font_size: self.code_font_size,
            terminal_font_size: self.terminal_font_size,
            ui_font_family: self.ui_font_family.clone(),
            code_font_family: self.code_font_family.clone(),
            render_math: self.render_math,
            recent_transcript_limit: self.recent_transcript_limit,
            show_response_token_speed: self.show_response_token_speed,
            speed_reader_wpm: self.speed_reader_wpm,
            sync_with_merge: self.sync_with_merge,
            auto_fetch_remotes: self.auto_fetch_remotes,
            auto_resolve_in_chat: self.auto_resolve_in_chat,
            auto_resolve_land_conflicts: self.auto_resolve_land_conflicts,
            auto_commit_reminder_on_land: self.auto_commit_reminder_on_land,
            update_channel: self.update_channel,
            default_workspace: self.default_workspace,
            new_worktree_default_branch: self.new_worktree_default_branch,
            new_worktree_sync_default_branch: self.new_worktree_sync_default_branch,
            new_worktree_sync_branches: self.new_worktree_sync_branches.clone(),
            local_workspace_accent: self.local_workspace_accent,
            sidebar_transparency: self.sidebar_transparency,
            sidebar_transparency_amount: self.sidebar_transparency_amount,
            thick_borders: self.thick_borders,
            border_intensity: self.border_intensity,
            high_contrast: self.high_contrast,
            three_finger_swipe_navigation: self.three_finger_swipe_navigation,
            shortcut_selects_no_project: self.shortcut_selects_no_project,
            sidebar_shortcut_tags: self.sidebar_shortcut_tags,
            sidebar_composer_drafts: self.sidebar_composer_drafts,
            sidebar_employee_groups: self.sidebar_employee_groups,
            boss_project_context_shortcut: self.boss_project_context_shortcut,
            boss_unread_modal: self.boss_unread_modal,
            composer_enter_steers: self.composer_enter_steers,
            composer_paste_submit_enabled: self.composer_paste_submit_enabled,
            composer_paste_submit_word: self.composer_paste_submit_word.clone(),
            transcript_keep_scroll_on_send: self.transcript_keep_scroll_on_send,
            tool_call_visibility: self.tool_call_visibility,
            transcript_compact_on_send: self.transcript_compact_on_send,
            composer_dictation_enabled: self.composer_dictation_enabled,
            composer_dictation_experiment_enabled: self.composer_dictation_experiment_enabled,
            sidebar_draft_preview_color: self.sidebar_draft_preview_color,
            dormant_after_days: self.dormant_after_days,
            sidebar_day_start_hour: self.sidebar_day_start_hour.min(6),
            sidebar_group_related_tasks: self.sidebar_group_related_tasks,
            sidebar_show_landed: self.sidebar_show_landed,
            terminal_open_links_in_mouse_mode: self.terminal_open_links_in_mouse_mode,
            terminal_link_modifier: self.terminal_link_modifier,
            terminal_copy_on_select: self.terminal_copy_on_select,
            daemon_exposure: self.daemon_exposure.clone(),
            open_in_app: self.open_in_app.clone(),
            completion_sound_enabled: self.completion_sound_enabled,
            completion_sound: self.completion_sound,
            completion_sound_volume: self.completion_sound_volume,
            notify_turn_finished: self.notify_turn_finished,
            notify_waiting_input: self.notify_waiting_input,
            starred_completion_sound: self.starred_completion_sound,
            starred_idle_before_unseen: self.starred_idle_before_unseen,
            prefer_starred_when_nothing_unread: self.prefer_starred_when_nothing_unread,
            custom_commands: self.custom_commands.clone(),
            big_picture_enabled: self.big_picture_enabled,
            git_panel_enabled: self.git_panel_enabled,
            git_worktree_management_enabled: self.git_worktree_management_enabled,
            github: self.github,
            projects_page_enabled: self.projects_page_enabled,
            review_queue_enabled: self.review_queue_enabled,
            friends_enabled: self.friends_enabled,
            qa_sessions_enabled: self.qa_sessions_enabled,
            // The legacy flag mirrors the resolved mode so downgraded
            // builds keep the same routing behavior.
            model_router_enabled: self.auto_model_routing() != AutoModelRouting::Disabled,
            auto_model_routing: self.auto_model_routing,
            status_markers_enabled: self.status_markers_enabled,
            action_predictions_enabled: self.action_predictions_enabled,
            move_fast_break_things: self.move_fast_break_things,
            phase_routing_enabled: self.phase_routing_enabled,
            title_rewrites_enabled: self.title_rewrites_enabled,
            suggested_prompts: self.suggested_prompts.clone(),
            suggested_prompt_labels: self.suggested_prompt_labels.clone(),
            suggested_prompt_conditions: self.suggested_prompt_conditions.clone(),
            automatic_suggested_actions: self.automatic_suggested_actions.clone(),
            disabled_suggested_actions: self.disabled_suggested_actions.clone(),
            automations_enabled: self.automations_enabled,
            sidebar_dock_enabled: self.sidebar_dock_enabled,
            speed_reader_enabled: self.speed_reader_enabled,
            guided_reading_enabled: self.guided_reading_enabled,
            guided_reading_fixation: self.guided_reading_fixation,
            guided_reading_saccade: self.guided_reading_saccade,
            guided_reading_opacity: self.guided_reading_opacity,
            voice_briefing_enabled: self.voice_briefing_enabled,
            voice_scratchpad_enabled: self.voice_scratchpad_enabled,
            press_to_talk_enabled: self.press_to_talk_enabled,
            voice_transcription_backend: self.voice_transcription_backend,
            voice_scratchpad_margin_double_click_enabled: self
                .voice_scratchpad_margin_double_click_enabled,
            voice_input_device_uid: self.voice_input_device_uid.clone(),
            voice_briefing_gateway_key: self.voice_briefing_gateway_key.clone(),
            voice_briefing_provider: self.voice_briefing_provider,
            voice_briefing_summary_model: self.voice_briefing_summary_model.clone(),
            voice_briefing_summary_custom: self.voice_briefing_summary_custom,
            voice_briefing_tts_model: self.voice_briefing_tts_model,
            voice_briefing_tts_custom_model: self.voice_briefing_tts_custom_model.clone(),
            voice_briefing_tts_voices: self.voice_briefing_tts_voices.clone(),
            voice_briefing_phonon_voice: self.voice_briefing_phonon_voice.clone(),
            voice_briefing_summary_instructions: self.voice_briefing_summary_instructions.clone(),
            voice_briefing_summary_instructions_full_prompt: self
                .voice_briefing_summary_instructions_full_prompt,
            voice_briefing_autoplay: self.voice_briefing_autoplay,
            voice_briefing_eager: self.voice_briefing_eager,
            voice_briefing_volume: self.voice_briefing_volume,
            voice_briefing_sleep_window: self.voice_briefing_sleep_window,
            voice_briefing_gate_enabled: self.voice_briefing_gate_enabled,
            voice_briefing_gate_instructions: self.voice_briefing_gate_instructions.clone(),
            remote_hosts: self.remote_hosts.clone(),
        }
    }

    fn app_state(&self) -> AppState {
        AppState {
            qa_configs: self.qa_configs.clone(),
            qa_sessions: self.qa_sessions.clone(),
            qa_session_ids: self.qa_session_ids.clone(),
            app_state_version: APP_STATE_VERSION,
            analytics_id: self.analytics_id,
            selected_project: self.selected_project,
            selected_session: self.persistable_selected_session(),
            unseen_completions: self.unseen_completions.clone(),
            pending_task_completion_reads: self.pending_task_completion_reads.clone(),
            recent_sessions: self.recent_sessions.clone(),
            recent_projects: self.recent_projects.clone(),
            recent_project_scripts: self.recent_project_scripts.clone(),
            mention_uses: self.mention_uses.clone(),
            new_task_project_uses: self.new_task_project_uses.clone(),
            sync_branch_uses: self.sync_branch_uses.clone(),
            sync_branch_project_uses: self.sync_branch_project_uses.clone(),
            slash_command_uses: self.slash_command_uses.clone(),
            briefed_messages: self.briefed_messages.clone(),
            last_provider: self.last_provider,
            last_auto_route: self.last_auto_route,
            last_runtime_mode: self.last_runtime_mode,
            project_runtime_modes: self.project_runtime_modes.clone(),
            full_access_acknowledged: self.full_access_acknowledged,
            incognito_disclosure_acknowledged: self.incognito_disclosure_acknowledged,
            boss_intro_dismissed: self.boss_intro_dismissed,
            counsel_intro_dismissed: self.counsel_intro_dismissed,
            last_environment: self.last_environment(),
            last_sandboxed: false,
            last_model: self.last_model.clone(),
            last_reasoning_effort: self.last_reasoning_effort.clone(),
            last_service_tier: self.last_service_tier.clone(),
            last_context_window: self.last_context_window.clone(),
            remembered_model_traits: self.remembered_model_traits.clone(),
            recent_model_uses: self.recent_model_uses.clone(),
            project_workspaces: self.project_workspaces.clone(),
            project_worktree_bases: self.project_worktree_bases.clone(),
            sidebar_visible: self.sidebar_visible,
            right_panel_visible: self.right_panel_visible,
            git_panel_visible: false,
            sidebar_width: self.sidebar_width,
            sidebar_grouping: self.sidebar_grouping,
            sidebar_ordering: self.sidebar_ordering,
            sidebar_project_ordering: self.sidebar_project_ordering,
            sidebar_project_order: self.sidebar_project_order.clone(),
            sidebar_collapsed_groups: self.sidebar_collapsed_groups.clone(),
            sidebar_errands_initialized: true,
            sidebar_archived_employees: self.sidebar_archived_employees.clone(),
            right_panel_width: self.right_panel_width,
            boss_deliverable_width: self.boss_deliverable_width,
            git_panel_width: Some(self.git_panel_width),
            markdown_preview: self.markdown_preview,
            window_state: self.window_state,
            navigation_back: self.navigation_back.clone(),
            navigation_forward: self.navigation_forward.clone(),
            transcript_scroll_positions: self.transcript_scroll_positions.clone(),
            boss_chat_seen_events: self.boss_chat_seen_events.clone(),
            boss_chat_received_results: self.boss_chat_received_results.clone(),
            cleared_boss_outcomes: self.cleared_boss_outcomes.clone(),
            sidebar_scroll: self.sidebar_scroll,
            projects_page: self.projects_page,
            settings_page: self.settings_page,
            drafts_page: self.drafts_page,
            automations_page: self.automations_page,
            inbox_open: self.inbox_open,
            right_panel_sessions: self.right_panel_sessions.clone(),
            terminals: self.terminals.clone(),
            selected_terminal: self.selected_terminal,
            last_visible_terminal: self.last_visible_terminal,
            right_panel_terminals: self.right_panel_terminals.clone(),
            fullscreen_surface: None,
            saved_drafts: self.saved_drafts.clone(),
            remote_submission_drafts: self
                .remote_submission_drafts
                .iter()
                .filter(|draft| match draft.target {
                    ComposerDraftTarget::Session { session_id } => !self
                        .sessions
                        .iter()
                        .any(|session| session.id == session_id && session.incognito),
                    _ => true,
                })
                .cloned()
                .collect(),
            recent_prompts: self.recent_prompts.clone(),
        }
    }

    fn apply_app_settings(&mut self, settings: AppSettings) {
        self.analytics_enabled = settings.analytics_enabled;
        self.task_read_delay = settings.task_read_delay;
        self.favorite_models = settings.favorite_models;
        self.auto_favorite_position = settings.auto_favorite_position;
        self.auto_favorite_eligible = settings.auto_favorite_eligible;
        self.theme = settings.theme;
        self.language = settings.language;
        self.ui_font_size = sanitized_ui_font_size(settings.ui_font_size);
        self.code_font_size = sanitized_code_font_size(settings.code_font_size);
        self.terminal_font_size = sanitized_terminal_font_size(settings.terminal_font_size);
        // Equal means linked: a stored override matching the code size would
        // silently stop following it.
        if self.terminal_font_size == Some(self.code_font_size) {
            self.terminal_font_size = None;
        }
        self.ui_font_family = sanitized_font_family(settings.ui_font_family);
        self.code_font_family = sanitized_font_family(settings.code_font_family);
        self.render_math = settings.render_math;
        self.recent_transcript_limit = settings.recent_transcript_limit.min(100);
        self.show_response_token_speed = settings.show_response_token_speed;
        self.speed_reader_wpm = settings.speed_reader_wpm.clamp(100, 1200);
        self.sync_with_merge = settings.sync_with_merge;
        self.auto_fetch_remotes = settings.auto_fetch_remotes;
        self.auto_resolve_in_chat = settings.auto_resolve_in_chat;
        self.auto_resolve_land_conflicts = settings.auto_resolve_land_conflicts;
        self.auto_commit_reminder_on_land = settings.auto_commit_reminder_on_land;
        self.update_channel = settings.update_channel;
        self.default_workspace = settings.default_workspace;
        self.new_worktree_default_branch = settings.new_worktree_default_branch;
        self.new_worktree_sync_default_branch = settings.new_worktree_sync_default_branch;
        self.new_worktree_sync_branches = settings.new_worktree_sync_branches;
        self.local_workspace_accent = settings.local_workspace_accent;
        self.sidebar_transparency = settings.sidebar_transparency;
        self.sidebar_transparency_amount =
            sanitized_sidebar_transparency_amount(settings.sidebar_transparency_amount);
        self.thick_borders = settings.thick_borders;
        self.border_intensity = sanitized_border_intensity(settings.border_intensity);
        self.high_contrast = settings.high_contrast;
        self.three_finger_swipe_navigation = settings.three_finger_swipe_navigation;
        self.shortcut_selects_no_project = settings.shortcut_selects_no_project;
        self.sidebar_shortcut_tags = settings.sidebar_shortcut_tags;
        self.sidebar_composer_drafts = settings.sidebar_composer_drafts;
        self.sidebar_employee_groups = settings.sidebar_employee_groups;
        self.boss_project_context_shortcut = settings.boss_project_context_shortcut;
        self.boss_unread_modal = settings.boss_unread_modal;
        self.composer_enter_steers = settings.composer_enter_steers;
        self.composer_paste_submit_enabled = settings.composer_paste_submit_enabled;
        self.composer_paste_submit_word = settings.composer_paste_submit_word;
        self.transcript_keep_scroll_on_send = settings.transcript_keep_scroll_on_send;
        self.tool_call_visibility = settings.tool_call_visibility;
        self.transcript_compact_on_send = settings.transcript_compact_on_send;
        self.composer_dictation_enabled = settings.composer_dictation_enabled;
        self.composer_dictation_experiment_enabled = settings.composer_dictation_experiment_enabled;
        self.sidebar_draft_preview_color = settings.sidebar_draft_preview_color;
        self.dormant_after_days = settings.dormant_after_days;
        self.sidebar_day_start_hour = settings.sidebar_day_start_hour.min(6);
        self.sidebar_group_related_tasks = settings.sidebar_group_related_tasks;
        self.sidebar_show_landed = settings.sidebar_show_landed;
        self.terminal_open_links_in_mouse_mode = settings.terminal_open_links_in_mouse_mode;
        self.terminal_link_modifier = settings.terminal_link_modifier;
        self.terminal_copy_on_select = settings.terminal_copy_on_select;
        self.daemon_exposure = settings.daemon_exposure;
        self.open_in_app = settings.open_in_app;
        self.completion_sound_enabled = settings.completion_sound_enabled;
        self.completion_sound = settings.completion_sound;
        self.completion_sound_volume =
            sanitized_completion_sound_volume(settings.completion_sound_volume);
        self.notify_turn_finished = settings.notify_turn_finished;
        self.notify_waiting_input = settings.notify_waiting_input;
        self.starred_completion_sound = settings.starred_completion_sound;
        self.starred_idle_before_unseen = settings.starred_idle_before_unseen;
        self.prefer_starred_when_nothing_unread = settings.prefer_starred_when_nothing_unread;
        self.custom_commands = settings.custom_commands;
        self.big_picture_enabled = settings.big_picture_enabled;
        self.git_panel_enabled = settings.git_panel_enabled;
        self.git_worktree_management_enabled = settings.git_worktree_management_enabled;
        self.github = settings.github;
        self.projects_page_enabled = settings.projects_page_enabled;
        self.review_queue_enabled = settings.review_queue_enabled;
        self.friends_enabled = settings.friends_enabled;
        self.qa_sessions_enabled = settings.qa_sessions_enabled;
        self.model_router_enabled = settings.model_router_enabled;
        self.auto_model_routing = settings.auto_model_routing;
        self.status_markers_enabled = settings.status_markers_enabled;
        self.action_predictions_enabled = settings.action_predictions_enabled;
        self.move_fast_break_things = settings.move_fast_break_things;
        self.phase_routing_enabled = settings.phase_routing_enabled;
        self.title_rewrites_enabled = settings.title_rewrites_enabled;
        self.suggested_prompts = settings.suggested_prompts;
        self.suggested_prompt_labels = settings.suggested_prompt_labels;
        self.suggested_prompt_conditions = settings.suggested_prompt_conditions;
        self.automatic_suggested_actions = settings
            .automatic_suggested_actions
            .into_iter()
            .map(|(id, threshold)| (id, threshold.clamp(80, 100)))
            .collect();
        self.disabled_suggested_actions = settings.disabled_suggested_actions;
        self.automations_enabled = settings.automations_enabled;
        self.sidebar_dock_enabled = settings.sidebar_dock_enabled;
        self.speed_reader_enabled = settings.speed_reader_enabled;
        self.guided_reading_enabled = settings.guided_reading_enabled;
        self.guided_reading_fixation = settings.guided_reading_fixation.clamp(1, 5);
        // Saccade is ten-stepped; a hand-edited value snaps to the nearest
        // step so the renderer's letter distance stays honest.
        self.guided_reading_saccade =
            (settings.guided_reading_saccade.saturating_add(5) / 10 * 10).clamp(10, 50);
        self.guided_reading_opacity = settings.guided_reading_opacity.min(100);
        self.voice_briefing_enabled = settings.voice_briefing_enabled;
        self.voice_scratchpad_enabled = settings.voice_scratchpad_enabled;
        self.press_to_talk_enabled = settings.press_to_talk_enabled;
        self.voice_transcription_backend = settings.voice_transcription_backend;
        self.voice_scratchpad_margin_double_click_enabled =
            settings.voice_scratchpad_margin_double_click_enabled;
        self.voice_input_device_uid = settings.voice_input_device_uid;
        self.voice_briefing_gateway_key = settings.voice_briefing_gateway_key;
        self.voice_briefing_provider = settings.voice_briefing_provider;
        self.voice_briefing_summary_model = settings.voice_briefing_summary_model;
        self.voice_briefing_summary_custom = settings.voice_briefing_summary_custom;
        self.voice_briefing_tts_model = settings.voice_briefing_tts_model;
        self.voice_briefing_tts_custom_model = settings.voice_briefing_tts_custom_model;
        self.voice_briefing_tts_voices = settings.voice_briefing_tts_voices;
        self.voice_briefing_phonon_voice = settings.voice_briefing_phonon_voice;
        self.voice_briefing_summary_instructions = settings.voice_briefing_summary_instructions;
        self.voice_briefing_summary_instructions_full_prompt =
            settings.voice_briefing_summary_instructions_full_prompt;
        self.voice_briefing_autoplay = settings.voice_briefing_autoplay;
        self.voice_briefing_eager = settings.voice_briefing_eager;
        self.voice_briefing_volume =
            sanitized_completion_sound_volume(settings.voice_briefing_volume).min(1.0);
        self.voice_briefing_sleep_window =
            settings
                .voice_briefing_sleep_window
                .map(|window| VoiceBriefingSleepWindow {
                    start_minute: window.start_minute.min(1440),
                    end_minute: window.end_minute.min(1440),
                });
        self.voice_briefing_gate_enabled = settings.voice_briefing_gate_enabled;
        self.voice_briefing_gate_instructions = settings.voice_briefing_gate_instructions;
        self.remote_hosts = settings.remote_hosts;
    }

    fn apply_app_state(&mut self, app_state: AppState) {
        self.qa_configs = app_state.qa_configs;
        self.qa_sessions = app_state.qa_sessions;
        self.qa_session_ids = app_state.qa_session_ids;
        // Existing resumable reviews predate the retained identity set.
        self.qa_session_ids.extend(self.qa_sessions.keys().copied());
        self.analytics_id = app_state.analytics_id;
        self.selected_project = app_state.selected_project;
        self.selected_session = app_state.selected_session;
        self.unseen_completions = app_state.unseen_completions;
        self.pending_task_completion_reads = app_state.pending_task_completion_reads;
        self.recent_sessions = app_state.recent_sessions;
        self.recent_projects = app_state.recent_projects;
        self.recent_project_scripts = app_state.recent_project_scripts;
        self.mention_uses = app_state.mention_uses;
        self.mention_uses_revision = self.mention_uses_revision.wrapping_add(1);
        self.new_task_project_uses = app_state.new_task_project_uses;
        self.sync_branch_uses = app_state.sync_branch_uses;
        self.sync_branch_project_uses = app_state.sync_branch_project_uses;
        self.slash_command_uses = app_state.slash_command_uses;
        self.slash_command_uses_revision = self.slash_command_uses_revision.wrapping_add(1);
        self.briefed_messages = app_state.briefed_messages;
        self.last_provider = app_state.last_provider;
        self.last_auto_route = app_state.last_auto_route;
        self.last_runtime_mode = app_state.last_runtime_mode;
        self.project_runtime_modes = app_state.project_runtime_modes;
        self.full_access_acknowledged = app_state.full_access_acknowledged;
        self.incognito_disclosure_acknowledged = app_state.incognito_disclosure_acknowledged;
        self.boss_intro_dismissed = app_state.boss_intro_dismissed;
        self.counsel_intro_dismissed = app_state.counsel_intro_dismissed;
        self.last_environment =
            resolve_last_environment(app_state.last_environment, app_state.last_sandboxed);
        self.last_sandboxed = false;
        self.last_model = app_state.last_model;
        self.last_reasoning_effort = app_state.last_reasoning_effort;
        self.last_service_tier = app_state.last_service_tier;
        self.last_context_window = app_state.last_context_window;
        self.remembered_model_traits = app_state.remembered_model_traits;
        self.recent_model_uses = app_state.recent_model_uses;
        self.project_workspaces = app_state.project_workspaces;
        self.project_worktree_bases = app_state.project_worktree_bases;
        self.sidebar_visible = app_state.sidebar_visible;
        self.right_panel_visible = app_state.right_panel_visible;
        self.sidebar_width = app_state.sidebar_width;
        self.sidebar_grouping = app_state.sidebar_grouping;
        self.sidebar_ordering = app_state.sidebar_ordering;
        self.sidebar_project_ordering = app_state.sidebar_project_ordering;
        self.sidebar_project_order = app_state.sidebar_project_order;
        self.sidebar_collapsed_groups = app_state.sidebar_collapsed_groups;
        if !app_state.sidebar_errands_initialized
            && !self
                .sidebar_collapsed_groups
                .contains(&PersistedSidebarGroup::Errands)
        {
            self.sidebar_collapsed_groups
                .push(PersistedSidebarGroup::Errands);
        }
        self.sidebar_errands_initialized = true;
        self.sidebar_archived_employees = app_state.sidebar_archived_employees;
        self.right_panel_width = app_state.right_panel_width;
        self.boss_deliverable_width = app_state.boss_deliverable_width;
        // Pre-split state files have no Git panel width of their own; the
        // shared width they kept was serving as it, so it seeds the first
        // launch under the new field.
        self.git_panel_width = app_state
            .git_panel_width
            .unwrap_or(app_state.right_panel_width);
        self.markdown_preview = app_state.markdown_preview;
        self.window_state = app_state.window_state;
        self.navigation_back = app_state.navigation_back;
        self.navigation_forward = app_state.navigation_forward;
        self.transcript_scroll_positions = app_state.transcript_scroll_positions;
        self.boss_chat_seen_events = app_state.boss_chat_seen_events;
        self.boss_chat_received_results = app_state.boss_chat_received_results;
        self.cleared_boss_outcomes = app_state.cleared_boss_outcomes;
        self.sidebar_scroll = app_state.sidebar_scroll;
        self.projects_page = app_state.projects_page;
        self.settings_page = app_state.settings_page;
        self.drafts_page = app_state.drafts_page;
        self.automations_page = app_state.automations_page;
        self.inbox_open = app_state.inbox_open;
        self.right_panel_sessions = app_state.right_panel_sessions;
        self.terminals = app_state.terminals;
        self.selected_terminal = app_state.selected_terminal;
        self.last_visible_terminal = app_state.last_visible_terminal;
        self.right_panel_terminals = app_state.right_panel_terminals;
        // Saves from before the Git panel's open flag was per-task carried
        // it globally; it belongs to the task that was selected, so it lands
        // on that strip. A hand-edited file could hold both flags — the
        // right panel keeps the slot then.
        if app_state.git_panel_visible
            && !app_state.right_panel_visible
            && let Some(selected) = self.selected_session
        {
            self.right_panel_sessions
                .entry(selected)
                .or_default()
                .git_panel_open = true;
        }
        // The maximized surface persisted globally too; it belonged to the
        // task that was selected, so it lands on that strip. A per-task
        // flag already parked there — impossible outside a hand-edited
        // file — wins.
        if let Some(fullscreen) = app_state.fullscreen_surface
            && let Some(selected) = self.selected_session
        {
            self.right_panel_sessions
                .entry(selected)
                .or_default()
                .fullscreen
                .get_or_insert(fullscreen);
        }
        self.saved_drafts = app_state.saved_drafts;
        self.remote_submission_drafts = app_state.remote_submission_drafts;
        self.recent_prompts = app_state.recent_prompts;
    }

    /// Retain a recovery copy until the provider has actually started its
    /// matching message, rather than trusting a local optimistic transcript.
    fn retire_started_remote_submission_drafts(&mut self) {
        self.remote_submission_drafts.retain(|draft| {
            let ComposerDraftTarget::Session { session_id } = draft.target else {
                return true;
            };
            let Some(session) = self
                .sessions
                .iter()
                .find(|session| session.id == session_id)
            else {
                return true;
            };
            let Some(message) = session
                .messages
                .iter()
                .find(|message| message.id == draft.id)
            else {
                return true;
            };
            !session
                .turns
                .iter()
                .any(|turn| Some(turn.id) == message.turn_id && turn.provider_turn_started)
        });
    }

    fn persistable_selected_session(&self) -> Option<Uuid> {
        self.selected_session.filter(|selected| {
            self.sessions
                .iter()
                .any(|session| session.id == *selected && session.has_started())
        })
    }

    fn ensure_runtime_session(&mut self) {
        if self
            .selected_session
            .is_some_and(|selected| self.sessions.iter().any(|session| session.id == selected))
        {
            return;
        }
        self.selected_session = None;
        let Some(project_id) = self
            .selected_project
            .filter(|selected| self.projects.iter().any(|project| project.id == *selected))
        else {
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
                    .is_none_or(waku_protocol::model::Checkpoint::totals_are_current)
            });
            let before = (
                session.turns.len(),
                session.last_reply_at,
                session.provider_cursor.is_some(),
            );
            session.migrate_legacy_state();
            session.backfill_last_reply_at();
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
        // Unread stamps for tasks deleted while the app was away would leave
        // the bell pointing at nothing; only live tasks can be unseen.
        let live: HashSet<Uuid> = self.sessions.iter().map(|session| session.id).collect();
        self.unseen_completions
            .retain(|session_id, _| live.contains(session_id));
        // Restored recency gets the same pruning: a slot for a task deleted
        // while the app was away would resurrect nothing.
        self.recent_sessions
            .retain(|session_id| live.contains(session_id));
        if self.recent_projects.is_empty() {
            let mut seen = HashSet::new();
            self.recent_projects = self
                .recent_sessions
                .iter()
                .filter_map(|id| self.sessions.iter().find(|session| session.id == *id))
                .filter(|session| session.has_started() && !session.incognito)
                .map(|session| session.project_id)
                .filter(|id| seen.insert(*id))
                .filter(|id| {
                    !self
                        .projects
                        .iter()
                        .any(|project| project.id == *id && project.is_projectless())
                })
                .collect();
        }
        self.version = STATE_VERSION;
        normalize_computer_app_grants(&mut self.computer_use_allowed_apps);
        self.backfill_remembered_selection();
        self.backfill_worktree_bases();
    }

    /// `project_worktree_bases` predates its own slot: until it split out,
    /// the base rode inside the `project_workspaces` `NewWorktree` value.
    /// Entries already present win — they are the fresher record.
    fn backfill_worktree_bases(&mut self) {
        for (project_id, workspace) in &self.project_workspaces {
            if let SessionWorkspace::NewWorktree {
                base_branch: Some(base),
            } = workspace
            {
                self.project_worktree_bases
                    .entry(*project_id)
                    .or_insert_with(|| base.clone());
            }
        }
    }

    fn backfill_remembered_selection(&mut self) {
        let Some(session) = self
            .selected_session
            .and_then(|selected| self.sessions.iter().find(|session| session.id == selected))
            .filter(|session| updates_new_task_defaults(session))
        else {
            return;
        };
        if self.last_model.is_none() {
            self.last_model = session.model.clone();
        }
        if self.last_reasoning_effort.is_none() {
            self.last_reasoning_effort = session.reasoning_effort.clone();
        }
        if self.last_service_tier.is_none() {
            self.last_service_tier = session.service_tier.clone();
        }
        if self.last_context_window.is_none() {
            self.last_context_window = session.context_window.clone();
        }
    }
}

fn configuration_directory() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(waku_protocol::identity::HOME_DIRECTORY_NAME)
}

/// `GODDARD_DATA_DIR` isolates debug instances. The dev server sets
/// `GODDARD_DEV_DATA_DIR` on its release-profile app so it uses that same
/// development state without changing a normal release app's data location.
fn development_data_dir_override() -> Option<PathBuf> {
    let variable = if cfg!(debug_assertions) {
        "GODDARD_DATA_DIR"
    } else {
        "GODDARD_DEV_DATA_DIR"
    };
    std::env::var_os(variable)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

fn uses_development_data_dir() -> bool {
    cfg!(debug_assertions) || development_data_dir_override().is_some()
}

fn default_app_settings_path() -> PathBuf {
    if uses_development_data_dir() {
        StateStore::default_path().with_file_name("app.json")
    } else {
        configuration_directory().join("app.json")
    }
}

fn default_app_state_path() -> PathBuf {
    StateStore::default_path().with_file_name("state.json")
}

/// Where the materialized shell scripts for [`CustomCommand`]s live. The
/// file name is a hash of the script text, so identical scripts share one
/// file no matter how many commands or invocations reference it.
pub fn custom_command_scripts_directory() -> PathBuf {
    if uses_development_data_dir() {
        StateStore::default_path().with_file_name("commands")
    } else {
        configuration_directory().join("commands")
    }
}

/// Where the bundled shell-integration scripts live once materialized —
/// one file per supported shell, rewritten when the bundled text changes.
pub fn shell_integration_scripts_directory() -> PathBuf {
    if uses_development_data_dir() {
        StateStore::default_path().with_file_name("shell-integration")
    } else {
        configuration_directory().join("shell-integration")
    }
}

/// The canned-speech clip library a `boss speak` request resolves against:
/// `index.json` maps each spoken fragment's text to its audio file under
/// `clips/`, so a fragment is synthesized once and replayed after.
pub fn speech_clips_directory() -> PathBuf {
    if uses_development_data_dir() {
        StateStore::default_path().with_file_name("speech")
    } else {
        configuration_directory().join("speech")
    }
}

/// Downloaded model assets for local speech.
pub fn phonon_model_directory() -> PathBuf {
    if uses_development_data_dir() {
        StateStore::default_path().with_file_name("phonon")
    } else {
        configuration_directory().join("phonon")
    }
}

fn read_app_state_file(path: &Path) -> Option<AppState> {
    let bytes = fs::read(path).ok()?;
    let app_state = serde_json::from_slice::<AppState>(&bytes).ok()?;
    (app_state.app_state_version == APP_STATE_VERSION).then_some(app_state)
}

/// Read the last persisted window frame ahead of the full state load. The
/// main window opens before the daemon connection and `StateStore` exist, and
/// `WindowOptions` needs its frame at `open_window` time.
pub fn load_window_state() -> Option<PersistedWindowState> {
    read_app_state_file(&default_app_state_path())?.window_state
}

/// The picked update channel ahead of the full state load: the updater
/// chooses its feed while starting, before the daemon's `StateStore` exists.
/// Missing or unreadable settings leave the stable feed in charge.
pub fn load_update_channel() -> UpdateChannel {
    read_app_settings_source(
        &default_app_settings_path(),
        &default_legacy_settings_paths(),
    )
    .ok()
    .flatten()
    .and_then(|(bytes, _)| serde_json::from_slice::<AppSettings>(&bytes).ok())
    .map(|settings| settings.update_channel)
    .unwrap_or_default()
}

fn default_legacy_settings_paths() -> Vec<PathBuf> {
    if uses_development_data_dir() {
        vec![StateStore::default_path().with_file_name("settings.json")]
    } else {
        vec![configuration_directory().join("settings.json")]
    }
}

fn read_app_settings_source(
    app_settings_path: &Path,
    legacy_settings_paths: &[PathBuf],
) -> io::Result<Option<(Vec<u8>, bool)>> {
    match fs::read(app_settings_path) {
        Ok(bytes) => return Ok(Some((bytes, true))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for path in legacy_settings_paths {
        match fs::read(path) {
            Ok(bytes) => return Ok(Some((bytes, false))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// Load the app-owned launch settings before the managed daemon starts.
/// Missing settings are initialized immediately so its bearer token remains
/// stable between this process launch and the later UI state load.
pub fn load_or_create_app_settings() -> io::Result<AppSettings> {
    let path = default_app_settings_path();
    let source = read_app_settings_source(&path, &default_legacy_settings_paths())?;
    let loaded_from_primary = source.as_ref().is_some_and(|(_, primary)| *primary);
    let token_was_persisted = source
        .as_ref()
        .and_then(|(bytes, _)| serde_json::from_slice::<serde_json::Value>(bytes).ok())
        .and_then(|value| {
            value
                .get("daemon_exposure")
                .and_then(|daemon| daemon.get("token"))
                .and_then(serde_json::Value::as_str)
                .map(|token| !token.trim().is_empty())
        })
        .unwrap_or(false);
    let mut settings: AppSettings = source
        .map(|(bytes, _)| serde_json::from_slice::<AppSettings>(&bytes).map_err(to_io_error))
        .transpose()?
        .unwrap_or_default();
    let generated_token = settings.daemon_exposure.ensure_token();
    if !loaded_from_primary || !token_was_persisted || generated_token {
        write_json_atomically(&path, &settings)?;
    }
    Ok(settings)
}

/// Desktop state store: app files stay local, task data crosses RPC.
/// After this many tail-only sends, a session's next save ships its detail
/// whole again — a bound on how long a prefix divergence the signature
/// missed can persist in the daemon's copy.
const FULL_DETAIL_INTERVAL: u32 = 32;

/// The transcript state a daemon last acknowledged receiving for one
/// session — the baseline an incremental save's tail splices onto.
#[derive(Clone, Copy)]
struct SaveCursor {
    /// `messages`/`transcript_blocks` lengths as last sent.
    messages: usize,
    blocks: usize,
    /// `detail_prefix_signature` over those prefixes.
    signature: u64,
    tail_sends: u32,
}

/// The session as it goes on the wire: whole, or stripped to the tail
/// appended since the last acknowledged send when the cursor's prefix
/// still matches. The second return is the baseline the send advances to
/// once the daemon acknowledges it — applied only on `notify` success.
fn wire_session(
    session: &AgentSession,
    cursor: Option<SaveCursor>,
    tails: &mut Vec<SessionDetailTail>,
) -> (AgentSession, Option<SaveCursor>) {
    // Paged sessions temporarily clear detail_loaded during save but still
    // hold rows locally. Only list columns belong on the wire.
    if !session.detail_loaded {
        return (session.list_projection(), None);
    }
    let cursor = cursor.filter(|cursor| {
        cursor.tail_sends < FULL_DETAIL_INTERVAL
            && session.messages.len() >= cursor.messages
            && session.transcript_blocks.len() >= cursor.blocks
            && detail_prefix_signature(
                &session.messages[..cursor.messages],
                &session.transcript_blocks[..cursor.blocks],
            ) == cursor.signature
    });
    let (wire, tail_sends) = match cursor {
        // A prefix the daemon already holds plus a tail — a rewind or an
        // edit inside the old range falls out of `eligible` and sends whole.
        Some(cursor) => {
            let mut wire = session.clone();
            wire.messages = wire.messages.split_off(cursor.messages);
            wire.transcript_blocks = wire.transcript_blocks.split_off(cursor.blocks);
            tails.push(SessionDetailTail {
                session_id: session.id,
                messages_from: cursor.messages as u32,
                transcript_blocks_from: cursor.blocks as u32,
                prefix_signature: cursor.signature,
            });
            (wire, cursor.tail_sends + 1)
        }
        None => (session.clone(), 0),
    };
    let sent = SaveCursor {
        messages: session.messages.len(),
        blocks: session.transcript_blocks.len(),
        signature: detail_prefix_signature(&session.messages, &session.transcript_blocks),
        tail_sends,
    };
    (wire, Some(sent))
}

/// The session payload one `SaveTaskState` frame may carry. The daemon
/// closes the connection on any message over `MAX_WIRE_MESSAGE_BYTES`
/// before the request decodes, so a save batching more detail than this
/// ends the socket — and every session in the batch stays dirty, wedging
/// each later save the same way. Headroom covers the request envelope,
/// projects, `live_session_ids`, and tails.
const MAX_SAVE_FRAME_BYTES: usize = MAX_WIRE_MESSAGE_BYTES - 8 * 1024 * 1024;

/// Serialized JSON size of a value without materializing the string.
fn serialized_len(value: &impl Serialize) -> Option<usize> {
    struct ByteCount(usize);
    impl io::Write for ByteCount {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, value).ok()?;
    Some(count.0)
}

/// One session's wire form plus the bookkeeping a successful send earns.
struct SizedSaveSession {
    wire: AgentSession,
    /// The splice entry pairing a truncated wire detail with the daemon's
    /// stored prefix — `None` when the wire form is the whole session.
    tail: Option<SessionDetailTail>,
    /// The baseline to install once the frame is accepted — `None` for
    /// skeletons and for details a frame could not carry.
    cursor: Option<SaveCursor>,
    /// `wire`'s serialized JSON size in bytes.
    bytes: usize,
}

/// Splits one save's sessions into frames that each serialize under
/// `MAX_SAVE_FRAME_BYTES` — see the constant for why a single oversized
/// frame is unrecoverable. A session too large for any frame degrades to
/// its list columns: the daemon merges those and keeps the detail it
/// already stores, and its cursor stays put so a later, smaller save can
/// still splice a tail. An empty save still yields one frame — projects
/// and `live_session_ids` ride it as before.
fn pack_save_frames(prepared: Vec<SizedSaveSession>) -> Vec<Vec<SizedSaveSession>> {
    let mut frames = vec![Vec::new()];
    let mut frame_bytes = 0usize;
    for mut item in prepared {
        if item.bytes > MAX_SAVE_FRAME_BYTES {
            eprintln!(
                "goddard: session {} detail exceeds the save frame budget ({} bytes); \
                 saving list columns only",
                item.wire.id, item.bytes
            );
            item.wire = item.wire.list_projection();
            item.tail = None;
            item.cursor = None;
            item.bytes = serialized_len(&item.wire).unwrap_or(0);
        }
        if frame_bytes + item.bytes > MAX_SAVE_FRAME_BYTES {
            frames.push(Vec::new());
            frame_bytes = 0;
        }
        frame_bytes += item.bytes;
        frames
            .last_mut()
            .expect("one frame always exists")
            .push(item);
    }
    frames
}

pub struct StateStore {
    auxiliary: Option<Uuid>,
    path: PathBuf,
    app_state_path: PathBuf,
    app_settings_path: PathBuf,
    legacy_settings_paths: Vec<PathBuf>,
    remote_catalogs_path: PathBuf,
    daemons: DaemonMap,
    remote_default_cwd: Mutex<Option<PathBuf>>,
    /// A task snapshot may only be written after this client has successfully
    /// loaded the daemon's authoritative state. Falling back to an empty UI
    /// after a transient RPC failure must never turn the next ordinary save
    /// into a destructive replacement of the daemon database. Per remote
    /// host, `DaemonMap::catalog_loaded` gates the same way.
    task_state_loaded: AtomicBool,
    /// Per-session send baselines for incremental saves. Cursors live only
    /// for this client boot, so a restart always begins with a full save.
    save_cursors: Mutex<HashMap<Uuid, SaveCursor>>,
    app_writer: Mutex<Option<AppFileWriter>>,
}

/// One provider's resumable sessions merged across connected daemons, plus
/// the catalog status every answering daemon agreed on.
#[derive(Default)]
pub struct ProviderSessionCatalog {
    pub sessions: Vec<(DaemonKey, ProviderSessionSummary)>,
    pub status: ProviderSessionCatalogStatus,
}

/// A loaded provider-native conversation plus the launch directory the
/// daemon resolved for it (which may differ from the recorded `cwd` when
/// that folder no longer exists).
pub struct LoadedProviderSession {
    pub history: ProviderSessionHistory,
    pub resolved_cwd: Option<PathBuf>,
}

impl StateStore {
    pub fn default_path() -> PathBuf {
        if let Some(dir) = development_data_dir_override() {
            return dir.join("app.db");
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

    pub fn remote(daemon: DaemonSupervisor) -> Self {
        Self {
            auxiliary: None,
            app_state_path: default_app_state_path(),
            app_settings_path: default_app_settings_path(),
            legacy_settings_paths: default_legacy_settings_paths(),
            remote_catalogs_path: default_app_state_path().with_file_name("remote-catalogs.json"),
            path: Self::default_path(),
            daemons: DaemonMap::new(daemon),
            remote_default_cwd: Mutex::new(None),
            task_state_loaded: AtomicBool::new(false),
            save_cursors: Mutex::new(HashMap::new()),
            app_writer: Mutex::new(None),
        }
    }

    /// Keep a QA window's navigation and terminal state out of the main
    /// window's file; only the main window writes shared app preferences.
    pub fn auxiliary(daemon: DaemonSupervisor, id: Uuid) -> Self {
        let mut store = Self::remote(daemon);
        store.auxiliary = Some(id);
        store.app_state_path = store
            .app_state_path
            .with_file_name("qa-windows")
            .join(format!("{id}.json"));
        store.remote_catalogs_path = store.app_state_path.with_extension("catalog.json");
        store
    }

    pub fn is_auxiliary(&self) -> bool {
        self.auxiliary.is_some()
    }

    /// Shared daemon registry — the app claims catalog rows and resolves
    /// per-session/per-project routing through the same map this store
    /// partitions writes by.
    pub fn daemons(&self) -> DaemonMap {
        self.daemons.clone()
    }

    /// Last catalog each remote host reported, for seeding the merged view
    /// while its supervisor is still connecting.
    pub fn load_remote_catalogs(&self) -> HashMap<Uuid, TaskCatalog> {
        fs::read(&self.remote_catalogs_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn write_remote_catalogs(&self, catalogs: &HashMap<Uuid, TaskCatalog>) -> io::Result<()> {
        write_json_atomically(&self.remote_catalogs_path, catalogs)
    }

    pub fn remote_catalogs_path(&self) -> PathBuf {
        self.remote_catalogs_path.clone()
    }

    pub fn session_message_search(
        &self,
        query: String,
        limit: usize,
        scope: SessionMessageSearchScope,
    ) -> impl FnOnce() -> io::Result<Vec<SessionMessageMatch>> + Send + 'static {
        self.session_message_search_in_sessions(query, limit, scope, None)
    }

    /// Search only client-visible tasks before applying the daemon's result cap.
    pub fn session_message_search_in_sessions(
        &self,
        query: String,
        limit: usize,
        scope: SessionMessageSearchScope,
        session_ids: Option<Vec<Uuid>>,
    ) -> impl FnOnce() -> io::Result<Vec<SessionMessageMatch>> + Send + 'static {
        self.session_message_search_with_updates(query, limit, scope, session_ids, |_| {})
    }

    /// Run host requests concurrently. Each reply publishes the best merged
    /// results so a slow or failed host cannot hold back available matches.
    pub fn session_message_search_with_updates(
        &self,
        query: String,
        limit: usize,
        scope: SessionMessageSearchScope,
        session_ids: Option<Vec<Uuid>>,
        on_update: impl FnMut(SessionMessageSearchProgress) + Send + 'static,
    ) -> impl FnOnce() -> io::Result<Vec<SessionMessageMatch>> + Send + 'static {
        self.session_message_search_with_priority(
            query,
            limit,
            scope,
            session_ids,
            HashSet::new(),
            on_update,
        )
    }

    /// With an allowlist, search preferred tasks in their own batches so the
    /// per-host result cap cannot discard them before the merge applies priority.
    pub fn session_message_search_with_priority(
        &self,
        query: String,
        limit: usize,
        scope: SessionMessageSearchScope,
        session_ids: Option<Vec<Uuid>>,
        preferred_session_ids: HashSet<Uuid>,
        mut on_update: impl FnMut(SessionMessageSearchProgress) + Send + 'static,
    ) -> impl FnOnce() -> io::Result<Vec<SessionMessageMatch>> + Send + 'static {
        let daemons = self.daemons.clone();
        move || {
            let mut by_host = session_ids.map(|ids| {
                let mut grouped: HashMap<(DaemonKey, bool), Vec<Uuid>> = HashMap::new();
                for id in ids {
                    grouped
                        .entry((
                            daemons.session_owner(id),
                            preferred_session_ids.contains(&id),
                        ))
                        .or_default()
                        .push(id);
                }
                grouped
            });
            let mut jobs = Vec::new();
            for (key, daemon) in daemons.connected() {
                if let Some(grouped) = by_host.as_mut() {
                    for preferred in [true, false] {
                        if let Some(ids) = grouped.remove(&(key, preferred)) {
                            jobs.push((daemon.clone(), Some(ids)));
                        }
                    }
                } else {
                    jobs.push((daemon, None));
                }
            }
            // Cached tasks can belong to a host that is currently disconnected.
            let unavailable = by_host.as_ref().map_or(0, HashMap::len);
            let mut progress = SessionMessageSearchProgress {
                matches: Vec::new(),
                pending: jobs.len(),
                failed: unavailable,
                total: jobs.len() + unavailable,
            };
            let mut first_error = (unavailable > 0).then(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "Some transcript search hosts are disconnected",
                )
            });
            if progress.pending == 0 || unavailable > 0 {
                on_update(progress.clone());
            }
            std::thread::scope(|threads| {
                let (sender, receiver) = std::sync::mpsc::channel();
                for (daemon, ids) in jobs {
                    let sender = sender.clone();
                    let query = query.clone();
                    threads.spawn(move || {
                        let result = match daemon.client().request(
                            Uuid::nil(),
                            Uuid::nil(),
                            Command::SearchSessionMessages {
                                query,
                                limit,
                                scope,
                                session_ids: ids,
                            },
                        ) {
                            Ok(ResponsePayload::SessionMessageMatches { matches }) => Ok(matches),
                            Ok(_) => Err(io::Error::other(
                                "Goddard daemon returned an invalid message-search response",
                            )),
                            Err(error) => Err(io::Error::other(error.to_string())),
                        };
                        let _ = sender.send(result);
                    });
                }
                drop(sender);
                for result in receiver {
                    progress.pending -= 1;
                    match result {
                        Ok(found) => {
                            progress.matches.extend(found);
                            progress.matches.sort_by(|a, b| {
                                preferred_session_ids
                                    .contains(&b.session_id)
                                    .cmp(&preferred_session_ids.contains(&a.session_id))
                                    .then_with(|| a.compare_relevance(b))
                            });
                            let mut seen = HashSet::new();
                            progress.matches.retain(|hit| seen.insert(hit.session_id));
                            // Taking the best N after every merge is equivalent to
                            // taking N once at the end, regardless of arrival order.
                            progress.matches.truncate(limit);
                        }
                        Err(error) => {
                            progress.failed += 1;
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                    on_update(progress.clone());
                }
            });
            match (progress.matches.is_empty(), first_error) {
                (true, Some(error)) => Err(error),
                _ => Ok(progress.matches),
            }
        }
    }

    pub fn provider_sessions(
        &self,
        provider: ProviderKind,
        limit: usize,
    ) -> impl FnOnce() -> io::Result<ProviderSessionCatalog> + Send + 'static {
        let daemons = self.daemons.clone();
        move || {
            let mut catalog = ProviderSessionCatalog::default();
            let mut unsupported = 0usize;
            let mut binary_missing = 0usize;
            let mut answered = 0usize;
            let mut first_error = None;
            for (key, daemon) in daemons.connected() {
                match daemon.client().request(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::ListProviderSessions { provider, limit },
                ) {
                    Ok(ResponsePayload::ProviderSessions {
                        sessions: reported,
                        status,
                    }) => {
                        catalog
                            .sessions
                            .extend(reported.into_iter().map(|session| (key, session)));
                        answered += 1;
                        match status {
                            ProviderSessionCatalogStatus::Unsupported => unsupported += 1,
                            ProviderSessionCatalogStatus::BinaryMissing => binary_missing += 1,
                            ProviderSessionCatalogStatus::Ready => {}
                        }
                    }
                    Ok(_) => {
                        return Err(io::Error::other(
                            "Goddard daemon returned an invalid provider-session response",
                        ));
                    }
                    Err(error) if first_error.is_none() => {
                        first_error = Some(io::Error::other(error.to_string()));
                    }
                    Err(_) => {}
                }
            }
            catalog
                .sessions
                .sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at));
            catalog.sessions.truncate(limit);
            if catalog.sessions.is_empty() && answered > 0 {
                if unsupported == answered {
                    catalog.status = ProviderSessionCatalogStatus::Unsupported;
                } else if binary_missing == answered {
                    catalog.status = ProviderSessionCatalogStatus::BinaryMissing;
                }
            }
            match (catalog.sessions.is_empty(), first_error) {
                (true, Some(error)) => Err(error),
                _ => Ok(catalog),
            }
        }
    }

    /// Load one provider-native conversation. `key` routes to the daemon the
    /// session's project belongs to — provider history lives on the host that
    /// ran it.
    pub fn provider_session_history(
        &self,
        key: DaemonKey,
        cursor: ProviderResumeCursor,
        cwd: PathBuf,
        updated_at: Option<u64>,
    ) -> impl FnOnce() -> io::Result<LoadedProviderSession> + Send + 'static {
        let daemon = self.daemons.supervisor(key);
        move || match daemon {
            Some(daemon) => match daemon
                .client()
                .request(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::LoadProviderSession {
                        cursor,
                        cwd,
                        updated_at,
                    },
                )
                .map_err(to_io_error)?
            {
                ResponsePayload::ProviderSessionHistory {
                    history,
                    resolved_cwd,
                } => Ok(LoadedProviderSession {
                    history,
                    resolved_cwd,
                }),
                _ => Err(io::Error::other(
                    "Goddard daemon returned an invalid provider-session history response",
                )),
            },
            None => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the session's daemon is not connected",
            )),
        }
    }

    pub fn load_or_fresh(&self, cwd: PathBuf) -> PersistedState {
        let mut state = match self.load() {
            Ok(state) => {
                self.task_state_loaded.store(true, Ordering::Release);
                state
            }
            Err(_) if cwd.parent().is_none() => PersistedState::empty(),
            Err(_) => PersistedState::fresh(cwd),
        };
        if state.projects.is_empty()
            && let Some(cwd) = self.remote_default_cwd.lock().clone()
            && cwd.parent().is_some()
        {
            let project = Project::from_path(cwd);
            let session = state.new_session(project.id, state.last_provider);
            state.selected_project = Some(project.id);
            state.selected_session = Some(session.id);
            state.projects.push(project);
            state.push_session(session);
        }
        state.ensure_runtime_session();
        // The desktop mounts this catalog before fetching the selected
        // transcript on its background executor. Never put a detail RPC on
        // the window-construction path.
        state
    }

    pub fn load(&self) -> io::Result<PersistedState> {
        let (projects, mut sessions, default_cwd) = match self
            .daemons
            .local()
            .client()
            .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
            .map_err(to_io_error)?
        {
            ResponsePayload::TaskState {
                projects,
                sessions,
                default_cwd,
                projectless_root,
            } => {
                waku_protocol::projectless::set_workspace_root(projectless_root);
                (projects, sessions, default_cwd)
            }
            _ => {
                return Err(io::Error::other(
                    "Goddard daemon returned an invalid task-state response",
                ));
            }
        };
        restore_task_state_skeletons(&mut sessions);
        *self.remote_default_cwd.lock() = Some(default_cwd);
        let mut state = PersistedState::empty();
        state.projects = projects;
        state.sessions = sessions;
        let app_settings_missing = !self.app_settings_path.is_file();
        if let Some(settings) = self.read_app_settings()? {
            state.apply_app_settings(settings);
        }
        let app_state = read_app_state_file(&self.app_state_path);
        let app_state_missing = app_state.is_none();
        if let Some(mut app_state) = app_state {
            if app_state.recover_remote_submission_drafts() {
                // Preserve the original UI snapshot: remote catalogs are not
                // loaded yet, so rebuilding it from sessions can lose selection.
                let _ = self.write_app_state(&app_state);
            }
            state.apply_app_state(app_state);
        }
        state.migrate_loaded();
        if app_settings_missing {
            let _ = self.write_app_settings(&state.app_settings());
        }
        if app_state_missing {
            let _ = self.write_app_state(&state.app_state());
        }
        Ok(state)
    }

    pub fn hydrate(&self, session: &mut AgentSession) -> io::Result<()> {
        if session.detail_loaded {
            return Ok(());
        }
        match self.load_session_detail(session.id)? {
            Some(stored) => *session = stored,
            None => session.detail_loaded = true,
        }
        Ok(())
    }

    /// A targeted receipt can change the daemon's transcript prefix without
    /// going through the desktop's incremental save.
    pub fn invalidate_session_save_cursor(&self, session_id: Uuid) {
        self.save_cursors.lock().remove(&session_id);
    }

    /// Fetch authoritative detail and seed its incremental-save baseline.
    /// A missing row stays missing, so asynchronous navigation cannot turn a
    /// removed task into a new empty, detail-loaded session.
    pub fn load_session_detail(&self, session_id: Uuid) -> io::Result<Option<AgentSession>> {
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the session's daemon is not connected",
            ));
        };
        let Some(mut stored) = hydrate_session(&daemon, session_id)? else {
            return Ok(None);
        };
        // Hash before locking: background hydration must not block UI-side
        // saves while hashing a potentially large transcript.
        let cursor = SaveCursor {
            messages: stored.messages.len(),
            blocks: stored.transcript_blocks.len(),
            signature: detail_prefix_signature(&stored.messages, &stored.transcript_blocks),
            tail_sends: 0,
        };
        self.save_cursors.lock().insert(session_id, cursor);
        // A delivered queue entry shares its message id with the transcript.
        stored.queued_messages.retain(|queued| {
            !stored
                .messages
                .iter()
                .any(|message| message.id == queued.id)
        });
        Ok(Some(stored))
    }

    /// Persist desktop preferences without writing session state to a daemon.
    pub fn save_app_settings(&self, state: &PersistedState) -> io::Result<()> {
        self.write_app_settings(&state.app_settings())
    }

    /// Checkpoint desktop state without contacting any daemon. Offline sends
    /// must be on local disk before the app accepts them into its waiting queue.
    pub fn save_app_state(&self, state: &PersistedState) -> io::Result<()> {
        self.write_app_state(&state.app_state())
    }

    /// Queue a local reading-state checkpoint without waiting on disk or touching a daemon.
    pub fn defer_app_state(&self, state: &PersistedState) -> io::Result<()> {
        self.save_app_files(AppFileSnapshot { settings: None, state: Some(state.app_state()) }, false)
    }

    /// Queue in snapshot order. Wait for the receipt off the UI thread before
    /// performing an external action that must not be repeated after restart.
    pub fn queue_app_state_checkpoint(
        &self,
        state: &PersistedState,
    ) -> io::Result<crossbeam_channel::Receiver<io::Result<()>>> {
        self.submit_app_files(
            AppFileSnapshot { settings: None, state: Some(state.app_state()) },
            true,
        )?
        .ok_or_else(|| io::Error::other("desktop state checkpoint missing acknowledgement"))
    }

    /// Partition the merged catalog back to its owning daemons: each receives
    /// only its own projects, live session ids, and dirty rows, so one
    /// daemon's data never lands in another's database. A daemon that rejects
    /// or is unreachable keeps its dirty ids queued for the next save while
    /// the rest still commit.
    pub fn save(&self, state: &mut PersistedState) -> io::Result<()> {
        self.save_with_app_files(state, true)
    }

    /// Checkpoint the desktop files in the background during routine streaming
    /// saves. Task updates still go through the existing daemon transport.
    pub fn save_deferred_app_files(&self, state: &mut PersistedState) -> io::Result<()> {
        self.save_with_app_files(state, false)
    }

    fn save_with_app_files(&self, state: &mut PersistedState, wait: bool) -> io::Result<()> {
        state.retire_started_remote_submission_drafts();
        self.save_app_files(
            AppFileSnapshot {
                settings: (!self.is_auxiliary()).then(|| state.app_settings()),
                state: Some(state.app_state()),
            },
            wait,
        )?;
        if !self.task_state_loaded.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "task state was not loaded; refusing to overwrite daemon data",
            ));
        }
        let dirty_ids = state.dirty_sessions.clone();
        let mut saved_ids = HashSet::new();
        let mut first_error = None;
        for (key, daemon) in self.daemons.connected() {
            if !self.daemons.catalog_loaded(key) {
                continue;
            }
            let owned = |id: &Uuid| {
                self.auxiliary.is_none_or(|session_id| session_id == *id)
                    && match key {
                        DaemonKey::Local => !self.daemons.is_remote_session(*id),
                        DaemonKey::Remote(_) => self.daemons.session_owner(*id) == key,
                    }
            };
            let projects: Vec<Project> = state
                .projects
                .iter()
                .filter(|_| !self.is_auxiliary())
                .filter(|project| match key {
                    DaemonKey::Local => !self.daemons.is_remote_project(project.id),
                    DaemonKey::Remote(_) => self.daemons.project_owner(project.id) == key,
                })
                .cloned()
                .collect();
            let live_session_ids: Vec<Uuid> = state
                .sessions
                .iter()
                .filter(|session| owned(&session.id))
                .map(|session| session.id)
                .collect();
            // Drafts stay local until their first prompt: a session that has
            // not started owns no daemon row, and shipping one would
            // catalogue it as a phantom "New task" skeleton in every client's
            // next load. Managed shells already belong to the daemon before
            // their first turn, so picker edits must still be sent.
            let mut prepared = Vec::new();
            for session in state.sessions.iter().filter(|session| {
                dirty_ids.contains(&session.id)
                    && (session.has_started() || session.boss_managed)
                    && owned(&session.id)
            }) {
                let cursor = self.save_cursors.lock().get(&session.id).copied();
                let mut tails = Vec::new();
                let (wire, sent) = wire_session(session, cursor, &mut tails);
                prepared.push(SizedSaveSession {
                    bytes: serialized_len(&wire).unwrap_or(usize::MAX),
                    wire,
                    tail: tails.into_iter().next(),
                    cursor: sent,
                });
            }
            for frame in pack_save_frames(prepared) {
                let frame_ids: Vec<Uuid> = frame.iter().map(|item| item.wire.id).collect();
                let mut session_tails = Vec::new();
                let mut frame_cursors = Vec::new();
                let sessions = frame
                    .into_iter()
                    .map(|item| {
                        if let Some(tail) = item.tail {
                            session_tails.push(tail);
                        }
                        if let Some(cursor) = item.cursor {
                            frame_cursors.push((item.wire.id, cursor));
                        }
                        item.wire
                    })
                    .collect();
                match daemon.client().notify(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::SaveTaskState {
                        projects: projects.clone(),
                        live_session_ids: live_session_ids.clone(),
                        sessions,
                        session_tails,
                    },
                ) {
                    Ok(()) => {
                        saved_ids.extend(frame_ids);
                        let mut cursors = self.save_cursors.lock();
                        for (session_id, cursor) in frame_cursors {
                            cursors.insert(session_id, cursor);
                        }
                    }
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(to_io_error(error));
                        }
                        // A closed connection cannot take the remaining
                        // frames; their sessions stay dirty for the next save.
                        break;
                    }
                }
            }
        }
        // Skipped drafts remain dirty so the save after their first prompt
        // still publishes them even if that path forgets to re-mark them.
        let remaining_ids = state
            .sessions
            .iter()
            .map(|session| session.id)
            .collect::<HashSet<_>>();
        state
            .dirty_sessions
            .retain(|id| remaining_ids.contains(id) && !saved_ids.contains(id));
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub fn remove_session(&self, session_id: Uuid) -> io::Result<()> {
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the daemon owning this session is not connected",
            ));
        };
        daemon
            .client()
            .notify(session_id, Uuid::nil(), Command::RemoveSession)
            .map_err(to_io_error)?;
        // Retain ownership and incremental-save state on failure: otherwise
        // a retry treats this remote session as local.
        self.daemons.drop_session(session_id);
        self.save_cursors.lock().remove(&session_id);
        Ok(())
    }

    pub fn remove_project(&self, project_id: Uuid) -> io::Result<()> {
        let Some(daemon) = self.daemons.daemon_for_project(project_id) else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the daemon owning this project is not connected",
            ));
        };
        daemon
            .client()
            .notify(
                Uuid::nil(),
                Uuid::nil(),
                Command::RemoveProject { project_id },
            )
            .map_err(to_io_error)?;
        self.daemons.drop_project(project_id);
        Ok(())
    }

    pub fn blob_sweep(&self) -> impl FnOnce() + Send + 'static {
        let daemons = self.daemons.clone();
        move || {
            for (_, daemon) in daemons.connected() {
                let _ = daemon
                    .client()
                    .request(Uuid::nil(), Uuid::nil(), Command::SweepBlobs);
            }
        }
    }

    /// Private app-local sidecar for one terminal's bounded plain-text
    /// scrollback snapshot.
    pub fn terminal_scrollback_path(&self, terminal_id: Uuid) -> PathBuf {
        self.app_state_path
            .with_file_name("terminal-scrollback")
            .join(format!("{terminal_id}.txt"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_app_settings(&self) -> io::Result<Option<AppSettings>> {
        let source =
            read_app_settings_source(&self.app_settings_path, &self.legacy_settings_paths)?;
        source
            .map(|(bytes, _)| serde_json::from_slice(&bytes).map_err(to_io_error))
            .transpose()
    }

    fn write_app_settings(&self, settings: &AppSettings) -> io::Result<()> {
        if self.is_auxiliary() {
            return Ok(());
        }
        self.save_app_files(
            AppFileSnapshot {
                settings: Some(settings.clone()),
                state: None,
            },
            true,
        )
    }

    fn write_app_state(&self, state: &AppState) -> io::Result<()> {
        self.save_app_files(
            AppFileSnapshot {
                settings: None,
                state: Some(state.clone()),
            },
            true,
        )
    }

    fn save_app_files(&self, snapshot: AppFileSnapshot, wait: bool) -> io::Result<()> {
        match self.submit_app_files(snapshot, wait)? {
            Some(completion) => completion
                .recv()
                .map_err(|_| io::Error::other("desktop state writer stopped"))?,
            None => Ok(()),
        }
    }

    fn submit_app_files(
        &self,
        snapshot: AppFileSnapshot,
        wait: bool,
    ) -> io::Result<Option<crossbeam_channel::Receiver<io::Result<()>>>> {
        let mut writer = self.app_writer.lock();
        let writer = match &*writer {
            Some(writer) => writer,
            None => writer.insert(AppFileWriter::new(
                self.app_settings_path.clone(),
                self.app_state_path.clone(),
            )?),
        };
        writer.submit(snapshot, wait)
    }
}

/// Preserve permanent wire failures across the session store's I/O boundary.
pub fn hydration_error(error: anyhow::Error) -> io::Error {
    if error
        .downcast_ref::<waku_protocol::RpcError>()
        .is_some_and(|rpc| {
            matches!(
                rpc.code,
                Some(waku_protocol::RpcErrorCode::ResponseTooLarge)
            )
        })
    {
        io::Error::new(io::ErrorKind::FileTooLarge, error)
    } else {
        io::Error::other(error)
    }
}

/// Fetches one daemon-owned session. Remote image materialization is kept
/// separate so presentation code can show the transcript before large blobs
/// finish crossing the daemon boundary.
pub fn hydrate_session(
    daemon: &DaemonSupervisor,
    session_id: Uuid,
) -> io::Result<Option<AgentSession>> {
    match daemon
        .client()
        .request(
            Uuid::nil(),
            Uuid::nil(),
            Command::HydrateSession { session_id },
        )
        .map_err(hydration_error)?
    {
        ResponsePayload::Session { session } => Ok(session),
        _ => Err(io::Error::other(
            "Goddard daemon returned an invalid session-hydration response",
        )),
    }
}

/// Serializes to memory and rewrites the file only when the content
/// actually changed — `save` calls this every stream tick and the app
/// files are mostly stable.
fn write_app_file(value: &impl Serialize, path: &Path, written: &mut u64) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(to_io_error)?;
    let fingerprint = content_fingerprint(&data);
    if *written == fingerprint {
        return Ok(());
    }
    write_bytes_atomically(path, &data)?;
    *written = fingerprint;
    Ok(())
}

fn write_json_atomically(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(to_io_error)?;
    write_bytes_atomically(path, &data)
}

fn content_fingerprint(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn write_bytes_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn restore_task_state_skeletons(sessions: &mut [AgentSession]) {
    for session in sessions {
        session.detail_loaded = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::model::MessageRole;

    fn detailed_session() -> AgentSession {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("Ask");
        session.push_message(MessageRole::Assistant, "an answer");
        session
    }

    #[test]
    fn wire_session_ships_full_detail_without_a_baseline() {
        let session = detailed_session();
        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&session, None, &mut tails);

        assert!(tails.is_empty());
        assert_eq!(wire.messages.len(), session.messages.len());
        let sent = sent.unwrap();
        assert_eq!(sent.messages, session.messages.len());
        assert_eq!(sent.tail_sends, 0);
    }

    #[test]
    fn wire_session_ships_only_the_tail_when_the_prefix_is_unchanged() {
        let baseline = detailed_session();
        let cursor = SaveCursor {
            messages: baseline.messages.len(),
            blocks: baseline.transcript_blocks.len(),
            signature: detail_prefix_signature(&baseline.messages, &baseline.transcript_blocks),
            tail_sends: 0,
        };
        let mut session = baseline.clone();
        session.push_message(MessageRole::Assistant, "a follow-up");
        session.push_message(MessageRole::Assistant, "another");

        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&session, Some(cursor), &mut tails);

        assert_eq!(tails.len(), 1);
        let tail = &tails[0];
        assert_eq!(tail.messages_from as usize, baseline.messages.len());
        assert_eq!(wire.messages.len(), 2);
        assert_eq!(wire.messages[0].content, "a follow-up");
        let sent = sent.unwrap();
        assert_eq!(sent.messages, session.messages.len());
        assert_eq!(sent.tail_sends, 1);
    }

    #[test]
    fn wire_session_ships_full_detail_after_a_prefix_edit_or_rewind() {
        let baseline = detailed_session();
        let cursor = SaveCursor {
            messages: baseline.messages.len(),
            blocks: baseline.transcript_blocks.len(),
            signature: detail_prefix_signature(&baseline.messages, &baseline.transcript_blocks),
            tail_sends: 0,
        };

        // A mutation inside the claimed prefix fails verification.
        let mut edited = baseline.clone();
        edited.messages[1].content = "a different answer".to_owned();
        edited.push_message(MessageRole::Assistant, "a follow-up");
        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&edited, Some(cursor), &mut tails);
        assert!(tails.is_empty());
        assert_eq!(wire.messages.len(), edited.messages.len());
        assert_eq!(sent.unwrap().tail_sends, 0);

        // A rewind shrinks below the cursor — also a full save.
        let mut rewound = baseline.clone();
        rewound.messages.truncate(1);
        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&rewound, Some(cursor), &mut tails);
        assert!(tails.is_empty());
        assert_eq!(wire.messages.len(), 1);
        assert_eq!(sent.unwrap().tail_sends, 0);
    }

    #[test]
    fn wire_session_heals_with_a_full_save_after_enough_tails() {
        let baseline = detailed_session();
        let cursor = SaveCursor {
            messages: baseline.messages.len(),
            blocks: baseline.transcript_blocks.len(),
            signature: detail_prefix_signature(&baseline.messages, &baseline.transcript_blocks),
            tail_sends: FULL_DETAIL_INTERVAL,
        };
        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&baseline, Some(cursor), &mut tails);
        assert!(tails.is_empty());
        assert_eq!(wire.messages.len(), baseline.messages.len());
        assert_eq!(sent.unwrap().tail_sends, 0);
    }

    #[test]
    fn wire_session_leaves_skeletons_without_a_cursor() {
        let mut session = detailed_session();
        session.detail_loaded = false;
        let mut tails = Vec::new();
        let (wire, sent) = wire_session(&session, None, &mut tails);
        assert_eq!(wire.id, session.id);
        assert_eq!(wire.title, session.title);
        assert!(wire.messages.is_empty() && wire.transcript_blocks.is_empty());
        assert!(tails.is_empty());
        assert!(!wire.detail_loaded);
        assert!(sent.is_none());
    }

    fn sized(session: &AgentSession) -> SizedSaveSession {
        SizedSaveSession {
            bytes: serialized_len(session).unwrap(),
            wire: session.clone(),
            tail: None,
            cursor: Some(SaveCursor {
                messages: 0,
                blocks: 0,
                signature: 0,
                tail_sends: 0,
            }),
        }
    }

    #[test]
    fn pack_save_frames_shares_a_frame_under_the_budget() {
        let frames = pack_save_frames(vec![sized(&detailed_session()), sized(&detailed_session())]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), 2);
    }

    #[test]
    fn pack_save_frames_splits_sessions_over_the_budget() {
        let mut large = detailed_session();
        large.push_message(MessageRole::Assistant, "x".repeat(MAX_SAVE_FRAME_BYTES / 2));
        let frames = pack_save_frames(vec![sized(&large), sized(&large)]);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].len() + frames[1].len(), 2);
    }

    #[test]
    fn pack_save_frames_degrades_an_oversized_session_to_its_list_columns() {
        let mut huge = detailed_session();
        huge.push_message(
            MessageRole::Assistant,
            "x".repeat(MAX_SAVE_FRAME_BYTES + 1024),
        );
        let frames = pack_save_frames(vec![sized(&huge)]);
        assert_eq!(frames.len(), 1);
        let item = &frames[0][0];
        assert!(!item.wire.detail_loaded);
        assert!(item.wire.messages.is_empty());
        assert!(item.tail.is_none());
        assert!(item.cursor.is_none());
    }

    #[test]
    fn pack_save_frames_still_sends_an_empty_save() {
        let frames = pack_save_frames(Vec::new());
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_empty());
    }

    #[test]
    fn app_file_writes_skip_unchanged_content() {
        let directory = std::env::temp_dir().join(format!("waku-app-file-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let mut written = 0;
        let settings = serde_json::json!({"sidebarWidth": 252.0});

        write_app_file(&settings, &path, &mut written).unwrap();
        assert!(path.exists());
        // A save whose app file content did not move never touches the file.
        fs::remove_file(&path).unwrap();
        write_app_file(&settings, &path, &mut written).unwrap();
        assert!(!path.exists());

        // Changed content writes again.
        let changed = serde_json::json!({"sidebarWidth": 300.0});
        write_app_file(&changed, &path, &mut written).unwrap();
        assert!(path.exists());

        fs::remove_dir_all(&directory).ok();
    }

    const GITHUB_FEATURE_KEYS: [&str; 5] = [
        "github_references_enabled",
        "github_task_pull_requests_enabled",
        "github_browser_enabled",
        "github_inbox_enabled",
        "github_activity_enabled",
    ];

    #[test]
    fn github_features_migrate_legacy_preferences_and_preserve_explicit_overrides() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.github, GitHubFeatures::default());
        for legacy in [false, true] {
            for override_key in [None].into_iter().chain(GITHUB_FEATURE_KEYS.map(Some)) {
                let mut input = serde_json::json!({ "github_enabled": legacy });
                if let Some(key) = override_key {
                    input[key] = (!legacy).into();
                }
                let settings: AppSettings = serde_json::from_value(input.clone()).unwrap();
                let saved = serde_json::to_value(&settings).unwrap();
                assert!(saved.get("github_enabled").is_none());
                for key in GITHUB_FEATURE_KEYS {
                    assert_eq!(
                        saved[key],
                        if Some(key) == override_key {
                            !legacy
                        } else {
                            legacy
                        }
                    );
                }
                // Old monolithic state files use the same migration as app settings.
                let mut state = serde_json::to_value(PersistedState::empty()).unwrap();
                for key in GITHUB_FEATURE_KEYS {
                    state.as_object_mut().unwrap().remove(key);
                }
                state
                    .as_object_mut()
                    .unwrap()
                    .extend(input.as_object().unwrap().clone());
                let restored: PersistedState = serde_json::from_value(state).unwrap();
                assert_eq!(restored.github, settings.github);
            }
        }
    }

    #[test]
    fn github_features_persist_independently_through_settings_and_state() {
        for mask in 0..32 {
            let mut input = serde_json::json!({});
            for (index, key) in GITHUB_FEATURE_KEYS.iter().enumerate() {
                input[key] = (mask & (1 << index) != 0).into();
            }
            let settings: AppSettings = serde_json::from_value(input.clone()).unwrap();
            let mut state = PersistedState::empty();
            state.apply_app_settings(settings);
            let saved = serde_json::to_value(state.app_settings()).unwrap();
            for key in GITHUB_FEATURE_KEYS {
                assert_eq!(saved[key], input[key]);
            }
            let restored: PersistedState =
                serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
            assert_eq!(restored.github, state.github);
            let mut restored = PersistedState::empty();
            restored.apply_app_settings(serde_json::from_value(saved).unwrap());
            assert_eq!(restored.github, state.github);
        }
    }

    #[test]
    fn sidebar_transparency_defaults_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.sidebar_transparency);
        let mut state = PersistedState::empty();
        assert!(!state.sidebar_transparency);
        state.sidebar_transparency = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_transparency"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_transparency")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.sidebar_transparency);
    }

    #[test]
    fn notification_toggles_default_on_and_persist_as_app_preferences() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.notify_turn_finished);
        assert!(defaults.notify_waiting_input);
        let mut state = PersistedState::empty();
        assert!(state.notify_turn_finished);
        assert!(state.notify_waiting_input);
        state.notify_turn_finished = false;
        state.notify_waiting_input = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["notify_turn_finished"], false);
        assert_eq!(settings["notify_waiting_input"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("notify_turn_finished")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.notify_turn_finished);
        assert!(!restored.notify_waiting_input);
    }

    #[test]
    fn sidebar_transparency_amount_defaults_persists_and_clamps() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            defaults.sidebar_transparency_amount,
            DEFAULT_SIDEBAR_TRANSPARENCY_AMOUNT
        );
        let mut state = PersistedState::empty();
        state.sidebar_transparency_amount = 0.4;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(
            settings["sidebar_transparency_amount"].as_f64().unwrap() as f32,
            0.4
        );
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_transparency_amount")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.sidebar_transparency_amount, 0.4);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(AppSettings {
            sidebar_transparency_amount: 9.0,
            ..Default::default()
        });
        assert_eq!(
            restored.sidebar_transparency_amount,
            MAX_SIDEBAR_TRANSPARENCY
        );
    }

    #[test]
    fn border_intensity_defaults_persists_and_clamps() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.border_intensity, DEFAULT_BORDER_INTENSITY);
        let mut state = PersistedState::empty();
        assert_eq!(state.border_intensity, DEFAULT_BORDER_INTENSITY);
        state.border_intensity = 0.25;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["border_intensity"].as_f64().unwrap() as f32, 0.25);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("border_intensity")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.border_intensity, 0.25);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(AppSettings {
            border_intensity: 9.0,
            ..Default::default()
        });
        assert_eq!(restored.border_intensity, MAX_BORDER_INTENSITY);
    }

    #[test]
    fn recent_transcript_limit_defaults_and_persists_locally() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.recent_transcript_limit, 3);
        let mut state = PersistedState::empty();
        assert_eq!(state.recent_transcript_limit, 3);
        state.recent_transcript_limit = 0;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["recent_transcript_limit"], 0);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("recent_transcript_limit")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.recent_transcript_limit, 0);
        restored.apply_app_settings(AppSettings {
            recent_transcript_limit: usize::MAX,
            ..Default::default()
        });
        assert_eq!(restored.recent_transcript_limit, 100);
    }

    #[test]
    fn math_rendering_defaults_on_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.render_math);
        let mut state = PersistedState::empty();
        assert!(state.render_math);
        state.render_math = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["render_math"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("render_math")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.render_math);
    }

    #[test]
    fn response_token_speed_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.show_response_token_speed);
        let mut state = PersistedState::empty();
        assert!(!state.show_response_token_speed);
        state.show_response_token_speed = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["show_response_token_speed"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("show_response_token_speed")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.show_response_token_speed);
    }

    #[test]
    fn merge_sync_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.sync_with_merge);
        let mut state = PersistedState::empty();
        assert!(!state.sync_with_merge);
        state.sync_with_merge = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sync_with_merge"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sync_with_merge")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.sync_with_merge);
    }

    #[test]
    fn auto_resolve_land_conflicts_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.auto_resolve_land_conflicts);
        let mut state = PersistedState::empty();
        assert!(!state.auto_resolve_land_conflicts);
        state.auto_resolve_land_conflicts = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["auto_resolve_land_conflicts"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("auto_resolve_land_conflicts")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.auto_resolve_land_conflicts);
    }

    #[test]
    fn auto_commit_reminder_on_land_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.auto_commit_reminder_on_land);
        let mut state = PersistedState::empty();
        assert!(!state.auto_commit_reminder_on_land);
        state.auto_commit_reminder_on_land = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["auto_commit_reminder_on_land"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("auto_commit_reminder_on_land")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.auto_commit_reminder_on_land);
    }

    #[test]
    fn update_channel_defaults_stable_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.update_channel, UpdateChannel::Stable);
        let mut state = PersistedState::empty();
        assert_eq!(state.update_channel, UpdateChannel::Stable);
        state.update_channel = UpdateChannel::Dev;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["update_channel"], "dev");
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("update_channel")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.update_channel, UpdateChannel::Dev);
    }

    #[test]
    fn open_links_in_mouse_mode_defaults_on_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.terminal_open_links_in_mouse_mode);
        let mut state = PersistedState::empty();
        assert!(state.terminal_open_links_in_mouse_mode);
        state.terminal_open_links_in_mouse_mode = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["terminal_open_links_in_mouse_mode"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("terminal_open_links_in_mouse_mode")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.terminal_open_links_in_mouse_mode);
    }

    #[test]
    fn terminal_link_modifier_defaults_to_primary_and_persists() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            defaults.terminal_link_modifier,
            TerminalLinkModifier::CmdOrCtrl
        );
        for alias in ["\"cmd_or_ctrl\"", "\"cmd\"", "\"ctrl\""] {
            assert_eq!(
                serde_json::from_str::<TerminalLinkModifier>(alias).unwrap(),
                TerminalLinkModifier::CmdOrCtrl
            );
        }
        let mut state = PersistedState::empty();
        state.terminal_link_modifier = TerminalLinkModifier::Alt;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["terminal_link_modifier"], "alt");
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.terminal_link_modifier, TerminalLinkModifier::Alt);
    }

    #[test]
    fn terminal_copy_on_select_defaults_on_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.terminal_copy_on_select);
        let mut state = PersistedState::empty();
        assert!(state.terminal_copy_on_select);
        state.terminal_copy_on_select = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["terminal_copy_on_select"], false);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.terminal_copy_on_select);
    }

    #[test]
    fn new_worktree_default_branch_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.new_worktree_default_branch);
        let mut state = PersistedState::empty();
        assert!(!state.new_worktree_default_branch);
        state.new_worktree_default_branch = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["new_worktree_default_branch"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("new_worktree_default_branch")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.new_worktree_default_branch);
    }

    #[test]
    fn new_worktree_sync_default_branch_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.new_worktree_sync_default_branch);
        let mut state = PersistedState::empty();
        assert!(!state.new_worktree_sync_default_branch);
        assert!(state.new_worktree_sync_branches.is_empty());
        state.new_worktree_sync_default_branch = true;
        state.new_worktree_sync_branches = vec!["develop".to_owned()];
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["new_worktree_sync_default_branch"], true);
        assert_eq!(
            settings["new_worktree_sync_branches"],
            serde_json::json!(["develop"])
        );
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("new_worktree_sync_default_branch")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.new_worktree_sync_default_branch);
        assert_eq!(restored.new_worktree_sync_branches, ["develop"]);
    }

    #[test]
    fn three_finger_swipe_navigation_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.three_finger_swipe_navigation);
        let mut state = PersistedState::empty();
        assert!(!state.three_finger_swipe_navigation);
        state.three_finger_swipe_navigation = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["three_finger_swipe_navigation"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("three_finger_swipe_navigation")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.three_finger_swipe_navigation);
    }

    #[test]
    fn shortcut_selects_no_project_defaults_off_and_round_trips() {
        let older_settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!older_settings.shortcut_selects_no_project);

        let mut state = PersistedState::empty();
        assert!(!state.shortcut_selects_no_project);
        state.shortcut_selects_no_project = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();

        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.shortcut_selects_no_project);
    }

    #[test]
    fn sidebar_employee_groups_default_on_and_persist_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.sidebar_employee_groups);
        let mut state = PersistedState::empty();
        assert!(state.sidebar_employee_groups);
        state.sidebar_employee_groups = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_employee_groups"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_employee_groups")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.sidebar_employee_groups);
    }

    #[test]
    fn sidebar_shortcut_tags_default_on_and_persist_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.sidebar_shortcut_tags);
        let mut state = PersistedState::empty();
        assert!(state.sidebar_shortcut_tags);
        state.sidebar_shortcut_tags = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_shortcut_tags"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_shortcut_tags")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.sidebar_shortcut_tags);
    }

    #[test]
    fn local_workspace_accent_defaults_on_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.local_workspace_accent);
        let mut state = PersistedState::empty();
        assert!(state.local_workspace_accent);
        state.local_workspace_accent = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["local_workspace_accent"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("local_workspace_accent")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.local_workspace_accent);
    }

    #[test]
    fn task_read_delay_defaults_to_immediate_and_preserves_saved_delay() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.task_read_delay, TaskReadDelay::Immediately);

        let mut state = PersistedState::empty();
        assert_eq!(state.task_read_delay, TaskReadDelay::Immediately);
        state.task_read_delay = TaskReadDelay::Short;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["task_read_delay"], "short");
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(
            restored.task_read_delay.duration(),
            Duration::from_millis(1500)
        );

        let legacy = serde_json::from_str(r#"{"task_read_delay_seconds":4}"#).unwrap();
        restored.apply_app_settings(legacy);
        assert_eq!(restored.task_read_delay, TaskReadDelay::Long);
        assert_eq!(restored.task_read_delay.duration(), Duration::from_secs(3));
        let settings = serde_json::to_value(restored.app_settings()).unwrap();
        assert_eq!(settings["task_read_delay"], "long");
        assert!(settings.get("task_read_delay_seconds").is_none());
    }

    #[test]
    fn sidebar_day_start_defaults_to_four_and_round_trips_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.sidebar_day_start_hour, 4);
        let mut state = PersistedState::empty();
        assert_eq!(state.sidebar_day_start_hour, 4);
        for hour in 0..=6 {
            state.sidebar_day_start_hour = hour;
            let settings = serde_json::to_value(state.app_settings()).unwrap();
            assert_eq!(settings["sidebar_day_start_hour"], hour);
            let mut restored = PersistedState::empty();
            restored.apply_app_settings(serde_json::from_value(settings).unwrap());
            assert_eq!(restored.sidebar_day_start_hour, hour);
        }
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_day_start_hour")
                .is_none()
        );
        state.apply_app_settings(serde_json::from_str(r#"{"sidebar_day_start_hour":99}"#).unwrap());
        assert_eq!(state.sidebar_day_start_hour, 6);
    }

    #[test]
    fn sidebar_related_tasks_default_off_and_round_trip_in_settings() {
        let mut state = PersistedState::empty();
        assert!(!state.sidebar_group_related_tasks);
        state.sidebar_group_related_tasks = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_group_related_tasks"], true);

        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.sidebar_group_related_tasks);
        restored.apply_app_settings(serde_json::from_str("{}").unwrap());
        assert!(!restored.sidebar_group_related_tasks);
    }

    #[test]
    fn sidebar_composer_drafts_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.sidebar_composer_drafts);
        let mut state = PersistedState::empty();
        assert!(!state.sidebar_composer_drafts);
        state.sidebar_composer_drafts = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_composer_drafts"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_composer_drafts")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.sidebar_composer_drafts);
    }

    #[test]
    fn composer_paste_submit_defaults_off_and_persists_the_trigger() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.composer_paste_submit_enabled);
        assert_eq!(defaults.composer_paste_submit_word, "bo");

        let mut state = PersistedState::empty();
        assert!(!state.composer_paste_submit_enabled);
        state.composer_paste_submit_enabled = true;
        state.composer_paste_submit_word = "send now".into();

        let saved = serde_json::to_string(&state.app_settings()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_str(&saved).unwrap());
        assert!(restored.composer_paste_submit_enabled);
        assert_eq!(restored.composer_paste_submit_word, "send now");
    }

    #[test]
    fn composer_enter_steers_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.composer_enter_steers);
        let mut state = PersistedState::empty();
        assert!(!state.composer_enter_steers);
        state.composer_enter_steers = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["composer_enter_steers"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("composer_enter_steers")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.composer_enter_steers);
    }

    #[test]
    fn tool_call_visibility_is_a_local_preference_with_a_show_all_default() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.tool_call_visibility, ToolCallVisibility::ShowAll);
        let mut state = PersistedState::empty();
        state.tool_call_visibility = ToolCallVisibility::Zen;
        let encoded = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(encoded["tool_call_visibility"], "zen");
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(encoded).unwrap());
        assert_eq!(restored.tool_call_visibility, ToolCallVisibility::Zen);
    }

    #[test]
    fn transcript_keep_scroll_on_send_defaults_off_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.transcript_keep_scroll_on_send);
        let mut state = PersistedState::empty();
        assert!(!state.transcript_keep_scroll_on_send);
        state.transcript_keep_scroll_on_send = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["transcript_keep_scroll_on_send"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("transcript_keep_scroll_on_send")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.transcript_keep_scroll_on_send);
    }

    #[test]
    fn transcript_compact_on_send_preserves_legacy_default_and_round_trips() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.transcript_compact_on_send);
        let mut state = PersistedState::empty();
        assert!(!state.transcript_compact_on_send);
        state.transcript_compact_on_send = true;
        state.transcript_keep_scroll_on_send = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["transcript_compact_on_send"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("transcript_compact_on_send")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.transcript_compact_on_send);
        assert!(restored.transcript_keep_scroll_on_send);
    }

    #[test]
    fn composer_dictation_defaults_on_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.composer_dictation_enabled);
        let mut state = PersistedState::empty();
        assert!(state.composer_dictation_enabled);
        state.composer_dictation_enabled = false;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["composer_dictation_enabled"], false);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("composer_dictation_enabled")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(!restored.composer_dictation_enabled);
    }

    #[test]
    fn composer_dictation_experiment_defaults_off_even_with_a_legacy_enabled_preference() {
        let defaults: AppSettings =
            serde_json::from_str(r#"{"composer_dictation_enabled":true}"#).unwrap();
        assert!(defaults.composer_dictation_enabled);
        assert!(!defaults.composer_dictation_experiment_enabled);
        let mut state = PersistedState::empty();
        assert!(!state.composer_dictation_experiment_enabled);
        state.composer_dictation_experiment_enabled = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["composer_dictation_experiment_enabled"], true);
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("composer_dictation_experiment_enabled")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.composer_dictation_experiment_enabled);
        restored.composer_dictation_experiment_enabled = false;
        let settings = restored.app_settings();
        state.apply_app_settings(settings);
        assert!(!state.composer_dictation_experiment_enabled);
    }

    #[test]
    fn title_rewrites_default_off_and_persist_as_a_setting() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.title_rewrites_enabled);
        let mut state = PersistedState::empty();
        assert!(!state.title_rewrites_enabled);
        state.title_rewrites_enabled = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["title_rewrites_enabled"], true);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.title_rewrites_enabled);
    }

    #[test]
    fn phase_routing_defaults_off_and_persists_as_a_setting() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.phase_routing_enabled);
        let mut state = PersistedState::empty();
        assert!(!state.phase_routing_enabled);
        state.phase_routing_enabled = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["phase_routing_enabled"], true);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.phase_routing_enabled);
    }

    #[test]
    fn sidebar_draft_preview_color_defaults_subtle_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            defaults.sidebar_draft_preview_color,
            SidebarDraftPreviewColor::Subtle
        );
        let mut state = PersistedState::empty();
        assert_eq!(
            state.sidebar_draft_preview_color,
            SidebarDraftPreviewColor::Subtle
        );
        state.sidebar_draft_preview_color = SidebarDraftPreviewColor::Loud;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["sidebar_draft_preview_color"], "loud");
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("sidebar_draft_preview_color")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(
            restored.sidebar_draft_preview_color,
            SidebarDraftPreviewColor::Loud
        );
    }

    #[test]
    fn default_workspace_defaults_to_last_used_and_persists_as_an_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.default_workspace, DefaultWorkspace::LastUsed);
        let mut state = PersistedState::empty();
        assert_eq!(state.default_workspace, DefaultWorkspace::LastUsed);
        state.default_workspace = DefaultWorkspace::NewWorktree;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["default_workspace"], "new_worktree");
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("default_workspace")
                .is_none()
        );
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.default_workspace, DefaultWorkspace::NewWorktree);
    }

    #[test]
    fn terminal_font_size_follows_code_size_until_it_differs() {
        // Settings files written before the terminal size existed carry no
        // value, and the resolved size is the code size.
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.terminal_font_size, None);
        let state = PersistedState::empty();
        assert_eq!(state.terminal_font_size, None);
        assert_eq!(state.terminal_font_size(), DEFAULT_CODE_FONT_SIZE);

        // A distinct size round-trips through app.json as an override.
        let mut state = PersistedState::empty();
        state.terminal_font_size = Some(16.0);
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["terminal_font_size"], 16.0);
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.terminal_font_size(), 16.0);

        // A stored value equal to the code size collapses back to the linked
        // `None`, so it keeps following later code-size changes.
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(
            serde_json::from_str(r#"{"code_font_size": 15.0, "terminal_font_size": 15.0}"#)
                .unwrap(),
        );
        assert_eq!(restored.terminal_font_size, None);
        restored.code_font_size = 18.0;
        assert_eq!(restored.terminal_font_size(), 18.0);
    }

    #[test]
    fn voice_scratchpad_margin_double_click_defaults_off_and_persists_as_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.voice_scratchpad_margin_double_click_enabled);

        let mut state = PersistedState::empty();
        assert!(!state.voice_scratchpad_margin_double_click_enabled);
        state.voice_scratchpad_margin_double_click_enabled = true;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(
            settings["voice_scratchpad_margin_double_click_enabled"],
            true
        );
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("voice_scratchpad_margin_double_click_enabled")
                .is_none()
        );

        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.voice_scratchpad_margin_double_click_enabled);
    }

    #[test]
    fn press_to_talk_defaults_off_and_round_trips_as_app_preference() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!defaults.press_to_talk_enabled);
        assert_eq!(
            defaults.voice_transcription_backend,
            VoiceTranscriptionBackend::AiGateway
        );

        let mut state = PersistedState::empty();
        assert!(!state.press_to_talk_enabled);
        assert_eq!(
            state.voice_transcription_backend,
            VoiceTranscriptionBackend::AiGateway
        );
        state.press_to_talk_enabled = true;
        state.voice_transcription_backend = VoiceTranscriptionBackend::Whistle;
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(settings["press_to_talk_enabled"], true);
        assert_eq!(settings["voice_transcription_backend"], "whistle");
        assert!(
            serde_json::to_value(state.app_state())
                .unwrap()
                .get("press_to_talk_enabled")
                .is_none()
        );

        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert!(restored.press_to_talk_enabled);
        assert_eq!(
            restored.voice_transcription_backend,
            VoiceTranscriptionBackend::Whistle
        );
    }

    #[test]
    fn qa_setup_and_checkout_survive_desktop_state_round_trip() {
        use waku_protocol::{
            git::{CommitEntry, CreatedWorktree},
            workspace::{QaCheckout, QaConfig},
        };
        let legacy: QaConfig = serde_json::from_value(serde_json::json!({
            "devCommand": "bun dev", "installCommand": "", "branch": "dev",
            "primaryCheckout": true, "dependenciesReady": true,
            "provider": "claude", "model": "legacy-model"
        })).unwrap();
        assert!(legacy.ready_branch.is_empty());
        assert_eq!(legacy.dev_command, "bun dev");
        let saved = serde_json::to_value(legacy).unwrap();
        for key in ["primaryCheckout", "dependenciesReady", "provider", "model"] {
            assert!(saved.get(key).is_none());
        }
        let project_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let config = QaConfig {
            dev_command: "pnpm dev".into(),
            install_command: "pnpm install --frozen-lockfile".into(),
            branch: "dev".into(),
            ready_branch: "next".into(),
            server_url: "http://localhost:3000".into(),
            ..Default::default()
        };
        let record = QaSessionRecord {
            project_id,
            session_id,
            config: config.clone(),
            checkout: QaCheckout {
                session_id: Some(session_id),
                original_head: Some("original".into()),
                original_branch: Some("refs/heads/dev".into()),
                base_branch: "trunk".into(),
                base_sha: "base".into(),
                qa_branch: "dev".into(),
                commit: CommitEntry {
                    sha: "reviewed".into(),
                    short_sha: "reviewed".into(),
                    subject: "Feature".into(),
                    body: "Test-Plan: open the preview".into(),
                    author: "Author".into(),
                    author_email: "author@example.test".into(),
                    authored_at: 1,
                    additions: 1,
                    deletions: 0,
                },
                worktree: CreatedWorktree {
                    path: PathBuf::from("/tmp/qa-checkout"),
                    name: "qa-checkout".into(),
                    lfs_skipped: false,
                },
            },
        };
        let mut state = PersistedState::empty();
        state.qa_configs.insert(project_id, config.clone());
        state.qa_sessions.insert(session_id, record);
        let saved = serde_json::to_vec(&state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_slice(&saved).unwrap());
        assert_eq!(restored.qa_configs[&project_id], config);
        assert_eq!(
            restored.qa_sessions[&session_id].checkout.commit.sha,
            "reviewed"
        );
        assert_eq!(restored.qa_sessions[&session_id].checkout.base_sha, "base");
        assert_eq!(
            restored.qa_sessions[&session_id]
                .checkout
                .original_head
                .as_deref(),
            Some("original")
        );
        assert_eq!(
            restored.qa_sessions[&session_id].checkout.session_id,
            Some(session_id)
        );
        assert_eq!(restored.qa_sessions[&session_id].project_id, project_id);
        assert_eq!(restored.qa_sessions[&session_id].config, config);
        assert!(restored.qa_session_ids.contains(&session_id));
        // Ending a review drops the checkout record, but its conversation
        // must stay hidden after the next app restart.
        restored.qa_sessions.remove(&session_id);
        let saved = serde_json::to_vec(&restored.app_state()).unwrap();
        let mut finished = PersistedState::empty();
        finished.apply_app_state(serde_json::from_slice(&saved).unwrap());
        assert!(finished.qa_sessions.is_empty());
        assert!(finished.qa_session_ids.contains(&session_id));
        let legacy: AppState = serde_json::from_str(r#"{"app_state_version":1}"#).unwrap();
        assert!(legacy.qa_configs.is_empty());
        assert!(legacy.qa_sessions.is_empty());
        assert!(legacy.qa_session_ids.is_empty());
    }

    #[test]
    fn custom_commands_round_trip_through_app_settings() {
        let mut state = PersistedState::empty();
        let mut command = CustomCommand::new("git status".to_owned());
        command.name = Some("Status".to_owned());
        command.icon = CustomCommandIcon::Zap;
        command.shell = Some("/bin/zsh".to_owned());
        command.close_on_success = true;
        state.custom_commands = vec![command.clone()];

        let settings = serde_json::to_value(state.app_settings()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.custom_commands, vec![command]);

        // Settings files written before commands existed carry no list.
        let legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.custom_commands.is_empty());

        // Commands written before icons existed default to the terminal.
        let legacy: CustomCommand = serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "script": "echo hi"
        }))
        .unwrap();
        assert_eq!(legacy.icon, CustomCommandIcon::Terminal);
    }

    #[test]
    fn voice_briefing_models_round_trip_and_keep_custom_ids() {
        assert_eq!(
            VoiceBriefingSummaryModel::from_model_id("google/gemini-3-flash"),
            VoiceBriefingSummaryModel::Gemini3Flash
        );
        assert_eq!(
            VoiceBriefingSummaryModel::from_model_id("acme/briefing-model"),
            VoiceBriefingSummaryModel::Custom
        );
        assert_eq!(
            VoiceBriefingTtsModel::Custom.model_id(),
            None,
            "custom TTS IDs are stored separately from the built-in enum"
        );

        let mut state = PersistedState::empty();
        state.voice_briefing_summary_model = "acme/briefing-model".to_owned();
        state.voice_briefing_summary_custom = true;
        state.voice_briefing_tts_model = VoiceBriefingTtsModel::Custom;
        state.voice_briefing_tts_custom_model = "acme/voice-model".to_owned();
        state
            .voice_briefing_tts_voices
            .insert("custom".to_owned(), "narrator".to_owned());
        state.voice_briefing_tts_voices.insert(
            VoiceBriefingTtsModel::Flash.model_id().unwrap().to_owned(),
            "Puck".to_owned(),
        );
        state.voice_briefing_phonon_voice = "LMDIYE0Oa377Qh6Z".to_owned();
        let settings = serde_json::to_value(state.app_settings()).unwrap();

        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.voice_briefing_summary_model, "acme/briefing-model");
        assert!(restored.voice_briefing_summary_custom);
        assert_eq!(
            restored.voice_briefing_tts_model,
            VoiceBriefingTtsModel::Custom
        );
        assert_eq!(restored.voice_briefing_tts_custom_model, "acme/voice-model");
        assert_eq!(
            restored.voice_briefing_tts_voices,
            state.voice_briefing_tts_voices
        );
        assert_eq!(
            restored.voice_briefing_phonon_voice,
            state.voice_briefing_phonon_voice
        );

        let legacy: AppSettings = serde_json::from_str(
            r#"{
                "voice_briefing_summary_model": "acme/legacy-model",
                "voice_briefing_tts_model": "flash_lite"
            }"#,
        )
        .unwrap();
        assert!(!legacy.voice_briefing_summary_custom);
        assert_eq!(
            legacy.voice_briefing_tts_model,
            VoiceBriefingTtsModel::FlashLite
        );
        assert!(legacy.voice_briefing_tts_custom_model.is_empty());
        assert!(legacy.voice_briefing_tts_voices.is_empty());
        assert!(legacy.voice_briefing_phonon_voice.is_empty());
    }

    #[test]
    fn saved_piper_settings_migrate_to_phonon() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "voice_briefing_tts_model": "piper",
            "voice_briefing_piper_voice": "en_US-libritts-high",
            "voice_briefing_piper_speaker": 42,
            "voice_briefing_volume": 0.5,
        }))
        .unwrap();

        let mut state = PersistedState::empty();
        state.apply_app_settings(settings);
        assert_eq!(state.voice_briefing_tts_model, VoiceBriefingTtsModel::Phonon);
        assert!(state.voice_briefing_phonon_voice.is_empty());
        assert_eq!(state.voice_briefing_volume, 0.5);

        let saved = serde_json::to_value(state.app_settings()).unwrap();
        assert_eq!(saved["voice_briefing_tts_model"], "phonon");
    }

    #[test]
    fn briefing_sleep_window_wraps_and_playback_settings_persist() {
        let overnight = VoiceBriefingSleepWindow::default();
        for minute in [22 * 60, 23 * 60 + 59, 0, 7 * 60 - 1] {
            assert!(overnight.contains(minute));
        }
        for minute in [7 * 60, 12 * 60, 22 * 60 - 1] {
            assert!(!overnight.contains(minute));
        }
        let midnight_end = VoiceBriefingSleepWindow {
            start_minute: 22 * 60,
            end_minute: 1440,
        };
        assert!(midnight_end.contains(23 * 60));
        assert!(!midnight_end.contains(0));
        let midnight_start = VoiceBriefingSleepWindow {
            start_minute: 1440,
            end_minute: 7 * 60,
        };
        assert!(midnight_start.contains(0));
        assert!(!midnight_start.contains(7 * 60));
        let daytime = VoiceBriefingSleepWindow {
            start_minute: 9 * 60,
            end_minute: 17 * 60,
        };
        assert!(daytime.contains(9 * 60));
        assert!(!daytime.contains(17 * 60));
        assert!(
            !VoiceBriefingSleepWindow {
                start_minute: 0,
                end_minute: 0
            }
            .contains(0)
        );
        let mut state = PersistedState::empty();
        state.voice_briefing_volume = 0.25;
        state.voice_briefing_sleep_window = Some(overnight);
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(restored.voice_briefing_volume, 0.25);
        assert_eq!(restored.voice_briefing_sleep_window, Some(overnight));
        let legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            legacy.voice_briefing_volume,
            DEFAULT_COMPLETION_SOUND_VOLUME
        );
        assert!(legacy.voice_briefing_sleep_window.is_none());
    }

    #[test]
    fn suggested_prompts_round_trip_through_app_settings() {
        let mut state = PersistedState::empty();
        state
            .suggested_prompts
            .insert("run-tests".to_owned(), "Run the focused tests".to_owned());
        state
            .automatic_suggested_actions
            .insert("run-tests".to_owned(), 97);
        state
            .disabled_suggested_actions
            .insert("fix-errors".to_owned());

        state
            .suggested_prompt_labels
            .insert("run-tests".into(), "Test it".into());
        state.suggested_prompt_conditions.insert(
            "run-tests".into(),
            "The changed behavior needs verification.".into(),
        );
        let settings = serde_json::to_value(state.app_settings()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(serde_json::from_value(settings).unwrap());
        assert_eq!(
            restored.suggested_prompt_labels,
            state.suggested_prompt_labels
        );
        assert_eq!(
            restored.suggested_prompt_conditions,
            state.suggested_prompt_conditions
        );
        assert_eq!(restored.suggested_prompts, state.suggested_prompts);
        assert_eq!(
            restored.automatic_suggested_actions,
            state.automatic_suggested_actions
        );
        assert_eq!(
            restored.disabled_suggested_actions,
            state.disabled_suggested_actions
        );

        let legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.suggested_prompts.is_empty());
        assert!(legacy.suggested_prompt_labels.is_empty());
        assert!(legacy.suggested_prompt_conditions.is_empty());
        assert!(legacy.automatic_suggested_actions.is_empty());
        assert!(legacy.disabled_suggested_actions.is_empty());

        let mut invalid = legacy;
        invalid
            .automatic_suggested_actions
            .insert("push".to_owned(), 1);
        restored.apply_app_settings(invalid);
        assert_eq!(restored.automatic_suggested_actions.get("push"), Some(&80));
    }

    #[test]
    fn custom_command_display_name_falls_back_to_the_script() {
        let mut command = CustomCommand::new("make test".to_owned());
        assert_eq!(command.display_name(), "make test");
        command.name = Some("   ".to_owned());
        assert_eq!(command.display_name(), "make test");
        command.name = Some("Tests".to_owned());
        assert_eq!(command.display_name(), "Tests");
    }

    #[test]
    fn desktop_settings_paths_are_build_specific() {
        let app_settings_path = default_app_settings_path();
        let legacy_settings_paths = default_legacy_settings_paths();

        #[cfg(debug_assertions)]
        {
            let state_path = StateStore::default_path();
            assert_eq!(app_settings_path, state_path.with_file_name("app.json"));
            assert_eq!(
                legacy_settings_paths,
                [state_path.with_file_name("settings.json")]
            );
        }

        #[cfg(not(debug_assertions))]
        {
            assert_eq!(
                app_settings_path,
                configuration_directory().join("app.json")
            );
            assert_eq!(
                legacy_settings_paths,
                [configuration_directory().join("settings.json")]
            );
        }
    }

    #[test]
    fn legacy_app_state_defaults_sidebar_presentation() {
        let state: AppState = serde_json::from_str(r#"{"app_state_version":1}"#).unwrap();

        assert_eq!(state.sidebar_grouping, SidebarGrouping::Date);
        assert_eq!(state.sidebar_ordering, SidebarOrdering::LastUpdated);
        assert_eq!(state.last_runtime_mode, RuntimeMode::AutoAcceptEdits);

        let state: AppState = serde_json::from_str(
            r#"{"app_state_version":1,"sidebar_grouping":"updated","sidebar_ordering":"oldest"}"#,
        )
        .unwrap();
        assert_eq!(state.sidebar_grouping, SidebarGrouping::Date);
        assert_eq!(state.sidebar_ordering, SidebarOrdering::LastCreated);
    }

    #[test]
    fn restoring_boss_does_not_seed_missing_task_defaults() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let mut boss = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        boss.boss_managed = true;
        boss.model = Some("boss-model".into());
        boss.reasoning_effort = Some("high".into());
        state.selected_session = Some(boss.id);
        state.push_session(boss);

        state.backfill_remembered_selection();
        let draft = state.new_session(state.projects[0].id, ProviderKind::Codex);
        assert_eq!(draft.model, None);
        assert_eq!(draft.reasoning_effort, None);
    }

    #[test]
    fn new_tasks_inherit_the_remembered_access_mode() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        state.last_runtime_mode = RuntimeMode::Ask;

        let session = state.new_session(state.projects[0].id, ProviderKind::OpenCode);

        assert_eq!(session.runtime_mode, RuntimeMode::Ask);
        assert_eq!(state.app_state().last_runtime_mode, RuntimeMode::Ask);
    }

    #[test]
    fn new_tasks_reopen_the_workspace_last_chosen_for_their_project() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        let other = Project::from_path(PathBuf::from("/tmp/other"));
        let other_id = other.id;
        state.projects.push(other);

        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned()),
            },
        );

        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(
            session.workspace,
            SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned())
            }
        );
        assert_eq!(
            state.remembered_base_branch(project_id),
            Some("develop".to_owned())
        );

        // A project without a remembered choice keeps the default.
        let session = state.new_session(other_id, ProviderKind::Codex);
        assert_eq!(session.workspace, SessionWorkspace::Local);
        assert_eq!(state.remembered_base_branch(other_id), None);
    }

    #[test]
    fn new_worktree_default_branch_skips_the_remembered_base() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned()),
            },
        );

        state.new_worktree_default_branch = true;

        // `None` resolves the repository's default branch on the daemon.
        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(
            session.workspace,
            SessionWorkspace::NewWorktree { base_branch: None }
        );
        assert_eq!(state.remembered_base_branch(project_id), None);
    }

    #[test]
    fn switching_back_to_local_overwrites_the_mode_but_keeps_the_base() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;

        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned()),
            },
        );
        state.remember_workspace(project_id, &SessionWorkspace::Local);

        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(session.workspace, SessionWorkspace::Local);
        // The base is its own memory: a Local pick does not erase it, so
        // reopening a worktree still forks from the last picked branch.
        assert_eq!(
            state.remembered_base_branch(project_id),
            Some("develop".to_owned())
        );
    }

    #[test]
    fn local_default_starts_every_task_on_the_checkout() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned()),
            },
        );

        state.default_workspace = DefaultWorkspace::Local;

        // A remembered worktree loses to the setting; the base memory is
        // untouched for when the setting changes back.
        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(session.workspace, SessionWorkspace::Local);
        assert_eq!(
            state.remembered_base_branch(project_id),
            Some("develop".to_owned())
        );
    }

    #[test]
    fn worktree_default_starts_every_task_in_a_worktree() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        let other = Project::from_path(PathBuf::from("/tmp/other"));
        let other_id = other.id;
        state.projects.push(other);
        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned()),
            },
        );
        state.remember_workspace(other_id, &SessionWorkspace::Local);

        state.default_workspace = DefaultWorkspace::NewWorktree;

        // The remembered base branch still applies per project; a project
        // that only ever chose Local — or never chose — forks from the
        // repository's default branch.
        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(
            session.workspace,
            SessionWorkspace::NewWorktree {
                base_branch: Some("develop".to_owned())
            }
        );
        let session = state.new_session(other_id, ProviderKind::Codex);
        assert_eq!(
            session.workspace,
            SessionWorkspace::NewWorktree { base_branch: None }
        );
    }

    #[test]
    fn materialized_worktrees_and_projectless_projects_are_not_remembered() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;

        // A materialized worktree is the result of a choice, not a choice.
        state.remember_workspace(
            project_id,
            &SessionWorkspace::Worktree {
                path: PathBuf::from("/tmp/worktree"),
                name: "worktree".to_owned(),
                branch: Some("feature".to_owned()),
                base_branch: None,
                adopted_by: None,
                borrowed: false,
            },
        );
        let session = state.new_session(project_id, ProviderKind::Codex);
        assert_eq!(session.workspace, SessionWorkspace::Local);

        // A remembered worktree must not reach a projectless task: it has
        // no repository to fork from.
        let projectless_root =
            waku_protocol::projectless::workspace_root().expect("workspace root is initialized");
        let projectless = Project::from_path(projectless_root.join("2026-09-13/task"));
        let projectless_id = projectless.id;
        state.projects.push(projectless);
        state.remember_workspace(
            projectless_id,
            &SessionWorkspace::NewWorktree { base_branch: None },
        );
        let session = state.new_session(projectless_id, ProviderKind::Codex);
        assert_eq!(session.workspace, SessionWorkspace::Local);
    }

    #[test]
    fn unseen_completions_survive_an_app_state_round_trip() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.unseen_completions.insert(session_id, 42);
        state.unseen_completions.insert(Uuid::new_v4(), 7);
        let pending_read = PendingTaskCompletionRead {
            turn_id: Uuid::new_v4(),
            read: true,
        };
        state
            .pending_task_completion_reads
            .insert(session_id, pending_read);
        let report_id = Uuid::new_v4();
        state.boss_chat_received_results.insert(report_id);

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.sessions.clone_from(&state.sessions);
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        restored.migrate_loaded();

        // The live task keeps its stamp; the stamp for a task deleted while
        // the app was away is pruned on load.
        assert_eq!(restored.unseen_completions.len(), 1);
        assert_eq!(restored.unseen_completions[&session_id], 42);
        assert_eq!(
            restored.pending_task_completion_reads[&session_id],
            pending_read
        );
        assert!(restored.boss_chat_received_results.contains(&report_id));
        assert!(!restored.boss_chat_seen_events.contains(&report_id));
    }

    #[test]
    fn recent_sessions_survive_an_app_state_round_trip() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        let older = state.sessions[0].id;
        let newer = state.new_session(project_id, ProviderKind::Codex);
        let newer_id = newer.id;
        state.sessions.push(newer);
        state.recent_sessions = vec![newer_id, older, Uuid::new_v4()];

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.sessions.clone_from(&state.sessions);
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        restored.migrate_loaded();

        // Order survives the round trip; the slot for a task deleted while
        // the app was away is pruned on load.
        assert_eq!(restored.recent_sessions, vec![newer_id, older]);
    }

    #[test]
    fn project_recency_survives_restart_without_the_original_tasks() {
        let mut state = PersistedState::empty();
        let alpha = Uuid::new_v4();
        let beta = Uuid::new_v4();
        state.record_project_access(alpha);
        state.record_project_access(beta);
        state.record_project_access(alpha);

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        restored.migrate_loaded();

        assert_eq!(restored.recent_projects, vec![alpha, beta]);
    }

    #[test]
    fn new_task_project_frequency_decays_and_survives_restart() {
        const MONTH: u64 = 30 * 24 * 60 * 60;
        let mut state = PersistedState::empty();
        let frequent = Uuid::new_v4();
        let occasional = Uuid::new_v4();
        for _ in 0..4 {
            state.record_new_task_project_pick(frequent, MONTH);
        }
        state.record_new_task_project_pick(occasional, MONTH * 2);
        assert_eq!(state.new_task_project_score(frequent, MONTH * 2), 2.0);
        assert!(
            state.new_task_project_score(frequent, MONTH * 2)
                > state.new_task_project_score(occasional, MONTH * 2)
        );

        let mut app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state.clone()).unwrap());
        assert_eq!(restored.new_task_project_score(frequent, MONTH * 3), 1.0);
        // A newer choice can overtake an old habit; repeated picks of the
        // same project count, including after restoring the client state.
        restored.record_new_task_project_pick(occasional, MONTH * 3);
        assert_eq!(restored.new_task_project_score(occasional, MONTH * 3), 1.5);
        restored.record_new_task_project_pick(occasional, MONTH * 3);
        assert_eq!(restored.new_task_project_score(occasional, MONTH * 3), 2.5);
        // Clock rollback must not inflate a score.
        assert_eq!(restored.new_task_project_score(occasional, 0), 2.5);

        // Older app.json files have no usage history and retain recency ordering.
        app_state
            .as_object_mut()
            .unwrap()
            .remove("new_task_project_uses");
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        assert_eq!(restored.new_task_project_score(frequent, MONTH * 3), 0.0);
    }

    #[test]
    fn picker_usage_survives_restart_and_defaults_for_older_state() {
        let mut state = PersistedState::empty();
        state
            .slash_command_uses
            .entry("review".into())
            .or_default()
            .record(1);
        state
            .sync_branch_uses
            .entry("/repo".into())
            .or_default()
            .entry("main".into())
            .or_default()
            .record(1);

        let project = Uuid::new_v4();
        state
            .sync_branch_project_uses
            .entry(project)
            .or_default()
            .record(1);

        let mut encoded = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(encoded.clone()).unwrap());
        assert_eq!(restored.slash_command_uses["review"].score_at(1), 1.0);
        assert_eq!(restored.sync_branch_uses["/repo"]["main"].score_at(1), 1.0);

        assert_eq!(restored.sync_branch_project_uses[&project].score_at(1), 1.0);

        let fields = encoded.as_object_mut().unwrap();
        fields.remove("slash_command_uses");
        fields.remove("sync_branch_uses");
        fields.remove("sync_branch_project_uses");
        restored.apply_app_state(serde_json::from_value(encoded).unwrap());
        assert!(restored.slash_command_uses.is_empty());
        assert!(restored.sync_branch_uses.is_empty());
        assert!(restored.sync_branch_project_uses.is_empty());
    }

    #[test]
    fn mention_frequency_is_project_scoped_and_survives_restart() {
        let project = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut state = PersistedState::empty();
        state.record_mention_use(project, "file:README.md".into());
        state.record_mention_use(project, "file:README.md".into());
        state.record_mention_use(other, "file:README.md".into());
        let mut saved = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(saved.clone()).unwrap());
        assert_eq!(restored.mention_uses[&project]["file:README.md"], 2);
        assert_eq!(restored.mention_uses[&other]["file:README.md"], 1);
        restored.record_mention_use(project, "file:README.md".into());
        assert_eq!(restored.mention_uses[&project]["file:README.md"], 3);
        saved.as_object_mut().unwrap().remove("mention_uses");
        restored.apply_app_state(serde_json::from_value(saved).unwrap());
        assert!(restored.mention_uses.is_empty());
    }

    #[test]
    fn project_script_recency_survives_an_app_state_round_trip() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.record_project_script_use(project_id, "package.json\0build\0npm run build");
        state.record_project_script_use(project_id, "Makefile\0check\0make check");

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());

        assert_eq!(
            restored.recent_project_script_rank(project_id, "Makefile\0check\0make check"),
            Some(0)
        );
        assert_eq!(
            restored.recent_project_script_rank(project_id, "package.json\0build\0npm run build"),
            Some(1)
        );
    }

    #[test]
    fn pages_and_briefed_survive_an_app_state_round_trip() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.drafts_page = true;
        state.inbox_open = true;
        state.briefed_messages = vec![Uuid::new_v4(), Uuid::new_v4()];
        state.sidebar_collapsed_groups = vec![
            PersistedSidebarGroup::Project(project_id),
            PersistedSidebarGroup::Date(2),
            PersistedSidebarGroup::Pinned,
        ];
        state
            .sidebar_archived_employees
            .extend([Uuid::new_v4(), Uuid::new_v4()]);

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());

        assert!(restored.drafts_page);
        assert!(restored.inbox_open);
        assert!(!restored.automations_page);
        assert_eq!(restored.briefed_messages.len(), 2);
        assert_eq!(
            restored.sidebar_collapsed_groups,
            vec![
                PersistedSidebarGroup::Project(project_id),
                PersistedSidebarGroup::Date(2),
                PersistedSidebarGroup::Pinned,
            ]
        );
        assert_eq!(
            restored.sidebar_archived_employees,
            state.sidebar_archived_employees
        );
    }

    #[test]
    fn errands_default_collapsed_migrates_once_and_preserves_expansion() {
        let legacy: AppState =
            serde_json::from_str(r#"{"app_state_version":1,"sidebar_collapsed_groups":[]}"#)
                .unwrap();
        let mut state = PersistedState::empty();
        state.apply_app_state(legacy);
        assert_eq!(
            state.sidebar_collapsed_groups,
            vec![PersistedSidebarGroup::Errands]
        );
        state.sidebar_collapsed_groups.clear();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(
            serde_json::from_value(serde_json::to_value(state.app_state()).unwrap()).unwrap(),
        );
        assert!(restored.sidebar_collapsed_groups.is_empty());
    }

    #[test]
    fn chat_intro_dismissals_round_trip_independently() {
        let mut state = PersistedState::empty();
        let legacy = serde_json::from_str(r#"{"app_state_version":1}"#).unwrap();
        state.apply_app_state(legacy);
        assert!(!state.boss_intro_dismissed);
        assert!(!state.counsel_intro_dismissed);

        for (boss, counsel) in [(true, false), (false, true), (true, true)] {
            state.boss_intro_dismissed = boss;
            state.counsel_intro_dismissed = counsel;
            let encoded = serde_json::to_value(state.app_state()).unwrap();
            let mut restored = PersistedState::empty();
            restored.apply_app_state(serde_json::from_value(encoded).unwrap());
            assert_eq!(
                (restored.boss_intro_dismissed, restored.counsel_intro_dismissed),
                (boss, counsel)
            );
        }
    }

    #[test]
    fn collapsed_sidebar_groups_default_only_when_absent() {
        // A state file written before the field existed restores the
        // launch set.
        let app_state: AppState = serde_json::from_str(r#"{"app_state_version":1}"#).unwrap();
        assert_eq!(
            app_state.sidebar_collapsed_groups,
            default_sidebar_collapsed_groups()
        );

        // A saved `[]` is "expanded everything" — it must not refold.
        let mut state = PersistedState::empty();
        state.sidebar_collapsed_groups.clear();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(
            serde_json::from_value(serde_json::to_value(state.app_state()).unwrap()).unwrap(),
        );
        assert!(restored.sidebar_collapsed_groups.is_empty());
    }

    #[test]
    fn project_workspaces_survive_an_app_state_round_trip() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("main".to_owned()),
            },
        );

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.projects.clone_from(&state.projects);
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());

        let session = restored.new_session(project_id, ProviderKind::Codex);
        assert_eq!(
            session.workspace,
            SessionWorkspace::NewWorktree {
                base_branch: Some("main".to_owned())
            }
        );
    }

    #[test]
    fn worktree_bases_backfill_from_a_pre_split_app_state() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.projects[0].id;
        state.remember_workspace(
            project_id,
            &SessionWorkspace::NewWorktree {
                base_branch: Some("main".to_owned()),
            },
        );

        // A state file written before `project_worktree_bases` existed
        // carries the base only inside the workspace-mode memory.
        let mut app_state = serde_json::to_value(state.app_state()).unwrap();
        app_state
            .as_object_mut()
            .unwrap()
            .remove("project_worktree_bases");
        let mut restored = PersistedState::empty();
        restored.projects.clone_from(&state.projects);
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        restored.migrate_loaded();

        assert_eq!(
            restored.remembered_base_branch(project_id),
            Some("main".to_owned())
        );
    }

    #[test]
    fn git_panel_width_seeds_from_a_pre_split_app_state() {
        let mut state = PersistedState::empty();
        state.right_panel_width = 640.0;
        state.git_panel_width = 320.0;

        // A state file written before `git_panel_width` existed carried
        // only the shared slot width; it seeds the panel's own memory.
        let mut app_state = serde_json::to_value(state.app_state()).unwrap();
        app_state.as_object_mut().unwrap().remove("git_panel_width");
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        assert_eq!(restored.git_panel_width, 640.0);

        // Once present it round-trips on its own.
        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        assert_eq!(restored.git_panel_width, 320.0);
    }

    #[test]
    fn starred_idle_priority_defaults_on_and_preserves_opt_out() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.prefer_starred_when_nothing_unread);
        let mut state = PersistedState::empty();
        assert!(state.prefer_starred_when_nothing_unread);
        state.prefer_starred_when_nothing_unread = false;
        let settings =
            serde_json::from_value(serde_json::to_value(state.app_settings()).unwrap()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_settings(settings);
        assert!(!restored.prefer_starred_when_nothing_unread);

        // Older persisted state lacks this field and must retain today's behavior.
        let mut legacy = serde_json::to_value(PersistedState::empty()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("prefer_starred_when_nothing_unread");
        let restored: PersistedState = serde_json::from_value(legacy).unwrap();
        assert!(restored.prefer_starred_when_nothing_unread);
    }

    #[test]
    fn auto_favorite_preserves_unstar_until_routing_is_enabled_again() {
        let mut state = PersistedState::empty();
        state.favorite_models.push(FavoriteModel {
            provider: ProviderKind::Codex,
            model: "test-model".into(),
            effort: None,
            fast: false,
        });
        state.auto_model_routing = Some(AutoModelRouting::ShowInModelPicker);
        state.sync_auto_favorite();
        assert_eq!(state.auto_favorite_position, None);
        state.eval = Some(waku_protocol::eval::EvalSettings::default());
        state
            .inference
            .entry(waku_protocol::inference::InferenceProvider::TypeSafe)
            .or_default()
            .credential_configured = true;
        state.sync_auto_favorite();
        assert_eq!(state.auto_favorite_position, Some(1));
        state.sync_auto_favorite();
        assert_eq!(state.auto_favorite_position, Some(1));
        state.auto_favorite_position = None;
        let settings =
            serde_json::from_value(serde_json::to_value(state.app_settings()).unwrap()).unwrap();
        state.apply_app_settings(settings);
        state.sync_auto_favorite();
        assert_eq!(state.auto_favorite_position, None);
        state.auto_model_routing = Some(AutoModelRouting::Disabled);
        state.sync_auto_favorite();
        state.auto_model_routing = Some(AutoModelRouting::ShowInModelPicker);
        state.sync_auto_favorite();
        assert_eq!(state.auto_favorite_position, Some(1));
    }

    #[test]
    fn auto_favorite_reorders_with_concrete_models() {
        let mut state = PersistedState::empty();
        state.favorite_models = ["a", "b", "c"]
            .map(|model| FavoriteModel {
                provider: ProviderKind::Codex,
                model: model.into(),
                effort: None,
                fast: false,
            })
            .to_vec();
        state.auto_favorite_position = Some(3);
        state.move_model_favorite(3, 1);
        assert_eq!(state.auto_favorite_position, Some(1));
        assert_eq!(state.favorite_display_index(1), 2);
        assert_eq!(state.favorite_concrete_index(1), None);
        state.move_model_favorite(3, 0);
        assert_eq!(state.auto_favorite_position, Some(2));
        assert_eq!(
            state
                .favorite_models
                .iter()
                .map(|m| m.model.as_str())
                .collect::<Vec<_>>(),
            ["c", "a", "b"]
        );
        state.move_model_favorite(0, 3);
        assert_eq!(state.auto_favorite_position, Some(1));
        assert_eq!(
            state
                .favorite_models
                .iter()
                .map(|m| m.model.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn boss_deliverable_width_round_trips_separately_from_chat_width() {
        let mut state = PersistedState::empty();
        state.right_panel_width = 640.0;
        state.boss_deliverable_width = 748.0;

        let encoded = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.apply_app_state(serde_json::from_value(encoded).unwrap());

        assert_eq!(restored.right_panel_width, 640.0);
        assert_eq!(restored.boss_deliverable_width, 748.0);
    }

    #[test]
    fn daemon_task_state_becomes_list_only_after_crossing_the_client_boundary() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.detail_loaded = false;
        assert!(
            session.has_started(),
            "a stored skeleton is visible history"
        );

        let encoded = serde_json::to_vec(&ResponsePayload::TaskState {
            projects: Vec::new(),
            sessions: vec![session],
            default_cwd: PathBuf::from("/daemon/project"),
            projectless_root: None,
        })
        .unwrap();
        let ResponsePayload::TaskState { mut sessions, .. } =
            serde_json::from_slice(&encoded).unwrap()
        else {
            panic!("task state response changed shape");
        };

        assert!(
            !sessions[0].detail_loaded && sessions[0].has_started(),
            "the skeleton marker must survive the wire, or a saved-back \
             projection looks like an empty loaded session"
        );
        restore_task_state_skeletons(&mut sessions);
        assert!(!sessions[0].detail_loaded);
        assert!(sessions[0].has_started());
    }

    #[test]
    fn auto_route_pick_seeds_the_next_draft() {
        let mut state = PersistedState::empty();
        state.model_router_enabled = true;
        state.last_auto_route = true;

        let app_state = serde_json::to_value(state.app_state()).unwrap();
        let mut restored = PersistedState::empty();
        restored.model_router_enabled = true;
        restored.apply_app_state(serde_json::from_value(app_state).unwrap());
        assert!(restored.last_auto_route);

        // The routed provider/model stay the draft's carryover hint; the
        // Auto flag is what the picker selection restores.
        let session = restored.new_session(Uuid::new_v4(), ProviderKind::Claude);
        assert!(session.auto_route);
        assert_eq!(session.provider, ProviderKind::Claude);

        // With routing disabled the remembered flag cannot arm a draft.
        restored.model_router_enabled = false;
        let session = restored.new_session(Uuid::new_v4(), ProviderKind::Claude);
        assert!(!session.auto_route);

        // The tri-state answers over the legacy flag: an explicit mode
        // wins, and forced routing arms every draft without a remembered
        // pick.
        restored.auto_model_routing = Some(AutoModelRouting::Disabled);
        restored.model_router_enabled = true;
        restored.last_auto_route = true;
        assert_eq!(restored.auto_model_routing(), AutoModelRouting::Disabled);
        let session = restored.new_session(Uuid::new_v4(), ProviderKind::Claude);
        assert!(!session.auto_route);

        restored.auto_model_routing = Some(AutoModelRouting::DefaultModel);
        restored.last_auto_route = false;
        let session = restored.new_session(Uuid::new_v4(), ProviderKind::Claude);
        assert!(session.auto_route);
    }

    #[test]
    fn sandbox_pick_seeds_the_next_draft() {
        let mut state = PersistedState::empty();
        state.sandbox_experiment_enabled = true;
        state.last_environment = SessionEnvironment::Sandbox;

        let session = state.new_session(Uuid::new_v4(), ProviderKind::Codex);
        assert_eq!(session.environment(), SessionEnvironment::Sandbox);

        // Without the experiment the remembered pick cannot arm a draft.
        state.sandbox_experiment_enabled = false;
        let session = state.new_session(Uuid::new_v4(), ProviderKind::Codex);
        assert_eq!(session.environment(), SessionEnvironment::Local);
    }

    #[test]
    fn cloud_pick_seeds_the_next_draft_only_when_supported() {
        let mut state = PersistedState::empty();
        state.sandbox_experiment_enabled = true;
        state.last_environment = SessionEnvironment::Cloud;

        let session = state.new_session(Uuid::new_v4(), ProviderKind::Devin);
        assert_eq!(session.environment(), SessionEnvironment::Cloud);

        // A provider with no hosted environment falls back to the host.
        let session = state.new_session(Uuid::new_v4(), ProviderKind::Pi);
        assert_eq!(session.environment(), SessionEnvironment::Local);
    }

    #[test]
    fn stable_runtime_experiment_is_opt_in_and_round_trips_through_daemon_settings() {
        let mut state = PersistedState::empty();
        assert!(!state.stable_runtime_experiment_enabled);
        state.stable_runtime_experiment_enabled = true;
        let mut mirror = PersistedState::empty();
        mirror.apply_daemon_settings(state.daemon_settings());
        assert!(mirror.stable_runtime_experiment_enabled);
        mirror.apply_daemon_settings(serde_json::from_str("{}").unwrap());
        assert!(!mirror.stable_runtime_experiment_enabled);
    }

    #[test]
    fn counsel_experiment_flag_defaults_off_and_mirrors_daemon_settings() {
        // Counsel is opt-in in every build — an old document without the
        // key and a fresh state alike default it off.
        let state = PersistedState::empty();
        assert!(!state.counsel_experiment_enabled);
        assert!(!state.daemon_settings().counsel_experiment_enabled);

        let mut mirror = PersistedState::empty();
        mirror.counsel_experiment_enabled = true;
        mirror.apply_daemon_settings(state.daemon_settings());
        assert!(!mirror.counsel_experiment_enabled);
    }

    #[test]
    fn sandbox_experiment_flag_mirrors_daemon_settings() {
        let mut state = PersistedState::empty();
        state.sandbox_experiment_enabled = true;

        let mut mirror = PersistedState::empty();
        mirror.sandbox_experiment_enabled = false;
        mirror.apply_daemon_settings(state.daemon_settings());
        assert!(mirror.sandbox_experiment_enabled);
    }

    #[test]
    fn sandbox_default_seeds_and_mirrors() {
        let mut state = PersistedState::empty();
        state.sandbox_experiment_enabled = true;
        state.sandbox_default_enabled = true;

        // The daemon pref arms a draft even when nothing was remembered.
        let session = state.new_session(Uuid::new_v4(), ProviderKind::Codex);
        assert_eq!(session.environment(), SessionEnvironment::Sandbox);

        // And it round-trips through the daemon settings mirror.
        let mut mirror = PersistedState::empty();
        mirror.apply_daemon_settings(state.daemon_settings());
        assert!(mirror.sandbox_default_enabled);

        // The experiment gate still wins over the default.
        state.sandbox_experiment_enabled = false;
        let session = state.new_session(Uuid::new_v4(), ProviderKind::Codex);
        assert_eq!(session.environment(), SessionEnvironment::Local);
    }

    #[test]
    fn trim_idle_transcripts_releases_only_clean_unpinned_sessions() {
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let project_id = state.sessions[0].project_id;
        let started = 1_700_000_000_u64;
        let ids = (0..5)
            .map(|index| {
                let mut session = AgentSession::new(project_id, ProviderKind::Codex);
                session.updated_at = started + index;
                session.begin_turn(format!("prompt {index}"));
                session.push_message(
                    waku_protocol::model::MessageRole::Assistant,
                    format!("answer {index}"),
                );
                session.finish_active_turn(waku_protocol::model::TurnStatus::Completed);
                session.detail_loaded = true;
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
        // Saves go through the daemons the tests do not run — clearing the
        // set marks the pushed rows persisted like a completed save.
        state.dirty_sessions.clear();

        // A pinned (live runtime) and a dirty (unsaved work) session are
        // never released; of the remaining three clean residents only the
        // newest survives a keep-one trim.
        let pinned: HashSet<Uuid> = HashSet::from([pinned_id]);
        state.mark_session_dirty(dirty_id);
        let released = state.trim_idle_transcripts(&pinned, 1);
        let released_ids = released
            .iter()
            .map(|transcript| transcript.session_id)
            .collect::<HashSet<_>>();
        assert_eq!(
            released_ids,
            HashSet::from([oldest_releasable_id, middle_releasable_id])
        );
        for transcript in &released {
            assert!(!transcript.message_ids.is_empty());
        }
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
        let pinned_session = state
            .sessions
            .iter()
            .find(|session| session.id == pinned_id)
            .unwrap();
        assert!(pinned_session.detail_loaded);
        let dirty = state
            .sessions
            .iter()
            .find(|session| session.id == dirty_id)
            .unwrap();
        assert!(dirty.detail_loaded);
    }
}

/// Reads one daemon-owned binary payload. Clients decide how to present the
/// bytes; this transport layer deliberately creates no client-side files.
pub fn read_remote_reference(
    reference: &str,
    daemon_path: Option<&Path>,
    daemon: &DaemonSupervisor,
) -> Option<Vec<u8>> {
    let command = if waku_protocol::blob::is_reference(reference) {
        Command::ReadBlob {
            reference: reference.to_owned(),
        }
    } else if reference.starts_with(waku_protocol::attachments::ATTACHMENT_SCHEME) {
        let path = daemon_path?;
        Command::ReadAttachment {
            reference: reference.to_owned(),
            path: path.to_owned(),
        }
    } else {
        return None;
    };
    let Ok(ResponsePayload::BlobData { bytes }) =
        daemon.client().request(Uuid::nil(), Uuid::nil(), command)
    else {
        return None;
    };
    Some(bytes)
}

fn normalize_computer_app_grants(grants: &mut Vec<ComputerAppGrant>) {
    let mut seen_bundle_ids = HashSet::new();
    grants.retain(|grant| {
        !grant.bundle_id.trim().is_empty() && seen_bundle_ids.insert(grant.bundle_id.clone())
    });
}

fn to_io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}
