//! Rust transport and lifecycle support for clients of `goddard-daemon`.
//!
//! Workspace dependencies are limited to [`waku_protocol`], [`waku_share`],
//! and [`waku_diagnostics`] so GUI and CLI clients cannot accidentally
//! reach daemon-owned filesystem, Git, database, or provider
//! implementations.

mod client;
pub mod command_env;
pub mod composer_complete;
pub mod computer_use;
mod daemons;
pub mod discover;
pub mod driver;
pub mod persistence;
mod process;
pub mod qa;
pub mod routing;
mod workspace_client;

pub use client::{DaemonClient, PairReply, PendingRequest, pair};
pub use daemons::{DaemonKey, DaemonMap};
pub use discover::DaemonDiscovery;
pub use process::{
    DEFAULT_EXPOSED_DAEMON_PORT, DaemonExit, DaemonExposureSettings, DaemonProcess, DaemonRecovery,
    DaemonRecoveryCause, DaemonRecoveryOutcome, DaemonStatus, DaemonSupervisor,
    parse_allowed_origins,
};
pub use waku_diagnostics::redact_daemon_diagnostic;
pub use waku_protocol::*;
pub use workspace_client::WorkspaceClient;

pub mod git_branch {
    pub use waku_protocol::git::{
        BranchEntry, BranchMetadata, BranchSnapshot, BranchUpstreamSnapshot, RemoteFileRef,
    };
}

pub mod git_commit {
    pub use waku_protocol::git::AgentInvocation;
    pub use waku_protocol::git::ArchivePreview;
    pub use waku_protocol::git::CheckoutStatus;
    pub use waku_protocol::git::CommitSnapshot as Snapshot;
    pub use waku_protocol::git::StatusEntry;
    pub use waku_protocol::git::commit_generation_model;
}

pub mod worktree {
    pub use waku_protocol::git::CreatedWorktree;
}
