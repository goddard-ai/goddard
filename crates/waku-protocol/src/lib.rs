#![recursion_limit = "256"]

//! Goddard's shared, versioned wire contract.
//!
//! This crate contains serializable data only. It performs no provider,
//! database, workspace, Git, attachment, or transport I/O, so native and web
//! clients can depend on it without pulling in the daemon implementation.
//! The one exception is the `.waku` → `.goddard` adoption layer — `migration`
//! and `pid` touch the filesystem and host processes because the migration
//! conventions (artifact names, link policy) must be shared by every build
//! that can launch, and no daemon owns the app's home directory.

// Catalog data lives in `waku-localization`, which installs a translator into
// `crate::i18n` when linked. Keeping the DTOs catalog-free means locale edits
// no longer rebuild every wire consumer.
macro_rules! tr {
    ($key:expr) => {
        crate::i18n::translate($key)
    };
    ($key:expr, $($name:ident => $value:expr),+ $(,)?) => {
        crate::i18n::translate_args(
            $key,
            &[$( (stringify!($name), $value.to_string()) ),+],
        )
    };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        crate::i18n::translate_args(
            $key,
            &[$( (stringify!($name), $value.to_string()) ),+],
        )
    };
}

pub mod attachments;
pub mod auto_prompts;
pub mod automations;
pub mod blob;
pub mod boss;
pub mod boss_chat;
pub mod qa_reports;
pub mod chains;
pub mod checkpoint;
pub mod compaction;
pub mod composer;
pub mod computer_use;
pub mod counsel;
pub mod custom_commands;
mod driver_wire;
pub mod duo;
pub mod eval;
pub mod exposure;
pub mod friends;
pub mod git;
pub mod i18n;
pub mod identity;
pub mod guided_qa;
pub mod inference;
pub mod instruction_pins;
pub mod integrations;
pub mod landing;
pub mod migration;
pub mod model;
pub mod model_catalog;
pub mod pairing;
pub mod persistence;
pub mod pid;
pub mod projectless;
pub mod projects;
pub mod provider_session;
pub mod resources;
pub mod routing;
pub mod scratch;
pub mod settings;
pub mod skills;
pub mod streaming;
pub mod task_metadata;
pub mod terminal_command;
pub mod theme;
pub mod transcript;
pub mod usage;
pub mod usage_history;
pub mod wireframe;
pub mod wireframe_comments;
pub mod wireframe_html;
pub mod workspace;

mod protocol;
pub use protocol::WorkspaceInspection;

pub use driver_wire::{decode_enum, encode_enum, event_from_wire, event_to_wire};
pub use exposure::{DaemonExposure, parse_allowed_origins};
pub use protocol::{
    AGENT_ARCHIVE_REQUEST_PREFIX, AGENT_ASK_REQUEST_PREFIX, AGENT_PARENT_TASK_ENV,
    AGENT_RENAME_REQUEST_PREFIX, AGENT_RESOURCE_RESERVATION_ENV, AGENT_TASK_ENV, AGENT_TOKEN_ENV,
    APP_EXECUTABLE_ENV, AgentPromptDelivery, AgentWorkspace, ClientMessage, Command,
    DAEMON_ADDRESS_ENV, DAEMON_TOKEN_ENV, DaemonChildKind, DaemonChildSample, DaemonReady,
    DaemonSessionSample, DaemonStatsSample, MAX_WIRE_MESSAGE_BYTES, PLAN_FINALIZE_REQUEST_PREFIX,
    PROTOCOL_VERSION, PromptConfiguration, PromptPresentation, ProviderSwitchRequest,
    RUNTIME_INGRESS_ENV, ReplayCursor, Request, RequestCommandSample, RequestPoolSample,
    RequestTimingOutcome, RequestTimingSample, ResponseOutcome, ResponsePayload, RpcError,
    RpcErrorCode, SequencedEvent, ServerMessage, SessionDetailTail, SubprocessLabelSample,
    TASK_LINK_PREFIX, WhistleWord, WireComputerToolRequest, WireDriverEvent,
    WireDriverStartOptions, WireSessionOptions, is_daemon_request,
};
pub use protocol::{KeyedError, WireTranslation};
pub use settings::DaemonSettings;
pub use workspace::{
    BranchDeleteFailure, GitHubAvailability, GitHubRelease, GitHubReleaseAsset, GitHubRepoRef,
    GitHubWorkflowJob, GitHubWorkflowRun, GitHubWorkflowStep, IssueDetail, IssueState,
    IssueStateReason, IssueSummary, NotificationPoll, NotificationReason, NotificationSubjectType,
    NotificationThread, PullRequestCheck, PullRequestCheckStatus, PullRequestCommit,
    PullRequestDetail, PullRequestFile, PullRequestReviewComment, PullRequestReviewDecision,
    PullRequestState, PullRequestSummary, RepoBranch, RepoWorktree, TurnCheckpointIdentity,
    WorkItemComment, WorkItemKind, WorkItemQueryState, WorkspaceOperation, WorkspaceResult,
};

pub mod sidebar_intent;
