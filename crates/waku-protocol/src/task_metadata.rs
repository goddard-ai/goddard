//! User-owned task metadata and atomic edits, independent of transcript saves.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::model::{AgentSession, SessionWorkspace};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TaskMetadataField {
    Title,
    Placement,
    Archive,
    Workspace,
    Configuration,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TaskMetadataEdit {
    /// Only these picker values are user edits. Omitted values stay daemon-owned.
    Select { changes: Vec<ConfigurationChange> },
    Configuration {
        configuration: crate::PromptConfiguration,
        auto_route: bool,
        route_decision: Option<crate::routing::RouteDecision>,
    },
    /// Confirm a checkout-to-worktree move independently of transcript saves.
    Workspace {
        workspace: SessionWorkspace,
        #[ts(type = "string | null")]
        moved_from: Option<std::path::PathBuf>,
    },
    Rename {
        title: String,
    },
    Archive {
        archived_at: Option<u64>,
    },
    Placement {
        dormant_at: Option<u64>,
        dormant_exempt_until: Option<u64>,
        pinned_at: Option<u64>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum ConfigurationChange {
    Mode(crate::model::RuntimeMode),
    Model {
        provider: crate::model::ProviderKind,
        model: Option<String>,
        auto_route: bool,
        route_decision: Option<crate::routing::RouteDecision>,
    },
    Effort(Option<String>),
    Tier(Option<String>),
    Context(Option<String>),
}

impl ConfigurationChange {
    pub fn model(session: &AgentSession) -> Self {
        Self::Model {
            provider: session.provider,
            model: session.model.clone(),
            auto_route: session.auto_route,
            route_decision: session.route_decision.clone(),
        }
    }

    pub fn apply(&self, session: &mut AgentSession) {
        match self {
            Self::Mode(mode) => session.runtime_mode = *mode,
            Self::Model { provider, model, auto_route, route_decision } => {
                session.provider = *provider;
                session.model.clone_from(model);
                session.auto_route = *auto_route;
                session.route_decision.clone_from(route_decision);
            }
            Self::Effort(value) => session.reasoning_effort.clone_from(value),
            Self::Tier(value) => session.service_tier.clone_from(value),
            Self::Context(value) => session.context_window.clone_from(value),
        }
    }
}

impl TaskMetadataEdit {
    pub fn capture(field: TaskMetadataField, session: &AgentSession) -> Self {
        match field {
            TaskMetadataField::Configuration => Self::Configuration {
                configuration: crate::PromptConfiguration::for_session(session),
                auto_route: session.auto_route,
                route_decision: session.route_decision.clone(),
            },
            TaskMetadataField::Workspace => Self::Workspace {
                workspace: session.workspace.clone(),
                moved_from: session.workspace_moved_from.clone(),
            },
            TaskMetadataField::Title => Self::Rename {
                title: session.title.clone(),
            },
            TaskMetadataField::Archive => Self::Archive {
                archived_at: session.archived_at,
            },
            TaskMetadataField::Placement => Self::Placement {
                dormant_at: session.dormant_at,
                dormant_exempt_until: session.dormant_exempt_until,
                pinned_at: session.pinned_at,
            },
        }
    }

    pub fn field(&self) -> TaskMetadataField {
        match self {
            Self::Select { .. } | Self::Configuration { .. } => TaskMetadataField::Configuration,
            Self::Workspace { .. } => TaskMetadataField::Workspace,
            Self::Rename { .. } => TaskMetadataField::Title,
            Self::Archive { .. } => TaskMetadataField::Archive,
            Self::Placement { .. } => TaskMetadataField::Placement,
        }
    }

    pub fn apply(&self, session: &mut AgentSession) {
        match self {
            Self::Select { changes } => {
                for change in changes {
                    change.apply(session);
                }
            }
            Self::Configuration {
                configuration,
                auto_route,
                route_decision,
            } => {
                session.provider = configuration.provider;
                session.runtime_mode = configuration.options.mode;
                session.model.clone_from(&configuration.options.model);
                session
                    .reasoning_effort
                    .clone_from(&configuration.options.reasoning_effort);
                session
                    .service_tier
                    .clone_from(&configuration.options.service_tier);
                session
                    .context_window
                    .clone_from(&configuration.options.context_window);
                session.auto_route = *auto_route;
                session.route_decision.clone_from(route_decision);
            }
            Self::Workspace {
                workspace,
                moved_from,
            } => {
                session.workspace.clone_from(workspace);
                session.workspace_moved_from.clone_from(moved_from);
            }
            Self::Rename { title } => {
                session.title = title.trim().to_owned();
                session.agent_rename_allowed = false;
            }
            Self::Archive { archived_at } => session.archived_at = *archived_at,
            Self::Placement {
                dormant_at,
                dormant_exempt_until,
                pinned_at,
            } => {
                session.dormant_at = *dormant_at;
                session.dormant_exempt_until = *dormant_exempt_until;
                session.pinned_at = *pinned_at;
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct TaskMetadataUpdate {
    pub session_id: Uuid,
    pub edit: TaskMetadataEdit,
}

/// The fields an older transcript save must not write back over newer edits.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskMetadata {
    configuration: TaskMetadataEdit,
    workspace: SessionWorkspace,
    title: String,
    auto_title: Option<String>,
    auto_title_is_prompt: bool,
    agent_rename_allowed: bool,
    archived_at: Option<u64>,
    pinned_at: Option<u64>,
    dormant_at: Option<u64>,
    dormant_exempt_until: Option<u64>,
}

impl TaskMetadata {
    pub fn capture(session: &AgentSession) -> Self {
        Self {
            configuration: TaskMetadataEdit::capture(TaskMetadataField::Configuration, session),
            workspace: session.workspace.clone(),
            title: session.title.clone(),
            auto_title: session.auto_title.clone(),
            auto_title_is_prompt: session.auto_title_is_prompt,
            agent_rename_allowed: session.agent_rename_allowed,
            archived_at: session.archived_at,
            pinned_at: session.pinned_at,
            dormant_at: session.dormant_at,
            dormant_exempt_until: session.dormant_exempt_until,
        }
    }

    pub fn apply(self, session: &mut AgentSession) {
        self.configuration.apply(session);
        session.workspace = self.workspace;
        session.title = self.title;
        session.auto_title = self.auto_title;
        session.auto_title_is_prompt = self.auto_title_is_prompt;
        session.agent_rename_allowed = self.agent_rename_allowed;
        session.archived_at = self.archived_at;
        session.pinned_at = self.pinned_at;
        session.dormant_at = self.dormant_at;
        session.dormant_exempt_until = self.dormant_exempt_until;
    }
}
