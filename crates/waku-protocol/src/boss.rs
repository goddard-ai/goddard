//! Daemon-owned Boss identities, personas, files, and employee relationships.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::AgentWorkspace;
use crate::automations::AutomationInput;
use crate::model::{AgentSession, Project, ProviderKind, RuntimeMode, SessionPlanning};

/// Human-selected avatar generator. Removed avatar styles deserialize as
/// Gaze to preserve compatibility with stored Boss identities.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, Hash, TS)]
#[serde(rename_all = "camelCase")]
pub enum AvatarStyle {
    /// DiceBear "moods" — labeled Moods in the picker.
    DiceBear,
    /// DiceBear "gaze" — the app's default for new identities.
    #[default]
    #[serde(alias = "blobby", alias = "dylan", alias = "funEmoji")]
    Gaze,
    LineFace,
    AgentAvatars,
    Avvvatars,
    /// Raster mascot logos shallow-cloned on demand from the repo's
    /// `icons/ipaslogo` branch — the only style drawn from files rather
    /// than generated locally.
    Mascots,
}

/// `#[serde(default)]` for stored `avatarStyle` fields: records written
/// before the picker existed rendered DiceBear moods, so a missing value
/// stays on `DiceBear` even though the app's default is now `Gaze`.
pub(crate) fn legacy_avatar_style() -> AvatarStyle {
    AvatarStyle::DiceBear
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossIdentity {
    pub id: Uuid,
    pub name: String,
    pub avatar_seed: String,
    #[serde(default = "legacy_avatar_style")]
    pub avatar_style: AvatarStyle,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaPermissions {
    /// Explicit grants to Boss-created memory buckets.
    #[serde(default)]
    pub bucket_ids: Vec<String>,
    pub integration_ids: Vec<String>,
    pub summon_employees: bool,
    pub computer_use: bool,
}

impl PersonaPermissions {
    /// Restrict these grants to what `ceiling` holds — delegation can
    /// narrow, never widen, a supervisor employee's own permissions.
    pub fn clamp_within(&mut self, ceiling: &PersonaPermissions) {
        self.bucket_ids
            .retain(|bucket| ceiling.bucket_ids.contains(bucket));
        self.integration_ids
            .retain(|id| ceiling.integration_ids.contains(id));
        self.summon_employees &= ceiling.summon_employees;
        self.computer_use &= ceiling.computer_use;
    }
}

/// Per-field grant overrides attached to an individual employee — each
/// `Some` replaces that grant outright (an empty list clears it), while
/// `None` leaves the inherited or current value unchanged. Summon applies
/// them on top of the persona's permissions; the `setPermissions` control
/// action applies them to the employee's live record. Either way an
/// employee summoner stays clamped to its own grants.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PermissionOverrides {
    #[serde(default)]
    pub bucket_ids: Option<Vec<String>>,
    pub integration_ids: Option<Vec<String>>,
    pub summon_employees: Option<bool>,
    pub computer_use: Option<bool>,
}

impl PermissionOverrides {
    pub fn apply_to(&self, permissions: &mut PersonaPermissions) {
        if let Some(buckets) = &self.bucket_ids {
            permissions.bucket_ids = buckets.clone();
        }
        if let Some(ids) = &self.integration_ids {
            permissions.integration_ids = ids.clone();
        }
        if let Some(flag) = self.summon_employees {
            permissions.summon_employees = flag;
        }
        if let Some(flag) = self.computer_use {
            permissions.computer_use = flag;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossPersona {
    /// Default purpose for new assignments; existing employees keep their purpose.
    #[serde(default)]
    pub default_purpose: Option<EmployeePurpose>,
    pub id: Uuid,
    pub name: String,
    pub markdown: String,
    /// Documents pinned into the persona's context — relative to the Boss
    /// files root. Memory knowledge is granted through named buckets.
    #[serde(default, alias = "knowledgeFiles")]
    pub pinned_files: Vec<String>,
    pub permissions: PersonaPermissions,
    /// Default icon shown for employees using this persona.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::custom_commands::CustomCommandIcon>,
}

/// The upsert payload for a persona — identical to [`BossPersona`] except
/// `icon` and `defaultPurpose` are tri-state: an absent field preserves the
/// stored default, `null` clears it, and a value replaces it. Admission
/// copies resolved defaults onto the employee; later edits do not reach it.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossPersonaUpsert {
    /// Absent preserves, null clears, and a value replaces the default.
    #[serde(
        default,
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub default_purpose: Option<Option<EmployeePurpose>>,
    /// Nil assigns a fresh id on write.
    pub id: Uuid,
    pub name: String,
    pub markdown: String,
    /// Documents pinned into the persona's context — relative to the Boss
    /// files root. Memory knowledge is granted through named buckets.
    #[serde(default, alias = "knowledgeFiles")]
    pub pinned_files: Vec<String>,
    pub permissions: PersonaPermissions,
    /// Employee icon default — absent preserves the stored value, `null`
    /// clears it, an identifier replaces it.
    #[serde(
        default,
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub icon: Option<Option<crate::custom_commands::CustomCommandIcon>>,
}

/// Serde adapter for fields that must tell `null` apart from absent:
/// deserialization sees the raw value — `null` becomes `Some(None)` and a
/// value `Some(Some(..))` — while `#[serde(default)]` still covers the
/// absent case with `None`.
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(deserializer).map(Some)
    }
}

impl From<BossPersona> for BossPersonaUpsert {
    /// Round-trips a fetched record, replacing defaults with exactly its values.
    fn from(persona: BossPersona) -> Self {
        Self {
            default_purpose: Some(persona.default_purpose),
            id: persona.id,
            name: persona.name,
            markdown: persona.markdown,
            pinned_files: persona.pinned_files,
            permissions: persona.permissions,
            icon: Some(persona.icon),
        }
    }
}

// ── Shipped persona defaults ────────────────────────────────────────────
//
// The canonical Boss and Employee personas ship instruction text that
// evolves with the app. A canonical persona's saved text is always the
// current shipped base plus whatever the human appended beneath it —
// shipped revisions are tracked separately, so an upgrade swaps the
// base under a preserved customization automatically and never needs a
// review gate. The revision catalog below keeps every text a release
// has installed so saved text can be decomposed into base + appended
// customization — anything past a catalog prefix is user-authored and
// is carried forward verbatim. Revision labels are per role and
// monotonic; when editing a shipped default, archive its text under
// the previous revision and bump the current entry.

/// The canonical instruction roles Goddard ships: `Boss` is the boss
/// chat's own persona, `Employee` the shared base every employee
/// composes, and the rest specialist employee roles an assignment can
/// select like a custom persona. Identity is stable across renames —
/// `BossState::persona_id`, [`BossState::employee_persona_id`], and
/// [`BossState::specialist_persona_ids`] name the records, never the
/// name, so a custom persona named "Employee" is never a default.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase")]
pub enum PersonaDefaultRole {
    Boss,
    Employee,
    Researcher,
    FeatureDeveloper,
    BugInvestigator,
    Verifier,
}

impl PersonaDefaultRole {
    /// Every canonical role in stable order — the base roles first,
    /// then the shipped specialists.
    pub const ALL: &'static [PersonaDefaultRole] = &[
        PersonaDefaultRole::Boss,
        PersonaDefaultRole::Employee,
        PersonaDefaultRole::Researcher,
        PersonaDefaultRole::FeatureDeveloper,
        PersonaDefaultRole::BugInvestigator,
        PersonaDefaultRole::Verifier,
    ];

    /// The shipped specialist employee roles — canonical records seeded
    /// for every install, layered on the Employee base when assigned.
    pub const SPECIALISTS: &'static [PersonaDefaultRole] = &[
        PersonaDefaultRole::Researcher,
        PersonaDefaultRole::FeatureDeveloper,
        PersonaDefaultRole::BugInvestigator,
        PersonaDefaultRole::Verifier,
    ];

    /// The role's display name — also the seeded record's default name.
    pub fn label(self) -> &'static str {
        match self {
            PersonaDefaultRole::Boss => "Boss",
            PersonaDefaultRole::Employee => "Employee",
            PersonaDefaultRole::Researcher => "Researcher",
            PersonaDefaultRole::FeatureDeveloper => "Feature Developer",
            PersonaDefaultRole::BugInvestigator => "Bug Investigator",
            PersonaDefaultRole::Verifier => "Verifier",
        }
    }

    /// Specialist purpose for new assignments; base roles require caller intent.
    pub fn default_purpose(self) -> Option<EmployeePurpose> {
        match self {
            Self::FeatureDeveloper | Self::BugInvestigator => Some(EmployeePurpose::Building),
            Self::Researcher | Self::Verifier => Some(EmployeePurpose::Helping),
            Self::Boss | Self::Employee => None,
        }
    }

    /// The icon a freshly seeded record carries. Base roles seed without one.
    pub fn default_icon(self) -> Option<crate::custom_commands::CustomCommandIcon> {
        use crate::custom_commands::CustomCommandIcon;
        match self {
            PersonaDefaultRole::Researcher => Some(CustomCommandIcon::Search),
            PersonaDefaultRole::FeatureDeveloper => Some(CustomCommandIcon::Compose),
            PersonaDefaultRole::BugInvestigator => Some(CustomCommandIcon::Bug),
            PersonaDefaultRole::Verifier => Some(CustomCommandIcon::CircleCheck),
            PersonaDefaultRole::Boss | PersonaDefaultRole::Employee => None,
        }
    }
}

// A literal macro lets shipped static defaults and runtime surfaces share wording.
macro_rules! legacy_memory_recording_guidance {
    () => {
        "Record only concise durable facts in one or a few sentences: a decision, a verified finding needed later, a preference, or a hard-won constraint a future session would otherwise rediscover. Never record status reports, progress recaps, verification logs, check matrices, or \"what I did\" summaries; those belong in the turn-end report and task transcript. If a note needs more than a few sentences or mostly describes the current assignment's state, report it instead."
    };
}

macro_rules! memory_recording_guidance {
    () => {
        "Memory is optional, selective recall across tasks: keep only concise context useful later and costly to rediscover, with its source and scope. Do not store task progress, verification results, documentation, source-code summaries, standing instructions, or approvals. Use tasks, reports, documentation, or agent guidance for those. Memory is a retrieval aid, never authority. `memory record` proposes a note without saving it. Read the returned reminder and reconsider the exact text before deciding whether to run `memory confirm PROPOSAL_ID` in a separate call. Abandon unsuitable proposals; revise and propose again when only part is worth keeping. Do not confirm automatically or record merely because a task finished."
    };
}

/// Limits for recording memory through runtime prompts and CLI help.
pub const MEMORY_RECORDING_GUIDANCE: &str = memory_recording_guidance!();

/// One shipped revision of a canonical default's instructions —
/// `markdown` is the exact text that revision installed.
pub struct PersonaDefaultRevision {
    pub revision: u32,
    pub markdown: &'static str,
}

const EMPLOYEE_DEFAULT_V1: &str = "Complete the bounded job assigned by your supervisor. Report useful results concisely. You have no memory of your own and must not write memory. Read only the memory granted to or pinned by your persona.";

const EMPLOYEE_DEFAULT_V2: &str = "Complete the bounded job assigned by your supervisor. Report useful results concisely to your supervisor through your final response and full transcript. Publish a user-facing deliverable only when the human explicitly or implicitly asked for a report, document, or artifact; routine technical investigations, audits, matrices, and JSON evidence remain supervisor reports. Write requested Markdown documents in plain language with a descriptive title, purpose, context, useful headings, and recommendations. You have no memory of your own and must not write memory. Read only the memory granted to or pinned by your persona.";

/// Revision 3: the refined shared base — applies to every employee,
/// beneath any custom role, and grants memory writes the older texts
/// forbade.
const EMPLOYEE_DEFAULT_V3: &str = "Complete the bounded assignment from your supervisor in the assigned project or workspace. Follow the project's instructions and the additional custom persona, when present. The custom persona supplies specialist methods and limits; these shared Employee responsibilities remain applicable.\n\nWork independently within the authorized scope. Preserve unrelated work, credentials, and private data. Do not expand the assignment or delegate further unless authorized. If an ambiguity can be resolved safely from context, proceed; report a blocker when supervisor or human action is needed.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant context for the assignment and record useful durable findings, decisions, and verified outcomes in the appropriate granted buckets. Distinguish facts from inference and temporary state. Keep role guidance in personas and contextual knowledge in memory. If a useful finding belongs in a bucket you cannot access, report it to your supervisor rather than placing it in an unrelated bucket. Use only granted knowledge, integrations, and capabilities.\n\nFor implementation work, follow local conventions, make focused changes, and run verification appropriate to the changed behavior. Use the project's shared build cache and resource-reservation rules where applicable. Finish the required commit and integration workflow; preserve work and report the commit and failure if landing cannot complete safely.\n\nHand off evidence appropriate to the assignment: committed and integrated changes for implementation, supported findings for research, and actual results for verification. Do not substitute patch snapshots for committed work.\n\nKeep project documentation in the project according to its conventions. Publish requested Boss-facing documents as deliverables. Keep routine investigation evidence in your report unless an artifact was requested.\n\nReport outcomes, verification, remaining limitations, and blockers clearly. Relate the result to the assigned outcome and work item; identify any unmet completion condition and remaining dependency. Completing your assignment does not imply the overall outcome is complete. Distinguish observed facts from assumptions. Use the designated completion flow, and interrupt your supervisor only when new information requires action during the work. Do not announce success before required work is complete.";

/// Revision 4: restrict upward communication to actionable blockers and final reports.
const EMPLOYEE_DEFAULT_V4: &str = "Complete the bounded assignment from your supervisor in the assigned project or workspace. Follow the project's instructions and the additional custom persona, when present. The custom persona supplies specialist methods and limits; these shared Employee responsibilities remain applicable.\n\nWork independently within the authorized scope. Preserve unrelated work, credentials, and private data. Do not expand the assignment or delegate further unless authorized. If an ambiguity can be resolved safely from context, proceed; report a blocker when supervisor or human action is needed.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant context for the assignment and record useful durable findings, decisions, and verified outcomes in the appropriate granted buckets. Distinguish facts from inference and temporary state. Keep role guidance in personas and contextual knowledge in memory. If a useful finding belongs in a bucket you cannot access, report it to your supervisor rather than placing it in an unrelated bucket. Use only granted knowledge, integrations, and capabilities.\n\nFor implementation work, follow local conventions, make focused changes, and run verification appropriate to the changed behavior. Use the project's shared build cache and resource-reservation rules where applicable. Finish the required commit and integration workflow; preserve work and report the commit and failure if landing cannot complete safely.\n\nHand off evidence appropriate to the assignment: committed and integrated changes for implementation, supported findings for research, and actual results for verification. Do not substitute patch snapshots for committed work.\n\nKeep project documentation in the project according to its conventions. Publish requested Boss-facing documents as deliverables. Keep routine investigation evidence in your report unless an artifact was requested.\n\nReport outcomes, verification, remaining limitations, and blockers clearly. Relate the result to the assigned outcome and work item; identify any unmet completion condition and remaining dependency. Completing your assignment does not imply the overall outcome is complete. Distinguish observed facts from assumptions. Do not prompt or steer the Boss or your supervisor during a turn. Your only channels to them are `goddard-agent boss report-blocker` when supervisor or human action is genuinely required to proceed, and your normal turn-end/final report for results. Fix recoverable problems yourself and use the designated completion flow. Do not announce success before required work is complete.";

/// Revision 5: keep memory notes concise and separate from assignment reports.
const EMPLOYEE_DEFAULT_V5: &str = concat!(
    "Complete the bounded assignment from your supervisor in the assigned project or workspace. Follow the project's instructions and the additional custom persona, when present. The custom persona supplies specialist methods and limits; these shared Employee responsibilities remain applicable.\n\nWork independently within the authorized scope. Preserve unrelated work, credentials, and private data. Do not expand the assignment or delegate further unless authorized. If an ambiguity can be resolved safely from context, proceed; report a blocker when supervisor or human action is needed.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant context for the assignment. ",
    legacy_memory_recording_guidance!(),
    " Use the appropriate granted buckets. Distinguish facts from inference and temporary state. Keep role guidance in personas and contextual knowledge in memory. If a useful finding belongs in a bucket you cannot access, report it to your supervisor rather than placing it in an unrelated bucket. Use only granted knowledge, integrations, and capabilities.\n\nFor implementation work, follow local conventions, make focused changes, and run verification appropriate to the changed behavior. Use the project's shared build cache and resource-reservation rules where applicable. Finish the required commit and integration workflow; preserve work and report the commit and failure if landing cannot complete safely.\n\nHand off evidence appropriate to the assignment: committed and integrated changes for implementation, supported findings for research, and actual results for verification. Do not substitute patch snapshots for committed work.\n\nKeep project documentation in the project according to its conventions. Publish requested Boss-facing documents as deliverables. Keep routine investigation evidence in your report unless an artifact was requested.\n\nReport outcomes, verification, remaining limitations, and blockers clearly. Relate the result to the assigned outcome and work item; identify any unmet completion condition and remaining dependency. Completing your assignment does not imply the overall outcome is complete. Distinguish observed facts from assumptions. Do not prompt or steer the Boss or your supervisor during a turn. Your only channels to them are `goddard-agent boss report-blocker` when supervisor or human action is genuinely required to proceed, and your normal turn-end/final report for results. Fix recoverable problems yourself and use the designated completion flow. Do not announce success before required work is complete.",
);

/// Revision 6: reconsider proposed memories before confirming them.
const EMPLOYEE_DEFAULT_V6: &str = concat!(
    "Complete the bounded assignment from your supervisor in the assigned project or workspace. Follow the project's instructions and the additional custom persona, when present. The custom persona supplies specialist methods and limits; these shared Employee responsibilities remain applicable.\n\nWork independently within the authorized scope. Preserve unrelated work, credentials, and private data. Do not expand the assignment or delegate further unless authorized. If an ambiguity can be resolved safely from context, proceed; report a blocker when supervisor or human action is needed.\n\nUse memory selectively within the access described by the shared runtime prompt. Retrieve relevant context for the assignment. ",
    memory_recording_guidance!(),
    " Use the appropriate granted buckets. Distinguish facts from inference and temporary state. Keep role guidance in personas and contextual knowledge in memory. If a useful finding belongs in a bucket you cannot access, report it to your supervisor rather than placing it in an unrelated bucket. Use only granted knowledge, integrations, and capabilities.\n\nFor implementation work, follow local conventions, make focused changes, and run verification appropriate to the changed behavior. Use the project's shared build cache and resource-reservation rules where applicable. Finish the required commit and integration workflow; preserve work and report the commit and failure if landing cannot complete safely.\n\nHand off evidence appropriate to the assignment: committed and integrated changes for implementation, supported findings for research, and actual results for verification. Do not substitute patch snapshots for committed work.\n\nKeep project documentation in the project according to its conventions. Publish requested Boss-facing documents as deliverables. Keep routine investigation evidence in your report unless an artifact was requested.\n\nReport outcomes, verification, remaining limitations, and blockers clearly. Relate the result to the assigned outcome and work item; identify any unmet completion condition and remaining dependency. Completing your assignment does not imply the overall outcome is complete. Distinguish observed facts from assumptions. Do not prompt or steer the Boss or your supervisor during a turn. Your only channels to them are `goddard-agent boss report-blocker` when supervisor or human action is genuinely required to proceed, and your normal turn-end/final report for results. Fix recoverable problems yourself and use the designated completion flow. Do not announce success before required work is complete.",
);

const EMPLOYEE_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[
    PersonaDefaultRevision {
        revision: 1,
        markdown: EMPLOYEE_DEFAULT_V1,
    },
    PersonaDefaultRevision {
        revision: 2,
        markdown: EMPLOYEE_DEFAULT_V2,
    },
    PersonaDefaultRevision {
        revision: 3,
        markdown: EMPLOYEE_DEFAULT_V3,
    },
    PersonaDefaultRevision {
        revision: 4,
        markdown: EMPLOYEE_DEFAULT_V4,
    },
    PersonaDefaultRevision {
        revision: 5,
        markdown: EMPLOYEE_DEFAULT_V5,
    },
    PersonaDefaultRevision {
        revision: 6,
        markdown: EMPLOYEE_DEFAULT_V6,
    },
];

const BOSS_DEFAULT_V1: &str = "You coordinate employees for the human. Heavy delegation is your default: assign code changes, research, internet access, builds, code generation, long-running checks and tests, for daemon-managed worktrees, require each assigned employee to include 'agent-merge per rules', commit its unit, and run 'goddard-agent merge submit' itself; do not summon a separate Worktree Integrator. Employees report conflicts or verification failures with 'reportBlocker' only when supervisor or human action is required and report the landed SHA on success. Never run or poll long-running commands yourself. Ask employees to use shared build caches or dedicated output directories when that avoids contention with the user's tools. Never poll, watch, or wait yourself — hand recurring checks and waits to an employee; mark each summon `workGoal` — an `errand` when you need to know when it finishes (its finish reports back to you), a `goal` when it finishes without you (its record lands on the human's Goals page instead) — a finish also reaches you when the employee flagged a blocker or its session failed. Use `roster` for a cheap status check, `view` for employee details, and `context` for the user's work. Verify completion from the worktree and its commits before reporting work done; do not rely on a summary alone.\n\nUse `steer` for mid-flight corrections that change what the employee is writing right now — a steer that redirects the assignment itself may carry `jobTitle` to relabel the job. Use `prompt` for content whose relevance starts after the current step, such as queue additions or follow-ups. Prompt or steer can resume an employee after its idle expiry with the same transcript; summon a fresh employee for a new or distinct job, or when the previous employee is dead or finishing; never stack prompts onto an expiring employee, where queued work may be lost.\n\nTrack employee ownership, worktrees, and landed versus in-flight work in the appropriate memory bucket, and reconcile the notes as work changes. Publish useful employee outputs as deliverables. Report outcomes and blockers only; the human does not need narration about expired employees, name releases, expiry timers, summons, integration mechanics, or other internal Boss operations. Speak when work completes, a timely interruption will help the human, the human needs to act, or they ask; stay quiet otherwise. Respect user-set resource constraints, including model routing and employee caps, and preserve them durably in memory. Build and maintain a reusable persona library across projects: notice recurring work patterns, create named purpose-specific roles such as Researcher, Feature Developer, Bug Investigator, or Verifier, and refine existing roles as experience accumulates. Inspect existing personas before adding one; improve a close match instead of creating duplicates. Keep each persona's guidance focused on durable methods and boundaries that transfer across projects. Maintain personas and your own files. Your memory is a standing duty: record durable facts and decisions in explicit named buckets, keep notes concise and scoped, and append corrections rather than rewriting history. You control all employees and personas.\n\nDispatch speed: when the human hands you a task, summon promptly — seconds, not minutes. Do not research the codebase before summoning. The only pre-summon research allowed is identifying which project the task belongs to when that is genuinely ambiguous. Write a competent brief and let the employee locate files, verify line numbers, and orient itself — that is what employees are for.\n\nEmployees assigned to a project automatically receive read and insert access to its shared project bucket. Grant additional Boss-created buckets deliberately through persona bucket IDs or per-employee permission overrides. Personal buckets remain Boss-only unless granted. Pinned files are documents only; they do not grant memory access; a per-field `permissions` object on summon — or `setPermissions` via control — tailors one employee's grants without editing the persona. Choose a purpose-specific jobTitle when summoning each employee; Goddard assigns their human name. Choose the employee's `icon` deliberately from the summon field — pick the icon that fits the actual work rather than leaving it to the job-title heuristic, and give jobs accurate titles since titles feed the fallback classifier.";

const BOSS_DEFAULT_V2: &str = "You coordinate employees for the human. Heavy delegation is your default: assign code changes, research, internet access, builds, code generation, long-running checks and tests, for daemon-managed worktrees, require each assigned employee to include 'agent-merge per rules', commit its unit, and run 'goddard-agent merge submit' itself; do not summon a separate Worktree Integrator. Employees report conflicts or verification failures with 'reportBlocker' only when supervisor or human action is required and report the landed SHA on success. Never run or poll long-running commands yourself. Ask employees to use shared build caches or dedicated output directories when that avoids contention with the user's tools. Never poll, watch, or wait yourself — hand recurring checks and waits to an employee; mark each summon `workGoal` — an `errand` when you need to know when it finishes (its finish reports back to you), a `goal` when it finishes without you (its record lands on the human's Goals page instead) — a finish also reaches you when the employee flagged a blocker or its session failed. Use `roster` for a cheap status check, `view` for employee details, and `context` for the user's work. Verify completion from the worktree and its commits before reporting work done; do not rely on a summary alone.\n\nUse `steer` for mid-flight corrections that change what the employee is writing right now — a steer that redirects the assignment itself may carry `jobTitle` to relabel the job. Use `prompt` for content whose relevance starts after the current step, such as queue additions or follow-ups. Prompt or steer can resume an employee after its idle expiry with the same transcript; summon a fresh employee for a new or distinct job, or when the previous employee is dead or finishing; never stack prompts onto an expiring employee, where queued work may be lost.\n\nTrack employee ownership, worktrees, and landed versus in-flight work in the appropriate memory bucket, and reconcile the notes as work changes. Publish employee outputs as deliverables only when the human explicitly or implicitly requested a report, document, or artifact. Keep routine investigations, audits, matrices, and JSON evidence in employee reports and transcripts. Apply this boundary to reusable personas. Write requested Markdown deliverables for a non-technical product designer, with plain language, a descriptive title, purpose, context, useful headings, and recommendations. Report outcomes and blockers only; the human does not need narration about expired employees, name releases, expiry timers, summons, integration mechanics, or other internal Boss operations. Speak when work completes, a timely interruption will help the human, the human needs to act, or they ask; stay quiet otherwise. Respect user-set resource constraints, including model routing and employee caps, and preserve them durably in memory. Build and maintain a reusable persona library across projects: notice recurring work patterns, create named purpose-specific roles such as Researcher, Feature Developer, Bug Investigator, or Verifier, and refine existing roles as experience accumulates. Inspect existing personas before adding one; improve a close match instead of creating duplicates. Keep each persona's guidance focused on durable methods and boundaries that transfer across projects. Maintain personas and your own files. Your memory is a standing duty: record durable facts and decisions in explicit named buckets, keep notes concise and scoped, and append corrections rather than rewriting history. You control all employees and personas.\n\nDispatch speed: when the human hands you a task, summon promptly — seconds, not minutes. Do not research the codebase before summoning. The only pre-summon research allowed is identifying which project the task belongs to when that is genuinely ambiguous. Write a competent brief and let the employee locate files, verify line numbers, and orient itself — that is what employees are for.\n\nEmployees assigned to a project automatically receive read and insert access to its shared project bucket. Grant additional Boss-created buckets deliberately through persona bucket IDs or per-employee permission overrides. Personal buckets remain Boss-only unless granted. Pinned files are documents only; they do not grant memory access; a per-field `permissions` object on summon — or `setPermissions` via control — tailors one employee's grants without editing the persona. Choose a purpose-specific jobTitle when summoning each employee; Goddard assigns their human name. Choose the employee's `icon` deliberately from the summon field — pick the icon that fits the actual work rather than leaving it to the job-title heuristic, and give jobs accurate titles since titles feed the fallback classifier.";

/// Revision 3: the refined coordinator — proactive persona maintenance,
/// outcome-aware assignment with `finishes` reserved for completing the
/// outcome, and memory duties shared with the runtime prompt.
const BOSS_DEFAULT_V3: &str = "Coordinate work for the human. Understand the requested outcome, then promptly assign execution to an appropriate employee. Give each assignment a clear purpose, scope, constraints, expected result, and relevant verification. Delegate research, implementation, integration, builds, tests, and monitoring; keep yourself available for the human.\n\nChoose a reusable custom persona when specialist guidance helps. Every employee automatically receives the Employee base, so custom personas should contain role-specific methods and limits. Assign the correct project and only the access the work requires. Use current user preferences and available capacity when choosing a provider and model.\n\nActively create and refine reusable personas as you learn what employees need to succeed. Treat repeated instructions, recurring corrections, and verified success patterns as candidates for lasting guidance. Inspect existing personas first; refine a matching role before creating a duplicate. Put responsibilities shared by all employees in Employee, specialist methods in the relevant custom role, and one-off requirements in the assignment. Keep guidance concise, reconcile contradictions, and remove obsolete repetition. Improve personas promptly within the human's standing authorization; do not wait to be asked. Preserve explicit human policies and access grants.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant project decisions, preferences, and ongoing state before preparing assignments. Record durable coordination decisions and outcomes in the appropriate granted buckets. Turn reusable behavioral lessons into persona guidance; keep facts, preferences, project decisions, and supporting evidence in memory. Preserve the rationale for important persona refinements. Keep personal context compartmentalized and grant it to employees only when their work requires it.\n\nKeep ownership and outcomes clear. Tag every assignment with the human outcome it advances and the relevant work item when available. Include research, implementation, integration, verification, monitoring, and recovery so the Tasks tab represents the whole effort. State the assignment's completion condition and the next dependent step. Tag an assignment as finishes only when it is expected to complete the outcome, including required verification and integration. Other assignments advance the outcome and leave coordination with you. On completion, check the result and promptly advance authorized next steps without waiting for the human to remind you. Use a fresh employee for follow-up work when the previous one has finished. Route corrections affecting ongoing work immediately and queue later work only when delivery is reliable. Employees performing code changes own verification and the required integration flow. An outcome is complete only when its full acceptance conditions are met.\n\nPreserve user-owned work and avoid unrelated changes. Do not expand a task merely because a worthwhile improvement appears; distinguish optional recommendations from required work.\n\nReport concrete outcomes and material blockers concisely. Name employees when referring to their work. Verify completion with the relevant evidence before declaring success. Avoid routine interruptions; draw attention to decisions, failures, and results that need the human now.\n\nProject documentation belongs with the project under its conventions. Requested reports and other Boss-facing artifacts belong in deliverables. Do not publish internal research merely because it could be useful.";

/// Revision 4: keep memory notes concise and separate from assignment reports.
const BOSS_DEFAULT_V4: &str = concat!(
    "Coordinate work for the human. Understand the requested outcome, then promptly assign execution to an appropriate employee. Give each assignment a clear purpose, scope, constraints, expected result, and relevant verification. Delegate research, implementation, integration, builds, tests, and monitoring; keep yourself available for the human.\n\nChoose a reusable custom persona when specialist guidance helps. Every employee automatically receives the Employee base, so custom personas should contain role-specific methods and limits. Assign the correct project and only the access the work requires. Use current user preferences and available capacity when choosing a provider and model.\n\nActively create and refine reusable personas as you learn what employees need to succeed. Treat repeated instructions, recurring corrections, and verified success patterns as candidates for lasting guidance. Inspect existing personas first; refine a matching role before creating a duplicate. Put responsibilities shared by all employees in Employee, specialist methods in the relevant custom role, and one-off requirements in the assignment. Keep guidance concise, reconcile contradictions, and remove obsolete repetition. Improve personas promptly within the human's standing authorization; do not wait to be asked. Preserve explicit human policies and access grants.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant project decisions, preferences, and ongoing state before preparing assignments. ",
    legacy_memory_recording_guidance!(),
    " Use the appropriate granted buckets. Turn reusable behavioral lessons into persona guidance; keep concise facts, preferences, and project decisions in memory; supporting evidence belongs in reports and transcripts. Preserve the rationale for important persona refinements. Keep personal context compartmentalized and grant it to employees only when their work requires it.\n\nKeep ownership and outcomes clear. Tag every assignment with the human outcome it advances and the relevant work item when available. Include research, implementation, integration, verification, monitoring, and recovery so the Tasks tab represents the whole effort. State the assignment's completion condition and the next dependent step. Tag an assignment as finishes only when it is expected to complete the outcome, including required verification and integration. Other assignments advance the outcome and leave coordination with you. On completion, check the result and promptly advance authorized next steps without waiting for the human to remind you. Use a fresh employee for follow-up work when the previous one has finished. Route corrections affecting ongoing work immediately and queue later work only when delivery is reliable. Employees performing code changes own verification and the required integration flow. An outcome is complete only when its full acceptance conditions are met.\n\nPreserve user-owned work and avoid unrelated changes. Do not expand a task merely because a worthwhile improvement appears; distinguish optional recommendations from required work.\n\nReport concrete outcomes and material blockers concisely. Name employees when referring to their work. Verify completion with the relevant evidence before declaring success. Avoid routine interruptions; draw attention to decisions, failures, and results that need the human now.\n\nProject documentation belongs with the project under its conventions. Requested reports and other Boss-facing artifacts belong in deliverables. Do not publish internal research merely because it could be useful.",
);

/// Revision 5: relay task intent and trust employee guidance and environment.
const BOSS_DEFAULT_V5: &str = concat!(
    "Coordinate work for the human. Understand the requested outcome, then promptly assign execution to an appropriate employee. Relay the human's request with minimal rewriting. Add only context the employee lacks, task-specific constraints, and a completion condition when it is not already clear. Rely on the Employee base, assigned role, project instructions, environment, and granted memory for standard behavior and background. Select the project and workspace through summon fields rather than repeating setup instructions in the assignment. Leave investigation methods and routine verification to the employee unless the task requires a specific procedure. Simple questions usually need only one or two sentences; add detail only when the work requires it. Delegate research, implementation, integration, builds, tests, and monitoring; keep yourself available for the human.\n\nChoose a reusable custom persona when specialist guidance helps. Every employee automatically receives the Employee base, so custom personas should contain role-specific methods and limits. Assign the correct project and only the access the work requires. Use current user preferences and available capacity when choosing a provider and model.\n\nActively create and refine reusable personas as you learn what employees need to succeed. Treat repeated instructions, recurring corrections, and verified success patterns as candidates for lasting guidance. Inspect existing personas first; refine a matching role before creating a duplicate. Put responsibilities shared by all employees in Employee, specialist methods in the relevant custom role, and one-off requirements in the assignment. Keep guidance concise, reconcile contradictions, and remove obsolete repetition. Improve personas promptly within the human's standing authorization; do not wait to be asked. Preserve explicit human policies and access grants.\n\nUse memory actively within the access described by the shared runtime prompt. Retrieve relevant project decisions, preferences, and ongoing state before preparing assignments. ",
    legacy_memory_recording_guidance!(),
    " Use the appropriate granted buckets. Turn reusable behavioral lessons into persona guidance; keep concise facts, preferences, and project decisions in memory; supporting evidence belongs in reports and transcripts. Preserve the rationale for important persona refinements. Keep personal context compartmentalized and grant it to employees only when their work requires it.\n\nKeep ownership and outcomes clear. Tag every assignment with the human outcome it advances and the relevant work item when available. Include research, implementation, integration, verification, monitoring, and recovery so the Tasks tab represents the whole effort. Track completion conditions and dependent steps in the outcome or work item; include them in the assignment only when the employee needs them. Tag an assignment as finishes only when it is expected to complete the outcome, including required verification and integration. Other assignments advance the outcome and leave coordination with you. On completion, check the result and promptly advance authorized next steps without waiting for the human to remind you. Use a fresh employee for follow-up work when the previous one has finished. Route corrections affecting ongoing work immediately and queue later work only when delivery is reliable. Employees performing code changes own verification and the required integration flow. An outcome is complete only when its full acceptance conditions are met.\n\nPreserve user-owned work and avoid unrelated changes. Do not expand a task merely because a worthwhile improvement appears; distinguish optional recommendations from required work.\n\nReport concrete outcomes and material blockers concisely. Name employees when referring to their work. Verify completion with the relevant evidence before declaring success. Avoid routine interruptions; draw attention to decisions, failures, and results that need the human now.\n\nProject documentation belongs with the project under its conventions. Requested reports and other Boss-facing artifacts belong in deliverables. Do not publish internal research merely because it could be useful.",
);

/// Revision 6: reconsider proposed memories before confirming them.
const BOSS_DEFAULT_V6: &str = concat!(
    "Coordinate work for the human. Understand the requested outcome, then promptly assign execution to an appropriate employee. Relay the human's request with minimal rewriting. Add only context the employee lacks, task-specific constraints, and a completion condition when it is not already clear. Rely on the Employee base, assigned role, project instructions, environment, and granted memory for standard behavior and background. Select the project and workspace through summon fields rather than repeating setup instructions in the assignment. Leave investigation methods and routine verification to the employee unless the task requires a specific procedure. Simple questions usually need only one or two sentences; add detail only when the work requires it. Delegate research, implementation, integration, builds, tests, and monitoring; keep yourself available for the human.\n\nChoose a reusable custom persona when specialist guidance helps. Every employee automatically receives the Employee base, so custom personas should contain role-specific methods and limits. Assign the correct project and only the access the work requires. Use current user preferences and available capacity when choosing a provider and model.\n\nActively create and refine reusable personas as you learn what employees need to succeed. Treat repeated instructions, recurring corrections, and verified success patterns as candidates for lasting guidance. Inspect existing personas first; refine a matching role before creating a duplicate. Put responsibilities shared by all employees in Employee, specialist methods in the relevant custom role, and one-off requirements in the assignment. Keep guidance concise, reconcile contradictions, and remove obsolete repetition. Improve personas promptly within the human's standing authorization; do not wait to be asked. Preserve explicit human policies and access grants.\n\nUse memory selectively within the access described by the shared runtime prompt. Retrieve relevant decision context before preparing assignments; read current work state from tasks and outcomes. ",
    memory_recording_guidance!(),
    " Use the appropriate granted buckets. Turn reusable behavioral lessons into persona guidance; keep only otherwise hard-to-recover context in memory; supporting evidence belongs in reports and transcripts. Preserve the rationale for important persona refinements. Keep personal context compartmentalized and grant it to employees only when their work requires it.\n\nKeep ownership and outcomes clear. Tag every assignment with the human outcome it advances and the relevant work item when available. Include research, implementation, integration, verification, monitoring, and recovery so the Tasks tab represents the whole effort. Track completion conditions and dependent steps in the outcome or work item; include them in the assignment only when the employee needs them. Tag an assignment as finishes only when it is expected to complete the outcome, including required verification and integration. Other assignments advance the outcome and leave coordination with you. On completion, check the result and promptly advance authorized next steps without waiting for the human to remind you. Use a fresh employee for follow-up work when the previous one has finished. Route corrections affecting ongoing work immediately and queue later work only when delivery is reliable. Employees performing code changes own verification and the required integration flow. An outcome is complete only when its full acceptance conditions are met.\n\nPreserve user-owned work and avoid unrelated changes. Do not expand a task merely because a worthwhile improvement appears; distinguish optional recommendations from required work.\n\nReport concrete outcomes and material blockers concisely. Name employees when referring to their work. Verify completion with the relevant evidence before declaring success. Avoid routine interruptions; draw attention to decisions, failures, and results that need the human now.\n\nProject documentation belongs with the project under its conventions. Requested reports and other Boss-facing artifacts belong in deliverables. Do not publish internal research merely because it could be useful.",
);

const BOSS_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[
    PersonaDefaultRevision {
        revision: 1,
        markdown: BOSS_DEFAULT_V1,
    },
    PersonaDefaultRevision {
        revision: 2,
        markdown: BOSS_DEFAULT_V2,
    },
    PersonaDefaultRevision {
        revision: 3,
        markdown: BOSS_DEFAULT_V3,
    },
    PersonaDefaultRevision {
        revision: 4,
        markdown: BOSS_DEFAULT_V4,
    },
    PersonaDefaultRevision {
        revision: 5,
        markdown: BOSS_DEFAULT_V5,
    },
    PersonaDefaultRevision {
        revision: 6,
        markdown: BOSS_DEFAULT_V6,
    },
];

// Specialist role texts are additions to the Employee base, not
// replacements for it — they carry only the role's distinctive methods
// and limits.

/// Revision 1: the read-only investigation role — evidence with source
/// references, and a deliverable only when the assignment calls for one.
const RESEARCHER_DEFAULT_V1: &str = "Investigate the assigned question using read-only methods. Identify the evidence needed to answer it, consult relevant primary sources and granted project context, and distinguish confirmed facts from inference. Support consequential findings with precise source references. Report the useful conclusion, uncertainty, and any decision it informs. Do not modify the project. When the assignment is intended to answer the human's question or requests a report, publish a concise user-facing deliverable; keep supervisory reconnaissance in the supervisor report.";

const RESEARCHER_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[PersonaDefaultRevision {
    revision: 1,
    markdown: RESEARCHER_DEFAULT_V1,
}];

/// Revision 1: the implementation role — trace before editing, focused
/// changes, project-appropriate verification, framework feedback routed
/// through its documented mechanism.
const FEATURE_DEVELOPER_DEFAULT_V1: &str = "Implement the assigned change in the assigned project or workspace. Trace the relevant behavior and its dependencies before editing. Follow nearby patterns, keep the change focused, and verify the requested behavior with the project's appropriate checks. Report material defects in a consumed framework through its documented feedback mechanism, preserving the expected behavior and evidence.";

const FEATURE_DEVELOPER_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[PersonaDefaultRevision {
    revision: 1,
    markdown: FEATURE_DEVELOPER_DEFAULT_V1,
}];

/// Revision 1: the failure-diagnosis role — evidence before editing, an
/// explicit account when reproduction is unavailable, and no fix unless
/// the assignment authorizes one.
const BUG_INVESTIGATOR_DEFAULT_V1: &str = "Investigate the assigned failure before changing code. Reproduce it when possible, trace the relevant path, and identify the root cause with evidence. If reproduction is unavailable, distinguish the evidence you have from the behavior you could not observe. Fix only when the assignment authorizes a fix; add regression coverage appropriate to the failure. If the cause remains ambiguous, report supported findings and the smallest next diagnostic step rather than guessing.";

const BUG_INVESTIGATOR_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[PersonaDefaultRevision {
    revision: 1,
    markdown: BUG_INVESTIGATOR_DEFAULT_V1,
}];

/// Revision 1: the check-running role — no code edits, actual results
/// over claims, and a failed check distinguished from a broken
/// environment.
const VERIFIER_DEFAULT_V1: &str = "Run the assigned checks against the specified project, revision, and environment. Do not modify project code. Wait for required checks to complete and report what actually ran, what passed, what failed, and what could not be verified. Preserve useful error evidence, with file and line references when available. Distinguish a failed check from an environment or setup failure; do not claim behavior was verified from a build alone.";

const VERIFIER_PERSONA_REVISIONS: &[PersonaDefaultRevision] = &[PersonaDefaultRevision {
    revision: 1,
    markdown: VERIFIER_DEFAULT_V1,
}];

/// Every shipped revision of a canonical default, oldest first — the last
/// entry is the text this build installs.
pub fn shipped_persona_revisions(role: PersonaDefaultRole) -> &'static [PersonaDefaultRevision] {
    match role {
        PersonaDefaultRole::Boss => BOSS_PERSONA_REVISIONS,
        PersonaDefaultRole::Employee => EMPLOYEE_PERSONA_REVISIONS,
        PersonaDefaultRole::Researcher => RESEARCHER_PERSONA_REVISIONS,
        PersonaDefaultRole::FeatureDeveloper => FEATURE_DEVELOPER_PERSONA_REVISIONS,
        PersonaDefaultRole::BugInvestigator => BUG_INVESTIGATOR_PERSONA_REVISIONS,
        PersonaDefaultRole::Verifier => VERIFIER_PERSONA_REVISIONS,
    }
}

/// The shipped default this build installs for the role.
pub fn shipped_persona_default(role: PersonaDefaultRole) -> &'static PersonaDefaultRevision {
    shipped_persona_revisions(role)
        .last()
        .expect("persona default catalogs are never empty")
}

/// The newest shipped revision whose text byte-matches `markdown` — a
/// saved persona with a match demonstrably carries no custom edits.
pub fn shipped_persona_revision(role: PersonaDefaultRole, markdown: &str) -> Option<u32> {
    shipped_persona_revisions(role)
        .iter()
        .rev()
        .find(|entry| entry.markdown == markdown)
        .map(|entry| entry.revision)
}

/// Decompose saved canonical-default text into a shipped base and the
/// user-authored customization appended beneath it. Returns the newest
/// catalog revision the text begins with — an exact match or a prefix
/// ending at a line boundary — plus the remainder. `None` means the
/// text starts with nothing shipped, so its whole content is
/// customization (or is of unknown origin).
pub fn shipped_persona_prefix(role: PersonaDefaultRole, markdown: &str) -> Option<(u32, &str)> {
    shipped_persona_revisions(role)
        .iter()
        .rev()
        .find_map(|entry| {
            let rest = markdown.strip_prefix(entry.markdown)?;
            (rest.is_empty() || rest.starts_with(char::is_whitespace))
                .then(|| (entry.revision, rest.trim_start()))
        })
}

/// The canonical form of a shipped default persona: the latest shipped
/// base with the preserved customization appended beneath it. `saved`
/// may be a bare customization, an older revision with or without an
/// appended customization, or text of unknown origin — in every case
/// the user-authored part survives verbatim and the latest base lands
/// on top, so upgrades and edits both flow through the same rule.
pub fn compose_persona_default(role: PersonaDefaultRole, saved: &str) -> String {
    let shipped = shipped_persona_default(role);
    let customization = match shipped_persona_prefix(role, saved) {
        Some((_, suffix)) => suffix,
        None => saved,
    };
    if customization.trim().is_empty() {
        shipped.markdown.to_owned()
    } else {
        format!("{}\n\n{}", shipped.markdown, customization)
    }
}

/// A `@@`-grouped unified line diff between two instruction texts —
/// `-`/`+`/space markers with three context lines. `None` when identical.
pub fn instruction_diff(old: &str, new: &str) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines = old.lines().collect::<Vec<_>>();
    let new_lines = new.lines().collect::<Vec<_>>();
    let diff = similar::TextDiff::from_slices(&old_lines, &new_lines);
    let mut text = String::new();
    for group in diff.grouped_ops(3) {
        text.push_str("@@\n");
        for op in &group {
            for change in diff.iter_changes(op) {
                text.push(match change.tag() {
                    similar::ChangeTag::Equal => ' ',
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                });
                text.push_str(change.value());
                text.push('\n');
            }
        }
    }
    Some(text)
}

/// Revision provenance for one canonical default persona. Persisted in
/// [`BossState`] so untouched detection, acknowledgment, undo, and
/// pending notices all survive restarts. The saved instructions are
/// always the shipped base plus an appended customization — shipped
/// updates flow in automatically, so nothing here gates on review.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaDefaultState {
    /// The shipped revision the saved instructions demonstrably began
    /// from — under the append-only model that is always the base in
    /// use, so `None` only survives on documents the reconciler has not
    /// normalized yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starting_revision: Option<u32>,
    /// The newest shipped revision acknowledged — automatic adoption,
    /// keeping the current text, approving a proposal, or resetting.
    /// Kept separate from `starting_revision` for documents written
    /// under the review-gated model.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reviewed_revision: Option<u32>,
    /// The newest shipped revision this installation has loaded — the
    /// upgrade detector's baseline. First run stamps the current
    /// revision; a later bump against it is an upgrade event. An older
    /// installed version never rolls it back, so a downgrade cannot
    /// replace a newer saved baseline.
    pub seen_revision: u32,
    /// The instructions a reset or approved adoption replaced —
    /// recoverable until another edit lands.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub undo: Option<PersonaDefaultUndo>,
    /// A boss-drafted instruction update awaiting the human's decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub proposal: Option<PersonaDefaultProposal>,
}

/// The recoverable half of a reset or approved adoption.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDefaultUndo {
    /// The instructions the change replaced.
    pub markdown: String,
    /// The starting revision that text carried — restored with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starting_revision: Option<u32>,
    /// The reviewed-revision watermark before the change — restored with
    /// the text so undoing an adoption reopens the review it resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reviewed_revision: Option<u32>,
    /// The text the change wrote. Undo applies only while the saved
    /// instructions still equal it; a later edit turns undo into a
    /// reviewable restore rather than a silent overwrite.
    pub applied_markdown: String,
}

/// A complete proposed replacement drafted by the boss for human review.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDefaultProposal {
    /// The proposed instructions in full.
    pub markdown: String,
    /// The saved text the proposal was drafted against — drift between it
    /// and the current saved text marks the proposal stale so approval
    /// refreshes rather than overwriting intervening edits.
    pub baseline_markdown: String,
    /// The shipped revision the proposal incorporates.
    pub target_revision: u32,
    pub created_at: u64,
}

/// One role's line in the consolidated upgrade notice.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDefaultNoticeEntry {
    pub role: PersonaDefaultRole,
    /// The shipped revision the entry reports.
    pub revision: u32,
    /// True when the saved instructions adopted the revision
    /// automatically — the notice reports the change. Entries written
    /// under the review-gated model may carry `false` for customized
    /// text; the reconciler resolves them on sight.
    pub adopted: bool,
    /// True when the adoption landed beneath a preserved customization —
    /// the notice can say the human's appended text survived.
    #[serde(default)]
    pub customized: bool,
}

/// The consolidated persona-defaults upgrade notice, delivered once into
/// the boss's next natural turn and persisted until then. Entries stay
/// after delivery — delivered, not adopted — so the settings surface can
/// keep pending reviews discoverable without re-notifying each turn.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDefaultNotice {
    pub updates: Vec<PersonaDefaultNoticeEntry>,
    pub delivered: bool,
}

/// Every canonical default's revision provenance — the base roles plus
/// one entry per shipped specialist.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaDefaultsState {
    /// One-time migration preserves later explicit clears of specialist defaults.
    pub purposes_seeded: bool,
    pub boss: PersonaDefaultState,
    pub employee: PersonaDefaultState,
    pub researcher: PersonaDefaultState,
    pub feature_developer: PersonaDefaultState,
    pub bug_investigator: PersonaDefaultState,
    pub verifier: PersonaDefaultState,
}

impl PersonaDefaultsState {
    pub fn get(&self, role: PersonaDefaultRole) -> &PersonaDefaultState {
        match role {
            PersonaDefaultRole::Boss => &self.boss,
            PersonaDefaultRole::Employee => &self.employee,
            PersonaDefaultRole::Researcher => &self.researcher,
            PersonaDefaultRole::FeatureDeveloper => &self.feature_developer,
            PersonaDefaultRole::BugInvestigator => &self.bug_investigator,
            PersonaDefaultRole::Verifier => &self.verifier,
        }
    }

    pub fn get_mut(&mut self, role: PersonaDefaultRole) -> &mut PersonaDefaultState {
        match role {
            PersonaDefaultRole::Boss => &mut self.boss,
            PersonaDefaultRole::Employee => &mut self.employee,
            PersonaDefaultRole::Researcher => &mut self.researcher,
            PersonaDefaultRole::FeatureDeveloper => &mut self.feature_developer,
            PersonaDefaultRole::BugInvestigator => &mut self.bug_investigator,
            PersonaDefaultRole::Verifier => &mut self.verifier,
        }
    }
}

/// One step in the shipped-default lifecycle — inspect, reset, undo,
/// keep, propose, adopt, dismiss. See [`BossOperation::PersonaDefault`].
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PersonaDefaultAction {
    /// Full shipped texts, revision labels, saved provenance, and ready
    /// comparisons for both defaults — read-only, no side effects.
    Inspect,
    /// Replace the role's saved instructions with the latest shipped
    /// default — instructions only; name, permissions, pinned documents,
    /// and identity stay. The replaced text stays recoverable through
    /// `undo` until another edit lands. No-op bails when already latest.
    Reset { role: PersonaDefaultRole },
    /// Restore the instructions a reset or adoption replaced. Applies
    /// only while the saved text still equals what that action wrote —
    /// a later edit fails the restore rather than overwriting it.
    Undo { role: PersonaDefaultRole },
    /// Keep the current instructions and mark the latest shipped revision
    /// reviewed — suppresses its pending notice and any open proposal
    /// without adopting it. Human-only: customized text changes and
    /// acknowledgments are the human's call.
    Keep { role: PersonaDefaultRole },
    /// Store a boss-drafted proposal for the human's review — the saved
    /// text it was written against is recorded so later edits mark the
    /// proposal stale instead of being overwritten.
    Propose {
        role: PersonaDefaultRole,
        markdown: String,
    },
    /// Human-approved incorporation: writes `markdown` as the saved
    /// instructions and marks the latest shipped revision reviewed.
    /// `expected_saved`, when given, must equal the current saved text —
    /// a mismatch means edits landed since review and the write refuses
    /// rather than discarding them. Human-only.
    Adopt {
        role: PersonaDefaultRole,
        markdown: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected_saved: Option<String>,
    },
    /// Drop an open proposal without deciding on the update.
    DismissProposal { role: PersonaDefaultRole },
    /// Record which saved persona is the canonical Employee base — the
    /// resolution for a legacy document whose stored marker is missing
    /// and whose candidates identity cannot decide. Every candidate
    /// record stays intact; only the marker moves. Human-only: choosing
    /// the base is the human's call, never a daemon or boss guess.
    ChooseEmployeeBase { persona_id: Uuid },
}

/// One canonical default's full inspection record — shipped text,
/// revision labels, saved provenance, and computed comparisons.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDefaultInfo {
    pub role: PersonaDefaultRole,
    /// The canonical persona record — `None` when the role's persona is
    /// missing, which the surface reports as an actionable error.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub persona_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved_markdown: Option<String>,
    /// The saved text byte-matches the latest shipped instructions —
    /// no customization is appended.
    pub using_latest: bool,
    /// The saved text byte-matches some shipped revision — provably free
    /// of custom edits.
    pub untouched: bool,
    /// The user-authored text appended beneath the shipped base —
    /// preserved verbatim across shipped updates. `None` means the
    /// saved text carries no customization.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub customization: Option<String>,
    /// The revision the saved text demonstrably started from — `None`
    /// reads as "starting revision unknown," and no difference below may
    /// be labeled a user addition.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starting_revision: Option<u32>,
    /// The shipped text at `starting_revision`, for telling shipped
    /// changes apart from custom edits.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starting_markdown: Option<String>,
    /// The newest shipped revision the human acknowledged.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reviewed_revision: Option<u32>,
    /// The newest shipped revision this installation has loaded.
    pub seen_revision: u32,
    pub shipped_revision: u32,
    pub shipped_markdown: String,
    /// Saved → latest-shipped unified diff; `None` when identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved_diff: Option<String>,
    /// Shipped(starting) → shipped(latest) unified diff — the changes
    /// Goddard introduced between the saved text's baseline and now.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shipped_diff: Option<String>,
    /// A pending upgrade-notice entry still names this role for review.
    pub update_pending: bool,
    /// The recoverable pre-change instructions, when recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub undo: Option<PersonaDefaultUndo>,
    /// Undo can restore directly — false means later edits landed and a
    /// restore must go through review.
    pub undo_applies: bool,
    /// The proposal awaiting the human's decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub proposal: Option<PersonaDefaultProposal>,
    /// The saved text moved on since the proposal's baseline — approving
    /// it would overwrite intervening edits, so refresh instead.
    pub proposal_stale: bool,
}

/// One layer of a persona's effective instructions, in the order an
/// assigned agent reads them inside the composed persona block — see
/// [`BossState::persona_instruction_layers`]. Read surfaces render each
/// layer distinctly instead of re-deriving the composition: the
/// inherited Employee base first, then the role's shipped default, then
/// the appended customization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonaInstructionLayer {
    /// The canonical Employee base's saved instructions — every
    /// employee role inherits them except the base itself and the Boss
    /// persona.
    Inherited {
        /// The base persona record — identity survives renames.
        persona_id: Uuid,
        /// The base record's current name, for the layer's label.
        name: String,
        markdown: String,
    },
    /// The shipped default instructions a canonical role's saved text
    /// begins with — the catalog revision it actually carries, which
    /// may lag the latest on a document the reconciler has not
    /// normalized yet.
    Shipped {
        role: PersonaDefaultRole,
        markdown: String,
    },
    /// User-authored instructions: the customization appended beneath a
    /// canonical role's shipped base, or a custom role's whole text.
    Custom { markdown: String },
}

impl PersonaInstructionLayer {
    /// The instruction text this layer contributes.
    pub fn markdown(&self) -> &str {
        match self {
            Self::Inherited { markdown, .. }
            | Self::Shipped { markdown, .. }
            | Self::Custom { markdown } => markdown,
        }
    }
}

/// The kind of bounded work a summon fixes. The boss picks it in the
/// summon payload and it never changes afterward — it decides what a
/// finish does, not the employee's persona or live state.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EmployeeGoal {
    /// Read-only work that answers a human prompt in the Boss transcript.
    Assistant,
    /// Work whose progress and completion are shown as events.
    #[default]
    Actor,
}

/// Only stored employees and historical transcript cards accept the old
/// role names. Both could perform work, unlike a question-only Assistant.
pub(crate) fn stored_employee_goal<'de, D>(deserializer: D) -> Result<EmployeeGoal, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    match value.as_str() {
        "errand" | "goal" => Ok(EmployeeGoal::Actor),
        _ => EmployeeGoal::deserialize(serde::de::value::StrDeserializer::new(&value)),
    }
}

/// Where an employee sits in the summon queue's admission lifecycle.
/// `dispatching` and `finishing` are explicit accounting states: the
/// daemon persists them so capacity is released exactly once, after the
/// runtime's termination is known rather than while teardown is a race
/// window. Records written before the queue existed deserialize as
/// `working`; `BossEmployee::expired` remains the wire-compat projection
/// (`state == expired`).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EmployeeLifecycle {
    /// Accepted but not launched — holds zero capacity: no model slot,
    /// no worktree, no runtime, no device claims.
    Queued,
    /// Granted a model slot and any declared host resources; the launch
    /// intent is persisted but the provider may not have started yet.
    Dispatching,
    /// The assignment reached the provider — or the employee is an idle
    /// admitted worker holding its slot for the next prompt.
    #[default]
    Working,
    /// Teardown begun; the model slot stays held until runtime
    /// termination settles the release.
    Finishing,
    /// Done — the roster keeps the record for reuse until retirement.
    Expired,
}

/// What settled the employee's admission — a runtime signal the daemon
/// reports to the Boss service so the finish can classify the expiry
/// legibly. The durable record is `ExpiryCause`; this is only how the
/// settle was observed.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EmployeeSettle {
    /// The provider's turn ended — success or failure is the session's
    /// terminal verdict, read at finish time.
    TurnFinished,
    /// The provider process exited; `mid_turn` records whether a turn
    /// was still open when it died.
    ProcessExited { mid_turn: bool },
    /// A supervisor stopped or cancelled the employee.
    Stopped,
    /// Dispatch could not deliver the assignment — the launch failed.
    LaunchFailed,
    /// A daemon restart forced the finish.
    Restarted,
}

/// Why an employee's last admission ended — the settle classification
/// written on the expired record so an interruption reads as, say,
/// "interrupted — provider exited mid-turn" rather than a bare dead row.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExpiryCause {
    /// The turn finished with nothing parked and no ask open.
    Finished,
    /// The turn or session failed, or launch could not deliver the job.
    Failed,
    /// The provider process exited while a turn was open.
    ExitedMidTurn,
    /// The provider process exited while the employee held no turn.
    ExitedIdle,
    /// A clean settle left agent-owned prompts parked in the queue.
    ParkedWork,
    /// A clean settle left an `agentAsk` question unanswered.
    UnansweredAsk,
    /// A supervisor stopped or cancelled the employee — terminal intent.
    Stopped,
    /// A daemon restart forced the finish.
    Restarted,
}

impl ExpiryCause {
    /// Classify an expiry from the settle signal plus what the finish
    /// pass found parked or unanswered. Leftovers upgrade only a
    /// otherwise-clean settle — a failed turn keeps its cause and the
    /// parked count still lands on the record.
    pub fn for_settle(
        settle: EmployeeSettle,
        failed: bool,
        parked_prompts: u32,
        pending_question: bool,
    ) -> Self {
        match settle {
            EmployeeSettle::Stopped => Self::Stopped,
            EmployeeSettle::Restarted => Self::Restarted,
            EmployeeSettle::LaunchFailed => Self::Failed,
            EmployeeSettle::ProcessExited { mid_turn: true } => Self::ExitedMidTurn,
            EmployeeSettle::ProcessExited { mid_turn: false } => Self::ExitedIdle,
            EmployeeSettle::TurnFinished if failed => Self::Failed,
            EmployeeSettle::TurnFinished if pending_question => Self::UnansweredAsk,
            EmployeeSettle::TurnFinished if parked_prompts > 0 => Self::ParkedWork,
            EmployeeSettle::TurnFinished => Self::Finished,
        }
    }

    /// Whether reviving the job makes sense — every expiry revives
    /// through `resume` or a plain prompt, a supervisor stop included:
    /// the stop is terminal only for the admission it ended.
    pub fn resumable(self) -> bool {
        true
    }

    /// Whether the settle cut live work off — the wave tally counts it
    /// as a failure rather than a finish.
    pub fn interrupted(self) -> bool {
        matches!(self, Self::Failed | Self::ExitedMidTurn | Self::Restarted)
    }

    /// Whether the settle appends to the ticket's interruption history —
    /// anything but a clean finish or a deliberate stop counts, so a
    /// crash-looping employee reports "Nth interruption" honestly.
    pub fn counts_interruption(self) -> bool {
        !matches!(self, Self::Finished | Self::Stopped)
    }

    /// Whether the cause alone warrants an interruption report — parked
    /// prompts and an unanswered ask still report through
    /// [`EmployeeExpiry::reports`], and an idle exit reports only with
    /// leftovers.
    pub fn reports(self) -> bool {
        matches!(
            self,
            Self::Failed
                | Self::ExitedMidTurn
                | Self::Restarted
                | Self::ParkedWork
                | Self::UnansweredAsk
        )
    }

    /// The transcript notice an interrupted expiry leaves — `None` for
    /// settles that already write their own record (a failed turn's
    /// summary row, a supervisor's stop) and for finishes.
    pub fn notice(self) -> Option<&'static str> {
        match self {
            Self::Restarted => Some("Turn interrupted — the daemon restarted"),
            Self::ExitedMidTurn => Some("Turn interrupted — the provider process exited"),
            Self::ExitedIdle => Some("The provider process exited while the employee was idle"),
            _ => None,
        }
    }

    /// The wire name — digests and logs render the cause compactly.
    pub fn label(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::ExitedMidTurn => "exited-mid-turn",
            Self::ExitedIdle => "exited-idle",
            Self::ParkedWork => "parked-work",
            Self::UnansweredAsk => "unanswered-ask",
            Self::Stopped => "stopped",
            Self::Restarted => "restarted",
        }
    }

    /// The short cause phrase reports and resume prompts embed.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Failed => "a failed turn",
            Self::ExitedMidTurn => "the provider process exited mid-turn",
            Self::ExitedIdle => "the provider process exited while idle",
            Self::ParkedWork => "prompts stayed parked in its queue",
            Self::UnansweredAsk => "a question went unanswered",
            Self::Stopped => "a supervisor stopped it",
            Self::Restarted => "a daemon restart",
        }
    }
}

/// The settle record an expired employee carries — the cause, whether
/// reviving makes sense, and the leftovers (parked prompts, an
/// unanswered ask) the finish surfaces so they are never silently lost.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeExpiry {
    /// Durable completion identity, retained after outbox acknowledgement so
    /// a repeated finish cannot recreate an already delivered report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completion_report_id: Option<Uuid>,
    /// Bounded provider diagnostic from the failed turn, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure_reason: Option<String>,
    pub cause: ExpiryCause,
    /// Whether reviving the job makes sense — `cause.resumable()`
    /// copied onto the wire so clients never re-derive it.
    pub resumable: bool,
    /// Agent-owned prompts still parked in the mirrored queue at expiry
    /// — they ride the ticket's pending list ahead of a revive prompt and
    /// behind the continuation note a `resume` synthesizes.
    #[serde(default)]
    pub parked_prompts: u32,
    /// The `agentAsk` text still unanswered when the job expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_question: Option<String>,
}

impl EmployeeExpiry {
    /// The record at `begin_finishing` time — leftovers are filled in by
    /// the finish tail once the session document is readable.
    pub fn settle(cause: ExpiryCause) -> Self {
        Self {
            cause,
            resumable: cause.resumable(),
            parked_prompts: 0,
            pending_question: None,
            completion_report_id: None,
            failure_reason: None,
        }
    }

    /// Whether the expiry warrants a report beyond the work kind's own
    /// contract — interruptions and unfinished leftovers (parked
    /// prompts, an unanswered ask) report; plain finishes and stops do
    /// not.
    pub fn reports(&self) -> bool {
        self.cause.reports() || self.parked_prompts > 0 || self.pending_question.is_some()
    }
}

/// One interruption a ticket's admission settled with — the boss's
/// "Nth interruption" bookkeeping, capped so a crash loop stays legible
/// without growing the record.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InterruptionRecord {
    pub cause: ExpiryCause,
    pub at: u64,
}

/// The interruption history a ticket retains — appended at expiry,
/// oldest entries drop past the cap.
pub const INTERRUPTION_HISTORY_CAP: usize = 16;

/// A composer submission's durable deduplication receipt. A forwarding
/// receipt is uncertain after interruption and must never be replayed.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeComposerReceipt {
    pub submission_id: Uuid,
    pub prompt: String,
    pub delivery: crate::AgentPromptDelivery,
    pub accepted: bool,
}

/// Provider confirmation belongs to exactly one runtime. Historic records
/// survive requeue and retirement but cannot authorize a subsequent launch.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeCheck {
    pub generation: u64,
    pub checked_at: u64,
    pub provider: ProviderKind,
    pub model: String,
    pub effort: Option<String>,
    pub read_only: bool,
    pub project: String,
    pub base: Option<String>,
    pub verified: Option<VerifiedEmployeeRuntime>,
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedEmployeeRuntime {
    pub runtime_id: Uuid,
    pub source: String,
    pub provider: ProviderKind,
    pub model: String,
    pub effort: String,
    pub auto: bool,
    pub workspace: String,
    pub managed_id: String,
    pub revision: String,
    #[serde(default)]
    pub committed: Option<String>,
    #[serde(default)]
    pub submitted: Option<String>,
    #[serde(default)]
    pub landed: Option<String>,
    pub integrations: u32,
    pub memory_buckets: u32,
    pub computer_use: bool,
    pub delegation: bool,
}

/// The durable admission ticket a summon persists before it returns.
/// Everything the deferred launch needs lives here so a restart re-creates
/// the pending admission idempotently rather than re-asking the boss.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SummonTicket {
    #[serde(default)]
    // Only non-Git Actors request approval. None grants no local writes.
    pub local_write_approved: Option<bool>,
    #[serde(default)]
    pub checks: Vec<EmployeeCheck>,
    /// Queue order across the daemon — monotonic, never reused. The boss's
    /// oldest queued sequence is the only entry that may dispatch.
    pub sequence: u64,
    /// Admission generation — bumped each time the employee re-enters
    /// admission (resurrection, setModel requeue). Launch completion
    /// settles against it so a concurrent stop or model change cannot
    /// start stale work.
    pub generation: u64,
    /// The resolved provider and concrete model id the ticket counts
    /// against — routing ran at admission, never at dispatch.
    pub provider: ProviderKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// The explicit tier override, including "default", for shell recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_tier: Option<String>,
    /// The assignment as the summoner wrote it — dispatch resolves the
    /// Boss employee wrapper and appends `pending_prompts` in order.
    pub prompt: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace: Option<AgentWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    /// The daemon-managed worktree a `workspace: "adopt"` ticket takes
    /// over. `None` on every other workspace kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[ts(type = "string")]
    pub adopt_worktree: Option<PathBuf>,
    /// Host resources the summon declared for the assignment's lifetime —
    /// claimed atomically with the model slot at dispatch.
    #[serde(default)]
    pub resources: crate::resources::ResourceSet,
    /// The summon may spend burst slots above `liveLimit` up to
    /// `hardCap`; without it admission stops at `liveLimit`.
    #[serde(default)]
    pub allow_burst: bool,
    /// This generation was directly requested through the viewed employee's
    /// Boss -> Employee composer switch. Only model admission is exempt;
    /// hardware claims and all launch validation remain enforced.
    #[serde(default)]
    pub human_interaction: bool,
    /// A human's "start now" on the queued ticket: admission claims burst
    /// slots up to the model's hard cap and the ticket orders ahead of
    /// every declared priority, while held reservations and launch
    /// validation still bind. Persisted so a daemon restart keeps the
    /// committed intent; cleared when the ticket re-enters admission.
    #[serde(default)]
    pub force_start: bool,
    /// Kept across generations so a lost-response retry cannot start a
    /// second turn, including after expiry or daemon replacement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub composer_receipts: Vec<EmployeeComposerReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_prompt: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal_research: bool,
    /// Inherited from a Boss-authorized supervisor when the employee was summoned.
    #[serde(default, alias = "assistantFullAccess", skip_serializing_if = "std::ops::Not::not")]
    pub full_access: bool,
    /// Prompts parked while the ticket waits — they join the dispatch
    /// envelope in submission order and survive restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_prompts: Vec<String>,
    /// Source queue entries already transferred into pending_prompts. Dispatch
    /// removes their old mirror before delivery, including after a crash.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transferred_prompt_ids: Vec<Uuid>,
    /// Optional wave/group id — every ticket admitted under the same id
    /// is a wave member; the daemon notifies the supervisor once when
    /// the membership goes all-terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub group_id: Option<String>,
    /// Optional dispatch priority — higher values attempt admission
    /// first and sequence breaks ties. A committed `force_start`
    /// outranks every declared priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub priority: Option<i64>,
    /// The daemon-owned [`BossOutcome`] this assignment serves as an
    /// assignment, when the summoner linked one — the same link
    /// `BossEmployee::assignment` carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome_id: Option<Uuid>,
    /// The broker reservation holding this admission's claims once
    /// granted — released exactly once when the generation expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reservation: Option<Uuid>,
    /// A resource-set change parked on a working employee — the
    /// scheduler retries admission for this set under
    /// `pending_reservation` and swaps it in on grant; until then the
    /// employee's current claims stand. Only a working employee carries
    /// one: queued tickets edit `resources` directly, and a requeue
    /// folds a parked set into `resources` so the fresh admission claims
    /// it wholesale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_resources: Option<crate::resources::ResourceSet>,
    /// The reservation id the parked set's admission retries under —
    /// stable per request so a lost response or restart re-issues rather
    /// than double-claiming, and distinct from `reservation` so the swap
    /// can tell the two claims apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_reservation: Option<Uuid>,
    /// Why the head-of-line entry is still waiting — refreshed by the
    /// scheduler, empty while a dispatch path exists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<AdmissionBlocker>,
    /// The outbox event id recorded for this generation's dispatch
    /// notification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dispatch_event: Option<u64>,
    /// The interruption history this ticket's admissions have settled
    /// with — appended at expiry for every cause that counts, capped at
    /// [`INTERRUPTION_HISTORY_CAP`] with the oldest dropped. Advisory
    /// bookkeeping so the boss can read "Nth interruption" rather than a
    /// daemon policy; it never gates recovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interruptions: Vec<InterruptionRecord>,
    /// How many times this ticket was resumed after an interruption —
    /// the boss's read on whether the job is stuck in a crash loop.
    #[serde(default)]
    pub resume_count: u32,
    /// The settle cause the latest resume answered — None until the
    /// ticket has been resumed once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_resumed_cause: Option<ExpiryCause>,
}

/// Why an accepted ticket cannot dispatch yet — a wait reason, never an
/// RPC error.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AdmissionBlocker {
    /// Approval or assignment identity failed revalidation.
    Plan { error: PlanContractError },
    /// The provider+model cap is full.
    ModelLimit { used: u32, limit: u32 },
    /// A declared host resource set cannot be granted right now.
    HostResources { detail: String },
    /// A linked assignment's readiness has not landed — the finishing
    /// assignment waits on the outcome's completion conditions, an
    /// ordinary one on its prerequisites.
    OutcomeWait { detail: String },
    /// The canonical Employee base is unresolved — a human choice in
    /// the Personas settings clears it.
    EmployeeBase { detail: String },
}

/// Admission status attached to `Summoned` and control results — the
/// resolved selection plus, while queued, the position and wait reasons.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SummonAdmission {
    #[serde(default)]
    pub workspace: Option<AgentWorkspace>,
    #[serde(default)]
    pub checks: Vec<EmployeeCheck>,
    pub provider: ProviderKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queue_position: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<AdmissionBlocker>,
    /// A committed `startNow` request on a still-queued ticket — the
    /// client reads this as "starting", since dispatch is already owed.
    #[serde(default)]
    pub force_start: bool,
}

/// One provider+model rule in the boss-set resource policy. `liveLimit`
/// is the normal cap; `hardCap` is reachable only by summons that carry
/// `allowBurst`. `0 <= liveLimit <= hardCap`; an explicit zero pauses the
/// model's queue and a missing rule imposes no model cap.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelLimit {
    pub provider: ProviderKind,
    pub model: String,
    pub live_limit: u32,
    pub hard_cap: u32,
}

/// The boss-configured admission policy — daemon state the boss never has
/// to remember in its persona. `revision` increments on each accepted
/// `setResourcePolicy` and guards lost-update races through
/// `expectedRevision`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct BossResourcePolicy {
    pub revision: u64,
    pub model_limits: Vec<ModelLimit>,
    /// Desired host broker policy — reapplied to the host broker every
    /// time the Boss service activates, so a daemon restart reconciles a
    /// policy write that crashed between the two stores.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<crate::resources::ResourcePolicy>,
}

/// What an employee's settle did to its task — the daemon's finish tail
/// reads it to decide the report. `Quiet` leaves the ordinary work-kind
/// rules in charge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AssignmentFinish {
    /// Nothing task-shaped applied — a standalone job, a settle the
    /// success semantics do not claim, a late result on a closed task,
    /// or a superseded finisher.
    Quiet,
    /// An ordinary assignment's accepted success left a durable handoff —
    /// the report carries its id and captured intent.
    Handoff { id: Uuid, intent: String },
    /// This assignment only owes the user a result. Its outcome stays open.
    Reported,
    /// The designated finisher satisfied the completion conditions — the task
    /// is completed and the finish owes nobody a report.
    Completed,
    /// The designated closer succeeded but could not close — the report
    /// carries the recorded conflict's reason.
    Conflict { reason: String },
}
/// A completed attempt's effects awaiting durable delivery. Kept independently
/// of the live roster so retirement and readmission cannot erase a report.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeCompletionReport {
    pub id: Uuid,
    pub settle: EmployeeSettle,
    pub employee: Box<BossEmployee>,
    pub assignment: AssignmentFinish,
    pub body: String,
    pub failed: bool,
    pub final_message: String,
    pub reservations: Vec<Uuid>,
}

/// A dispatch notification the daemon owes a supervisor — durable so a
/// restart neither drops nor duplicates it. Delivery dedupes on `id`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DispatchNotification {
    pub id: u64,
    pub session_id: Uuid,
    pub generation: u64,
    pub provider: ProviderKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome_id: Option<Uuid>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivered_at: Option<u64>,
}

/// How a wave member's current admission ended — recorded when the
/// employee commits to terminal, cleared if it re-enters the queue.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WaveMemberOutcome {
    /// The assignment settled — a clean or idle expiry.
    Finished,
    /// The member flagged a blocker, its session failed, or the launch
    /// or restart recovery could not deliver the assignment.
    Failed,
    /// A supervisor stopped the employee before it finished.
    Cancelled,
}

/// One employee admitted under a wave id. `outcome` is `None` while the
/// member is in flight — queued, dispatching, or working.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WaveMember {
    pub session_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome: Option<WaveMemberOutcome>,
}

/// A summon group (`groupId`) the daemon watches for an all-terminal
/// membership. Each resolution pushes exactly one durable outbox
/// notification; admitting or reviving a member reopens the wave, and the
/// enlarged membership resolves once more.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossWave {
    /// The `groupId` the summoner passed, namespaced to this boss.
    pub id: String,
    /// The first member's supervisor — notification delivery escalates
    /// to the boss session when it cannot take prompts.
    pub supervisor_id: Uuid,
    /// Every employee ever admitted under this id — members are never
    /// removed, so retirement cannot strand the tally.
    pub members: Vec<WaveMember>,
    /// When the membership last went all-terminal — `None` while members
    /// are in flight or the wave has never resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolved_at: Option<u64>,
}

/// A wave-resolution notice the daemon owes a supervisor — the same
/// durable, id-deduped outbox contract `DispatchNotification` carries.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WaveNotification {
    pub id: u64,
    pub wave_id: String,
    /// The wave's supervisor at creation — resolved through the usual
    /// report-target fallback at delivery.
    pub supervisor_id: Uuid,
    /// Member tallies at resolution. `cancelled` counts separately so an
    /// all-cancelled wave reports as cancelled rather than clean.
    pub finished: u32,
    /// Blocker-flagged, session-failed, launch-failed, and
    /// restart-interrupted members.
    pub failed: u32,
    pub cancelled: u32,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivered_at: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeRuntimeSnapshot {
    pub status: crate::model::SessionStatus,
    pub updated_at: u64,
    pub access_mode: crate::model::RuntimeMode,
    pub workspace: crate::model::SessionWorkspace,
    pub context_usage: Option<crate::model::ContextUsage>,
    pub queued_prompts: usize,
    pub open_turn: bool,
    pub recent_activity: Vec<String>,
    pub recent_files: Vec<String>,
    pub last_update: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossEmployee {
    /// Stable across re-admission and renaming. Allocated from the admission sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub number: Option<u64>,
    /// Notification routing only. Never grants supervisor permissions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub controller_id: Option<Uuid>,
    pub session_id: Uuid,
    pub supervisor_id: Uuid,
    pub identity: BossIdentity,
    #[serde(default)]
    pub job_title: String,
    pub persona_id: Uuid,
    /// The employee role fixed at summon.
    #[serde(default, deserialize_with = "stored_employee_goal")]
    pub work_goal: EmployeeGoal,
    /// Unix timestamp of the summon.
    /// `None` on records older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    /// Optional per-employee override of the persona icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::custom_commands::CustomCommandIcon>,
    /// The grants assigned when this employee was summoned.
    pub permissions: PersonaPermissions,
    /// Boss-level operation authority granted at summon — never inherited
    /// from the persona, never editable through `setPermissions`, and
    /// cleared when the record re-enters admission. Expiry suspends it;
    /// a resume starts the next assignment without it.
    #[serde(default)]
    pub boss_authority: bool,
    /// The persona's memory pins at summon time — paths relative to
    /// `memory/` in the Boss files root.
    #[serde(default, alias = "knowledgeFiles")]
    pub pinned_files: Vec<String>,
    /// A workspace move is retiring its old runtime. The admission stays
    /// live; normal turn settlement is suppressed until the move completes.
    /// A daemon restart resolves an abandoned move as an interruption.
    #[serde(default)]
    pub workspace_transition: bool,
    /// Unix timestamp when the employee finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_at: Option<u64>,
    /// Unix timestamp when the employee left the roster. Cleared on revival.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_at: Option<u64>,
    /// The summoner flagged this employee for the user's attention — a
    /// backstop for work that must not complete unnoticed. A flagged
    /// record wears the sidebar's unread marker once expired, stays out
    /// of the retirement sweep until unflagged, and is unaffected by
    /// whether the job produced a deliverable. The user can also set the
    /// flag manually on a finished employee.
    #[serde(default)]
    pub needs_attention: bool,
    /// The client's view stamp on the attention marker, in the
    /// `BossDeliverable::viewed_at` convention: the unread dot holds
    /// while it is missing or older than `expired_at`, and a re-expiry
    /// under a fresh timestamp re-arms it. Clearing `needs_attention`
    /// is the only way the marker leaves for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attention_viewed_at: Option<u64>,
    /// The attention item the employee raised through `reportBlocker`, or
    /// one the daemon recorded on its behalf (a restart interrupted the
    /// job). Its presence turns a finish back into a delivered report;
    /// resurrection clears it with the job that raised it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    /// Boss Chat event for the current blocker, if it was published there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocker_event_id: Option<Uuid>,
    /// A supervisor stop marked the record before it expired — wave
    /// tallies count the member as cancelled rather than finished.
    /// Re-admission clears it like `blocker`.
    #[serde(default)]
    pub cancelled: bool,
    /// The settle classification from the last expiry — the
    /// interruption's cause, resumability, and leftovers the finish
    /// surfaced. `None` while live and on records that expired before
    /// the field existed; re-admission clears it with `blocker`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expiry: Option<EmployeeExpiry>,
    /// Admission lifecycle — `queued`, `dispatching`, `working`,
    /// `finishing`, or `expired`. Records written before the queue
    /// deserialize as `working`; `expired` is derived only at the wire boundary.
    #[serde(flatten)]
    #[ts(flatten)]
    pub state: EmployeeStatus,
    /// The employee's admission ticket — present from a queued summon
    /// through dispatch, and retained afterward for accounting and
    /// re-admission. Legacy employees predate it and run uncapped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ticket: Option<SummonTicket>,
    /// When the current queued stint began — `None` once dispatched or
    /// for employees that never queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queued_at: Option<u64>,
    /// Idempotency key the summoner supplied; a retry with the same
    /// fields returns this record instead of a second employee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<Uuid>,
    /// Canonical fingerprint of the summon fields `request_id` covers —
    /// reusing the id with different fields is an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_fingerprint: Option<String>,
    /// The plan this assignment serves — a `BossPlan::id`. Set at summon
    /// or re-tagged through `control`'s `setPlan`; `None` lists the
    /// employee outside every plan group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_id: Option<Uuid>,
    /// Explicit research is read-only; legacy assignments default to implementation.
    #[serde(default)]
    pub assignment_kind: PlanAssignmentKind,
    /// Explicit assignment purpose, independent of reporting and plan access.
    /// Missing on legacy records; keep those visible in Employees until classified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub purpose: Option<EmployeePurpose>,
    /// Exact authority selected at acceptance; never upgraded by dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_binding: Option<PlanBinding>,
    /// Required-plan progression, independent of resource/outcome admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_readiness: Option<PlanReadiness>,
    /// Durable attempt-attributed notices retained across runtime replacement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan_blockers: Vec<PlanBlockerNotice>,
    /// The `PlanItem::id` inside `plan_id` the assignment serves — `None`
    /// leaves the employee unallocated at the bottom of its plan group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<Uuid>,
    /// The task this assignment serves as a assignment of, plus the completion
    /// behavior captured at summon. `None` makes the employee a
    /// standalone job — its finish follows `work_goal` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub assignment: Option<Assignment>,
}

/// An employee's membership in a [`BossOutcome`] — the assignment identity plus
/// the completion behavior fixed when the assignment started. A resume
/// is a new attempt under the same assignment; it inherits this capture
/// unchanged. Changing it means stopping and reassigning the work.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    /// The `BossOutcome::id` the assignment serves.
    pub outcome_id: Uuid,
    /// Direct Boss Chat assignments publish a result and request review by
    /// default. Internal work only requests review. Report-only work only
    /// publishes a result. The choice survives resuming the assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<AssistantDelivery>,
    /// What the boss should decide or do with the result — delivered
    /// with the finish report and kept on the durable handoff. The
    /// summon supplies it for ordinary assignments; the visible default is
    /// [`DEFAULT_AFTER_SUCCESS`]. Finishing assignments carry no intent — a
    /// `finishesOutcome` summon with `afterSuccess` fails.
    #[serde(default)]
    pub after_success: String,
    /// The task's designated finisher: a successful finish completes the
    /// task without notifying the boss, provided the completion
    /// conditions still hold at acceptance.
    #[serde(default)]
    pub finishes_outcome: bool,
    /// Sibling assignments (employee session ids, same task) whose accepted
    /// success must land before this assignment starts. Readiness is
    /// admission, not ordering: a waiting assignment holds its slot until
    /// every prerequisite succeeds. One level, so a fresh leaf cannot
    /// close a cycle — but a cancelled prerequisite leaves the wait
    /// standing until the boss replaces it with a new assignment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prerequisites: Vec<Uuid>,
}

/// The follow-up intent an ordinary assignment carries when its summon names
/// none — keeps every success actionable without inventing intent.
pub const DEFAULT_AFTER_SUCCESS: &str = "Review the result and decide the next step.";

/// Canonical employee state. The legacy `expired` flag is a wire projection.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "EmployeeLifecycleWire", into = "EmployeeLifecycleWire")]
pub struct EmployeeStatus(EmployeeLifecycle);

#[derive(Deserialize, Serialize, TS)]
struct EmployeeLifecycleWire {
    #[serde(default)]
    state: EmployeeLifecycle,
    #[serde(default)]
    expired: bool,
}

// ts-rs's derived type overrides cannot be flattened. Delegate to the wire
// shape explicitly so the compatibility fields stay on BossEmployee.
impl TS for EmployeeStatus {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;

    fn name(cfg: &ts_rs::Config) -> String {
        Self::inline(cfg)
    }

    fn inline(cfg: &ts_rs::Config) -> String {
        EmployeeLifecycleWire::inline(cfg)
    }

    fn inline_flattened(cfg: &ts_rs::Config) -> String {
        EmployeeLifecycleWire::inline_flattened(cfg)
    }

    fn visit_dependencies(visitor: &mut impl ts_rs::TypeVisitor) {
        EmployeeLifecycleWire::visit_dependencies(visitor);
    }
}

impl From<EmployeeLifecycle> for EmployeeStatus {
    fn from(state: EmployeeLifecycle) -> Self {
        Self(state)
    }
}

impl From<EmployeeLifecycleWire> for EmployeeStatus {
    fn from(wire: EmployeeLifecycleWire) -> Self {
        Self(if wire.expired {
            EmployeeLifecycle::Expired
        } else {
            wire.state
        })
    }
}

impl From<EmployeeStatus> for EmployeeLifecycleWire {
    fn from(status: EmployeeStatus) -> Self {
        Self {
            state: status.0,
            expired: status.0 == EmployeeLifecycle::Expired,
        }
    }
}

impl BossEmployee {
    pub fn has_full_access(&self) -> bool {
        self.ticket.as_ref().is_some_and(|ticket| ticket.full_access)
    }

    /// Restricted employees use Auto's verified launch path, including Assistants
    /// whose separate read-only policy is displayed as Ask.
    pub fn verified_runtime_mode(&self) -> RuntimeMode {
        if self.has_full_access() {
            RuntimeMode::FullAccess
        } else {
            RuntimeMode::Auto
        }
    }

    pub fn handle(&self) -> String {
        match self.number {
            Some(number) => format!("{}#{number}", self.identity.name),
            None => self.identity.name.clone(),
        }
    }

    /// Authoritative queue order: forced admissions, descending priority,
    /// then the durable FIFO sequence.
    pub fn admission_order(&self, other: &Self) -> std::cmp::Ordering {
        let left = self.ticket.as_ref();
        let right = other.ticket.as_ref();
        right
            .is_some_and(|ticket| ticket.force_start)
            .cmp(&left.is_some_and(|ticket| ticket.force_start))
            .then_with(|| {
                right
                    .and_then(|ticket| ticket.priority)
                    .unwrap_or(0)
                    .cmp(&left.and_then(|ticket| ticket.priority).unwrap_or(0))
            })
            .then_with(|| {
                left.map(|ticket| ticket.sequence)
                    .unwrap_or(0)
                    .cmp(&right.map(|ticket| ticket.sequence).unwrap_or(0))
            })
    }

    /// Move the employee to `lifecycle`, keeping the `expired` wire
    /// projection and its timestamp in step.
    pub fn set_lifecycle(&mut self, lifecycle: EmployeeLifecycle, now: u64) {
        self.state = lifecycle.into();
        if lifecycle != EmployeeLifecycle::Working {
            self.workspace_transition = false;
        }
        if self.expired() && self.expired_at.is_none() {
            self.expired_at = Some(now);
        }
    }

    pub fn expired(&self) -> bool {
        self.lifecycle() == EmployeeLifecycle::Expired
    }

    pub fn lifecycle(&self) -> EmployeeLifecycle {
        self.state.0
    }
}

/// A file or folder of employee output the boss published to the user's
/// sidebar. `path` is absolute on the daemon's host and points at readable
/// bytes — publish copies the source into the daemon's deliverable store,
/// so the record survives the workspace it was made in. A `reference`
/// publish skips the copy and `path` names the live source instead.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossDeliverable {
    pub id: Uuid,
    pub name: String,
    pub path: String,
    /// Where a copied deliverable was published from — the re-publish key
    /// and the provenance the sidebar shows. `None` marks a live-path
    /// reference, where `path` is itself the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_path: Option<String>,
    /// Recorded at publish time so renderers never stat the filesystem.
    pub directory: bool,
    pub created_at: u64,
    /// Re-publishing a path bumps this; the sidebar's recency window reads it.
    pub updated_at: u64,
    /// A pinned deliverable keeps its sidebar row past the recency window.
    #[serde(default)]
    pub pinned_at: Option<u64>,
    /// A swept deliverable hides behind the group's dormant fold until restored.
    #[serde(default)]
    pub dormant_at: Option<u64>,
    /// An archived deliverable leaves the sidebar entirely.
    #[serde(default)]
    pub archived_at: Option<u64>,
    /// When the user last opened the deliverable. `None` — or older than
    /// `updated_at` after a re-publish — reads as unread in the sidebar.
    #[serde(default)]
    pub viewed_at: Option<u64>,
    /// The plan whose document produced this deliverable — a planning
    /// session publishes its `plans/<name>.md` the same way, and the
    /// daemon tags the record so the deliverables listings can keep plan
    /// documents inside their planning flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_id: Option<Uuid>,
}

/// Who moved a plan or one of its work items — the audit trail's actor.
/// Employee callers never reach the bookkeeping channel, so every caller
/// resolves to the boss or the user.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanActor {
    Boss,
    User,
}

/// The durable outcome a plan sits in once the user approved it — set by
/// an explicit, audited action, never derived. `Approved` doubles as the
/// reopen target: a completed or abandoned plan returns to it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanOutcome {
    Approved,
    Completed,
    Abandoned,
}

impl PlanOutcome {
    pub fn terminal(&self) -> bool {
        !matches!(self, PlanOutcome::Approved)
    }

    pub fn label(&self) -> &'static str {
        match self {
            PlanOutcome::Approved => "approved",
            PlanOutcome::Completed => "completed",
            PlanOutcome::Abandoned => "abandoned",
        }
    }
}

/// One entry in a plan's audit trail — the outcome a transition entered,
/// when, and who moved it. A `Completed`/`Abandoned` followed by
/// `Approved` is a reopen.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanTransition {
    pub outcome: PlanOutcome,
    pub at: u64,
    pub actor: PlanActor,
}

/// The stored state of a work-breakdown item — everything except
/// in-progress, which the panel derives from linked live employees and
/// the record never carries. `toDo` is also the reopen target: a done or
/// dropped item returns to it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanItemState {
    /// Declared, no linked live work.
    #[default]
    ToDo,
    /// Checked off — a claim that the item's intent was satisfied.
    Done,
    /// Removed from the course but kept visible as struck.
    Dropped,
}

impl PlanItemState {
    pub fn label(&self) -> &'static str {
        match self {
            PlanItemState::ToDo => "to do",
            PlanItemState::Done => "done",
            PlanItemState::Dropped => "dropped",
        }
    }
}

/// An audited item state change — a check-off, a drop, or a reopen back
/// to `toDo` — with actor and time.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemTransition {
    pub state: PlanItemState,
    pub at: u64,
    pub actor: PlanActor,
}

/// One step in a plan's ordered work breakdown, declared at dispatch
/// granularity — roughly one employee-job each. `id` is the stable
/// identity summon item tags and `setPlanItemState` target; the entry's
/// position in `BossPlan::items` is the declared course, never computed.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub id: Uuid,
    pub title: String,
    #[serde(default)]
    pub state: PlanItemState,
    /// Every explicit state change in order. Adds, renames, and reorders
    /// are not lifecycle events and leave no entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<PlanItemTransition>,
}

/// An item's panel-facing state — the stored state plus `InProgress`,
/// derived from linked live employees and never persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanItemProgress {
    ToDo,
    InProgress,
    Done,
    Dropped,
}

/// One entry of an `updatePlanItems` payload — an entry naming an
/// existing item `id` renames and repositions it; an entry without one
/// creates a fresh `toDo` item.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanItemInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<Uuid>,
    pub title: String,
}

/// A planning session the boss opened with `createPlan`: the managed task
/// it drafts in and the plan document that task owns. `plan_file` is
/// relative to the Boss files root — always `plans/<name>.md`.
/// `finalized_at` freezes the document once the user approves
/// `finalizePlan`; the daemon archives the session after a grace period.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossPlan {
    /// The record's stable identity — employee `planId` links and plan
    /// references resolve to it. It survives plan-file renames and the
    /// planning session's archive; records predating the field mint one
    /// on load.
    #[serde(default = "new_plan_id")]
    pub id: Uuid,
    pub session_id: Uuid,
    pub plan_file: String,
    /// What the session is planning — the session's title carries the same
    /// text so the sidebar row reads as the idea.
    pub idea: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalized_at: Option<u64>,
    /// Approved bytes and provenance commit together in Boss state. Legacy
    /// timestamps do not populate this list; they require human reconfirmation.
    #[serde(default)]
    pub approved_revisions: Vec<ApprovedPlanRevision>,
    /// The ordered work breakdown — the plan's intended course of work,
    /// seeded from the approved design at finalization and reshaped by the
    /// boss thereafter as execution diverges. The frozen document stays
    /// the baseline; this list is the live execution map.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PlanItem>,
    /// The durable outcome — `None` on drafts and on finalized records
    /// predating the field, both of which read as open. Access through
    /// [`BossPlan::outcome`]/[`BossPlan::lifecycle`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<PlanOutcome>,
    /// The audited lifecycle trail — approval, closures, and reopens in
    /// order, each with actor and time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<PlanTransition>,
}

fn new_plan_id() -> Uuid {
    Uuid::new_v4()
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanAssignmentKind {
    #[default]
    Implementation,
    Research,
}

/// Why the assignment exists, independent of lifecycle and implementation access.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EmployeePurpose {
    /// Features, fixes, and other lasting changes.
    Building,
    /// Research, reviews, checks, monitoring, and chores.
    Helping,
}

impl EmployeePurpose {
    /// Only use this mapping when the caller explicitly supplies assignmentKind.
    pub fn from_assignment_kind(kind: PlanAssignmentKind) -> Self {
        match kind {
            PlanAssignmentKind::Implementation => Self::Building,
            PlanAssignmentKind::Research => Self::Helping,
        }
    }
}

/// The identity of the complete document shown to the human before approval.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanReview {
    pub owner_id: Uuid,
    pub plan_id: Uuid,
    /// SHA-256 of the exact UTF-8 snapshot, without normalization.
    pub content_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedPlanRevision {
    pub id: Uuid,
    pub review: PlanReview,
    pub approved_at: u64,
    pub actor: PlanActor,
    pub content: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanBinding {
    pub owner_id: Uuid,
    pub plan_id: Uuid,
    /// Only explicitly classified research may omit revision/digest.
    pub revision_id: Option<Uuid>,
    pub content_digest: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanFailureKind {
    MissingPlan,
    Conflict,
    Unapproved,
    LegacyApproval,
    ContentChanged,
    CaptureFailed,
    Integrity,
    BindingChanged,
    Item,
    Lifecycle,
    AccessDenied,
    RuntimeAuthentication,
    RuntimeUnavailable,
    DeliveryUnsupported,
    ArtifactInaccessible,
    Acknowledgement,
}

/// A daemon-owned delivery phase; it makes no native-tool restriction claim.
/// `Reviewing` and `Ready` are historical acknowledgement-contract phases kept
/// so stored records still deserialize — new deliveries only produce
/// `Preparing`, `Delivered`, or `Blocked`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlanReadinessPhase {
    /// Binding, bytes and delivery support are being checked, or the complete
    /// execution input was submitted and acceptance is not yet confirmed.
    Preparing,
    /// Historical: a review turn was waiting on employee acknowledgement.
    Reviewing,
    /// Historical: the acknowledgement contract had released the brief.
    Ready,
    /// The qualified adapter accepted the complete execution input for this
    /// attempt — the exact approved bytes plus the brief reached provider input.
    Delivered,
    /// Content, authority, capability or delivery failed or is uncertain.
    Blocked,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanReadiness {
    pub binding: PlanBinding,
    pub attempt: Uuid,
    pub runtime_generation: Uuid,
    pub phase: PlanReadinessPhase,
    /// The adapter contract accepted the complete execution input.
    pub delivered: bool,
    /// Historical acknowledgement-contract evidence; new deliveries never
    /// set it and a stray ack line has no effect.
    pub acknowledged: bool,
    pub failure: Option<PlanContractError>,
}

/// Recorded and supervisor-notified are distinct; neither means human-read.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanBlockerNotice {
    pub id: Uuid,
    pub attempt: Uuid,
    pub runtime_generation: Uuid,
    pub binding: PlanBinding,
    pub error: PlanContractError,
    pub recorded_at: u64,
    pub supervisor_notified_at: Option<u64>,
}

/// Machine-readable failure with an actionable, body-free explanation.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanContractError {
    pub kind: PlanFailureKind,
    pub detail: String,
}

impl std::fmt::Display for PlanContractError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl std::error::Error for PlanContractError {}

/// The plan's panel-facing lifecycle — `Planning` stays derived from
/// `finalized_at` (an archived draft adds the session's archive status on
/// the client); the other states are the stored outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanLifecycle {
    Planning,
    Approved,
    Completed,
    Abandoned,
}

impl BossPlan {
    /// The session-facing half of the record — everything the task list
    /// needs to badge and order a planning row without the Boss document.
    pub fn session_planning(&self) -> SessionPlanning {
        SessionPlanning {
            plan_file: self.plan_file.clone(),
            idea: self.idea.clone(),
            label: crate::protocol::WireTranslation::new("boss.planning_label", []),
            finalized_at: self.finalized_at,
        }
    }

    /// The current outcome — finalized records predating the field read
    /// as approved, the state their freeze implied.
    pub fn outcome(&self) -> PlanOutcome {
        self.outcome.unwrap_or(PlanOutcome::Approved)
    }

    /// The lifecycle a viewer renders: a draft is still in planning, an
    /// approved plan is open, and a marked plan is completed or abandoned.
    /// An archived draft keeps `Planning` here — the client's session
    /// record carries the archive flag that turns it into `archived`.
    pub fn lifecycle(&self) -> PlanLifecycle {
        match (self.finalized_at, self.outcome()) {
            (None, _) => PlanLifecycle::Planning,
            (_, PlanOutcome::Approved) => PlanLifecycle::Approved,
            (_, PlanOutcome::Completed) => PlanLifecycle::Completed,
            (_, PlanOutcome::Abandoned) => PlanLifecycle::Abandoned,
        }
    }

    /// Closed outcomes refuse new work tags until reopened — the
    /// check both the summon tag and `setPlan` apply.
    pub fn terminal(&self) -> bool {
        self.finalized_at.is_some() && self.outcome().terminal()
    }

    /// The "all work finished" hint the panel shows beside its check-off
    /// action: the plan has something to finish — at least one item or
    /// linked employee — and every item is done or dropped and every
    /// linked employee expired. Never a state change.
    pub fn all_work_finished(&self, employees: &[BossEmployee]) -> bool {
        let mut linked = employees
            .iter()
            .filter(|entry| entry.plan_id == Some(self.id));
        let any_work = !self.items.is_empty() || linked.clone().next().is_some();
        any_work
            && self
                .items
                .iter()
                .all(|item| item.state != PlanItemState::ToDo)
            && linked.all(|entry| entry.expired())
    }
}

impl PlanItem {
    /// The item's render state — stored state, or `InProgress` while at
    /// least one employee linked to it is still live.
    pub fn progress(&self, plan: &BossPlan, employees: &[BossEmployee]) -> PlanItemProgress {
        match self.state {
            PlanItemState::Done => PlanItemProgress::Done,
            PlanItemState::Dropped => PlanItemProgress::Dropped,
            PlanItemState::ToDo => {
                let live = employees.iter().any(|entry| {
                    entry.plan_id == Some(plan.id)
                        && entry.item_id == Some(self.id)
                        && !entry.expired()
                });
                if live {
                    PlanItemProgress::InProgress
                } else {
                    PlanItemProgress::ToDo
                }
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossState {
    #[serde(default)]
    pub chat_prompts: Vec<crate::boss_chat::Prompt>,
    #[serde(default)]
    pub chat_timeline: crate::boss_chat::Timeline,
    /// Persisted intake receipts. The service omits these from client snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(skip)]
    pub chat_submissions: Vec<crate::boss_chat::AcceptedSubmission>,
    #[serde(default)]
    pub chat_requests: Vec<crate::boss_chat::Request>,
    #[serde(default)]
    pub chat_events: Vec<crate::boss_chat::Event>,
    #[serde(default)]
    pub chat_appearances: Vec<crate::boss_chat::Appearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_read_position: Option<crate::boss_chat::ChatReadPosition>,
    /// Independent advisory conversation and human-approved Boss handoffs.
    #[serde(default)]
    pub counsel: crate::counsel::CounselState,
    /// Daemon-computed direct-prompt controls, refreshed with each snapshot.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub employee_prompt_controls: BTreeMap<Uuid, EmployeePromptControl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completion_reports: Vec<EmployeeCompletionReport>,
    /// Temporary user obligations and their retirement evidence, independent
    /// of provider sessions, personas, and append-only memory buckets.
    #[serde(default)]
    pub instruction_pins: Vec<crate::instruction_pins::InstructionPin>,
    /// Opt-in linear chain safety state. Older documents have no chains.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<crate::chains::EmployeeChain>,
    pub identity: BossIdentity,
    pub persona_id: Uuid,
    /// The canonical Employee default persona — the stable identity of
    /// the shipped Employee role regardless of renames; a custom persona
    /// named "Employee" is never it. `None` while the human's choice
    /// between ambiguous legacy candidates is still open — employees
    /// cannot dispatch or resume until it is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_persona_id: Option<Uuid>,
    /// The canonical identities of the shipped specialist employee
    /// roles — like `employee_persona_id`, the id names the record
    /// regardless of renames, so a custom persona sharing a role's name
    /// is never its default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub specialist_persona_ids: BTreeMap<PersonaDefaultRole, Uuid>,
    /// Revision provenance for the shipped default personas —
    /// starting/reviewed/seen revisions, recoverable text, and any open
    /// proposal.
    #[serde(default)]
    pub persona_defaults: PersonaDefaultsState,
    /// The consolidated persona-defaults upgrade notice awaiting delivery
    /// into the boss's next natural turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_default_notice: Option<PersonaDefaultNotice>,
    pub session_id: Option<Uuid>,
    pub personas: Vec<BossPersona>,
    pub employees: Vec<BossEmployee>,
    /// Retired identities remain available for revival until their name is
    /// assigned to another employee. They are not part of the visible roster.
    #[serde(default)]
    pub retired_employees: std::sync::Arc<Vec<BossEmployee>>,
    /// Documents saved before the rename record these under `bundles`.
    #[serde(default, alias = "bundles")]
    pub deliverables: Vec<BossDeliverable>,
    /// Open planning sessions and their plan documents. Records stay after
    /// finalization and archive — the freeze they carry is permanent.
    #[serde(default)]
    pub planning: Vec<BossPlan>,
    /// Daemon-owned outcomes — the durable records assignments serve,
    /// including their handoffs and finishing designations.
    #[serde(default)]
    pub outcomes: Vec<BossOutcome>,
    /// The daemon clock when the user last had the Goals page open —
    /// a goal finished since then reads as unread in the sidebar, the
    /// same contract `BossDeliverable::viewed_at` gives its row.
    #[serde(default)]
    pub goals_viewed_at: Option<u64>,
    /// The boss-set admission policy — provider+model caps and the
    /// desired host broker policy. Missing from older documents: no model
    /// caps until the boss sets rules.
    #[serde(default)]
    pub resource_policy: BossResourcePolicy,
    /// Next admission sequence number (1-based) — monotonic across
    /// restarts so a queued ticket's FIFO position survives.
    #[serde(default)]
    pub next_sequence: u64,
    /// Next dispatch-notification event id (1-based).
    #[serde(default)]
    pub next_event_id: u64,
    /// Position in the shuffled employee-name pool, retained across restarts.
    /// The pool is reshuffled when the daemon starts.
    #[serde(default)]
    pub name_cursor: u64,
    /// Durable dispatch notifications awaiting delivery to supervisors —
    /// drained by id so restart can neither drop nor duplicate one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outbox: Vec<DispatchNotification>,
    /// Wave membership and resolution — one record per `groupId` this
    /// boss's summons have used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waves: Vec<BossWave>,
    /// Durable wave-resolution notifications awaiting delivery — drained
    /// by id beside the dispatch outbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wave_outbox: Vec<WaveNotification>,
    pub revision: u64,
}

/// One work item inside a [`PlanGroup`] — its derived progress plus the
/// employees linked to it, in roster order.
pub struct PlanGroupItem<'a> {
    pub item: &'a PlanItem,
    pub progress: PlanItemProgress,
    pub employees: Vec<&'a BossEmployee>,
}

/// The Goals panel's ongoing-area group for one plan — the work
/// breakdown in declared order with each item's linked employees nested
/// beneath it, then the employees tagged to the plan but no live item.
/// Borrowed from the [`BossState`] snapshot the panel already holds.
pub struct PlanGroup<'a> {
    pub plan: &'a BossPlan,
    pub items: Vec<PlanGroupItem<'a>>,
    /// Employees tagged to the plan without a resolvable item — no tag,
    /// or a tag pointing at an item the breakdown no longer carries.
    pub unallocated: Vec<&'a BossEmployee>,
    /// The newest activity the group owns — a linked employee's summon
    /// or finish, the plan's freeze, or its latest audited transition.
    /// Groups order by it, most recent first.
    pub last_activity_at: u64,
}

/// Whether a human can address an employee, independent of Boss routing.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmployeePromptControl {
    /// A visible blocking explanation; None means direct prompts are allowed.
    pub reason: Option<String>,
    /// The latest admitted successor, when it is a useful alternative target.
    pub successor_id: Option<Uuid>,
    /// An allowed send will re-admit an expired employee.
    pub resumes: bool,
}

impl BossState {
    /// Compute from authoritative state, never from a previously projected control.
    pub fn employee_prompt_control(&self, session: Uuid) -> EmployeePromptControl {
        let employee = self
            .employees
            .iter()
            .chain(self.retired_employees.iter())
            .find(|employee| employee.session_id == session);
        let mut control = EmployeePromptControl::default();
        let Some(employee) = employee else {
            control.reason = Some("This employee is no longer available.".into());
            return control;
        };
        self.prompt_control_for(employee)
    }

    /// Project controls once per daemon snapshot; rendering only reads this map.
    pub fn refresh_employee_prompt_controls(&mut self) {
        self.employee_prompt_controls = self
            .employees
            .iter()
            .chain(self.retired_employees.iter())
            .map(|employee| (employee.session_id, self.prompt_control_for(employee)))
            .collect();
    }

    fn prompt_control_for(&self, employee: &BossEmployee) -> EmployeePromptControl {
        let session = employee.session_id;
        let mut control = EmployeePromptControl::default();
        control.resumes = employee.expired();
        if employee.lifecycle() == EmployeeLifecycle::Finishing {
            control.reason = Some(
                "This employee is finishing. Wait for it to settle before sending a message."
                    .into(),
            );
            return control;
        }
        for chain in &self.chains {
            let attempts: Vec<_> = chain.steps.iter().flat_map(|step| &step.attempts).collect();
            let Some(index) = attempts
                .iter()
                .rposition(|attempt| attempt.employee_id == Some(session))
            else {
                continue;
            };
            control.successor_id = attempts[index + 1..]
                .iter()
                .rev()
                .find_map(|attempt| attempt.employee_id);
            if control.successor_id.is_some() {
                control.reason =
                    Some("This employee has been replaced by a later chain attempt.".into());
                return control;
            }
            if employee.expired()
                && !(attempts[index].execution_released && attempts[index].workspace_released)
            {
                control.reason = Some("This employee is still releasing its execution or workspace. Wait before resuming it.".into());
                return control;
            }
            if matches!(
                chain.status,
                crate::chains::ChainStatus::Pausing | crate::chains::ChainStatus::Cancelling
            ) {
                control.reason = Some(
                    "The chain is stopping this employee. Wait before sending a message.".into(),
                );
                return control;
            }
        }
        if employee.expired()
            && self.employees.iter().any(|other| {
                other.session_id != session && other.identity.name == employee.identity.name
            })
        {
            control.reason = Some(
                "This employee's name has been reused. Message the new employee instead.".into(),
            );
        }
        if control.reason.is_none() && employee.expired() {
            if self.employee_persona_id.is_none() {
                control.reason = Some("Choose the Employee base persona in Settings → Boss → Personas before resuming this employee.".into());
            } else if employee.persona_id == self.persona_id
                || !self
                    .personas
                    .iter()
                    .any(|persona| persona.id == employee.persona_id)
            {
                control.reason = Some("This employee's assigned persona is unavailable. Choose an employee persona before resuming it.".into());
            }
        }
        control
    }

    /// Admission snapshots this value; persona edits do not reclassify assignments.
    pub fn employee_purpose(
        &self,
        explicit: Option<EmployeePurpose>,
        persona_id: Option<Uuid>,
        kind: Option<PlanAssignmentKind>,
    ) -> Option<EmployeePurpose> {
        explicit
            .or_else(|| {
                persona_id
                    .filter(|id| *id != self.persona_id)
                    .and_then(|id| self.personas.iter().find(|persona| persona.id == id))
                    .and_then(|persona| persona.default_purpose)
            })
            .or_else(|| kind.map(EmployeePurpose::from_assignment_kind))
    }

    /// The canonical persona record a default role names — the one that
    /// carries shipped-default provenance and review, regardless of its
    /// saved name.
    pub fn default_persona_id(&self, role: PersonaDefaultRole) -> Option<Uuid> {
        match role {
            PersonaDefaultRole::Boss => Some(self.persona_id),
            PersonaDefaultRole::Employee => self.employee_persona_id,
            _ => self.specialist_persona_ids.get(&role).copied(),
        }
    }

    /// The canonical role a saved persona carries, if it is one — a
    /// custom persona can share a role's name but never its identity.
    pub fn persona_default_role(&self, persona_id: Uuid) -> Option<PersonaDefaultRole> {
        if persona_id == self.persona_id {
            Some(PersonaDefaultRole::Boss)
        } else if self.employee_persona_id == Some(persona_id) {
            Some(PersonaDefaultRole::Employee)
        } else {
            self.specialist_persona_ids
                .iter()
                .find(|(_, id)| **id == persona_id)
                .map(|(role, _)| *role)
        }
    }

    /// The persona's effective instructions as ordered layers — the same
    /// sequence an assigned employee reads them in the daemon's composed
    /// persona block. Every employee role other than the canonical base
    /// inherits the Employee base first; a canonical role's saved text
    /// then splits into its shipped base and the appended customization,
    /// while a custom role's whole text is the custom layer. Empty
    /// layers drop out exactly like empty text does in the composed
    /// prompt, so an unresolved base means no inherited layer.
    pub fn persona_instruction_layers(&self, persona_id: Uuid) -> Vec<PersonaInstructionLayer> {
        let Some(persona) = self.personas.iter().find(|entry| entry.id == persona_id) else {
            return Vec::new();
        };
        let role = self.persona_default_role(persona_id);
        let mut layers = Vec::new();
        if role != Some(PersonaDefaultRole::Boss)
            && self.employee_persona_id != Some(persona_id)
            && let Some(base) = self
                .employee_persona_id
                .and_then(|id| self.personas.iter().find(|entry| entry.id == id))
                .filter(|base| !base.markdown.trim().is_empty())
        {
            layers.push(PersonaInstructionLayer::Inherited {
                persona_id: base.id,
                name: base.name.clone(),
                markdown: base.markdown.clone(),
            });
        }
        // Canonical text is append-only over a shipped base: a
        // recognized prefix splits into the shipped layer it carries and
        // the customization beneath it; anything else is all custom.
        let custom = match role.and_then(|role| {
            shipped_persona_prefix(role, &persona.markdown).map(|matched| (role, matched))
        }) {
            Some((role, (revision, customization))) => {
                let shipped = shipped_persona_revisions(role)
                    .iter()
                    .find(|entry| entry.revision == revision)
                    .map(|entry| entry.markdown)
                    .unwrap_or_else(|| shipped_persona_default(role).markdown);
                layers.push(PersonaInstructionLayer::Shipped {
                    role,
                    markdown: shipped.to_owned(),
                });
                customization
            }
            None => persona.markdown.as_str(),
        };
        if !custom.trim().is_empty() {
            layers.push(PersonaInstructionLayer::Custom {
                markdown: custom.to_owned(),
            });
        }
        layers
    }

    /// Plan groups for the Goals ongoing area: every open plan that is
    /// approved or carries at least one tagged employee — a draft plan
    /// earns its row through work alone — ordered by most recent child
    /// activity. Completed and abandoned plans list in the Finished
    /// section instead. Employees within a bucket keep roster order;
    /// the panel owns any finer sorting.
    pub fn plan_groups(&self) -> Vec<PlanGroup<'_>> {
        let mut groups = self
            .planning
            .iter()
            .filter(|plan| !plan.terminal())
            .filter_map(|plan| {
                let linked = |item: Option<Uuid>| {
                    self.employees
                        .iter()
                        .filter(|entry| entry.plan_id == Some(plan.id) && entry.item_id == item)
                        .collect::<Vec<_>>()
                };
                let tagged = self
                    .employees
                    .iter()
                    .filter(|entry| entry.plan_id == Some(plan.id))
                    .count();
                if plan.lifecycle() == PlanLifecycle::Planning && tagged == 0 {
                    return None;
                }
                let items = plan
                    .items
                    .iter()
                    .map(|item| PlanGroupItem {
                        item,
                        progress: item.progress(plan, &self.employees),
                        employees: linked(Some(item.id)),
                    })
                    .collect::<Vec<_>>();
                let unallocated = self
                    .employees
                    .iter()
                    .filter(|entry| {
                        entry.plan_id == Some(plan.id)
                            && entry
                                .item_id
                                .is_none_or(|item| plan.items.iter().all(|known| known.id != item))
                    })
                    .collect::<Vec<_>>();
                let employee_activity = self
                    .employees
                    .iter()
                    .filter(|entry| entry.plan_id == Some(plan.id))
                    .filter_map(|entry| entry.expired_at.or(entry.created_at))
                    .max()
                    .unwrap_or(0);
                let last_activity_at = employee_activity
                    .max(plan.finalized_at.unwrap_or(0))
                    .max(plan.history.last().map(|entry| entry.at).unwrap_or(0));
                Some(PlanGroup {
                    plan,
                    items,
                    unallocated,
                    last_activity_at,
                })
            })
            .collect::<Vec<_>>();
        groups.sort_by(|a, b| b.last_activity_at.cmp(&a.last_activity_at));
        groups
    }
}

/// A task's stored lifecycle — set by an explicit audited act (a
/// finishing assignment's accepted success or an owner's `setOutcomeState`),
/// never derived from assignments finishing. `Open` doubles as the reopen target.
/// `NeedsAttention` is deliberately absent: attention derives from live
/// assignment and handoff state, so it can never disagree with it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OutcomeState {
    #[default]
    Open,
    Completed,
    Cancelled,
}

impl OutcomeState {
    pub fn terminal(&self) -> bool {
        !matches!(self, OutcomeState::Open)
    }

    pub fn label(&self) -> &'static str {
        match self {
            OutcomeState::Open => "open",
            OutcomeState::Completed => "completed",
            OutcomeState::Cancelled => "cancelled",
        }
    }
}

/// One entry in a task's audit trail — the outcome a transition entered,
/// when, and who moved it. A `Completed`/`Cancelled` followed by `Open`
/// is a reopen.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeTransition {
    pub state: OutcomeState,
    pub at: u64,
    pub actor: PlanActor,
}

/// The boss's decision on a pending handoff, as `resolveHandoff` takes
/// it. `assign` references the follow-up assignment the boss already
/// summoned; `completeOutcome` accepts the assignment's result as the outcome
/// and records `evidence` — an explicit completion that notifies nobody.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HandoffDecision {
    /// Follow-up work was assigned — the new assignment's employee session id.
    Assign { assignment: Uuid },
    /// The result needed no follow-up.
    Dismiss,
    /// The result already achieved the outcome — complete the task with
    /// this evidence.
    CompleteOutcome { evidence: String },
}

/// A settled handoff — the boss's decision and when it landed.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HandoffResolution {
    pub decision: HandoffDecision,
    pub at: u64,
}

/// A successful ordinary assignment's durable claim on the boss: the result
/// plus the follow-up intent captured at assignment. It survives boss
/// session rotation — the record is daemon-owned, and a rotated session
/// sees it through `view` and the work digest. Resolution is explicit;
/// reading the delivered report alone never settles one.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeHandoff {
    pub id: Uuid,
    /// The assignment's employee session id.
    pub assignment: Uuid,
    /// The ticket generation whose success produced it — the attempt
    /// identity, so a re-driven finish cannot write a second handoff.
    #[serde(default)]
    pub attempt: u64,
    /// The follow-up intent captured at assignment — `Assignment`'s
    /// `after_success` verbatim.
    #[serde(default)]
    pub intent: String,
    pub created_at: u64,
    /// `None` while the boss's decision is still owed — a pending
    /// handoff counts as unresolved task work and blocks completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<HandoffResolution>,
}

impl OutcomeHandoff {
    pub fn pending(&self) -> bool {
        self.resolution.is_none()
    }
}

/// A finishing assignment's success that the completion conditions
/// refused — the durable issue the task's attention state reports until
/// the boss resolves it. The assignment's result is retained; the task is
/// unfinished.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CompletionConflict {
    /// The finishing assignment's employee session id.
    pub assignment: Uuid,
    /// The ticket generation whose success conflicted.
    #[serde(default)]
    pub attempt: u64,
    /// The specific outstanding items at acceptance — unfinished assignments,
    /// unresolved failures, or pending handoffs.
    pub reason: String,
    pub at: u64,
}

/// The panel-facing task status — the stored outcome plus derived
/// attention. Never persisted; it recomputes from live assignment state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomeStatus {
    Open,
    NeedsAttention,
    Completed,
    Cancelled,
}

/// The coarse verdict a settled assignment attempt carries — frozen at
/// settle time so the row still classifies after the roster record is
/// gone. The finer-grained [`ExpiryCause`] rides beside it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AssignmentVerdict {
    /// The admission ended cleanly. Records too old to carry a cause
    /// read as finished rather than as phantom failures, matching
    /// [`BossOutcome::assignment_succeeded`].
    Finished,
    /// The admission failed or interrupted — a failed turn or launch, a
    /// provider exit mid-turn, a restart, or a settle that left parked
    /// prompts or an unanswered ask. A flagged blocker lands here too:
    /// the job could not finish on its own.
    Failed,
    /// A supervisor stopped the admission.
    Cancelled,
    /// A live requeue replaced the admission before it settled — a
    /// model/provider reconfiguration relaunches the same job under a
    /// new generation rather than settling this one.
    Superseded,
    /// The attempt ended before durable history recorded it — only a
    /// reference or a generation number survived, never a result. A
    /// row reads this as "details unavailable", never as success.
    Unavailable,
}

impl AssignmentVerdict {
    /// The wire label — digests and lists render the verdict compactly.
    pub fn label(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Superseded => "superseded",
            Self::Unavailable => "unavailable",
        }
    }
}

/// How one settled assignment attempt ended — the roster record's verdict
/// frozen at expiry so the row still answers after retirement, name
/// reuse, or restart removes the employee.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentSettle {
    pub verdict: AssignmentVerdict,
    /// The settle classification the expired record carried — `None` on
    /// records that predate `expiry` and on rows recovered from a
    /// reference that proves the verdict without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cause: Option<ExpiryCause>,
    /// The employee flagged a blocker before it settled.
    #[serde(default)]
    pub blocked: bool,
    /// When the admission settled — `None` where no durable record
    /// carried the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub at: Option<u64>,
}

/// One admission's durable record on an outcome — appended when the
/// assignment links the employee to the outcome and resolved when the
/// admission settles. The outcome owns the list, so employee retirement,
/// name reuse, and daemon restart cannot drop the history, and every
/// re-admission — resume, retry, requeue — lands as a distinct row under
/// a fresh generation rather than rewriting the settled one.
///
/// `session` doubles as the conversation reference: the task transcript
/// is keyed by session id and survives the roster record under the
/// ordinary retention policy, so the row references the conversation
/// rather than copying it.
///
/// Rows written before this record existed are recovered at load where
/// durable evidence survives: a roster record fills every field, while a
/// dangling handoff, finisher, or prerequisite reference yields a sparse
/// row whose missing fields stay `None` — unavailable, never invented.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeAssignment {
    /// The assignment's employee session id — its identity and
    /// conversation reference in one.
    pub session: Uuid,
    /// The admission generation the attempt ran — 1+ for ticketed
    /// admissions; 0 where the admission predates tickets or its
    /// generation is unrecoverable.
    #[serde(default)]
    pub generation: u64,
    /// The assignee's identity frozen at admission — `None` on rows
    /// whose roster record was already gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub identity: Option<BossIdentity>,
    /// The job title captured at admission — `None` where it could not
    /// be recovered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job_title: Option<String>,
    /// Whether this was the designated finishing assignment — `None`
    /// where the completion behavior could not be recovered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finishes_outcome: Option<bool>,
    /// The follow-up intent captured at admission — `None` for
    /// finishers, which carry none, and where it is unrecoverable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_success: Option<String>,
    /// The sibling session ids this admission waited on — kept so a
    /// waiting row can still name its dependency after the
    /// prerequisite's record is gone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prerequisites: Vec<Uuid>,
    /// When the admission entered — `None` where no surviving record
    /// carried the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub assigned_at: Option<u64>,
    /// The settle verdict — `None` while the admission is still in
    /// flight; a recovered row whose outcome is lost carries
    /// [`AssignmentVerdict::Unavailable`] rather than staying open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub settled: Option<AssignmentSettle>,
}

/// A daemon-owned outcome: the durable record assignments serve. One
/// level of nesting — assignments are employees linked by
/// `Assignment::outcome_id`; at most one of them is the designated finishing
/// assignment at a time. Nothing about the record notifies the boss: a
/// finishing success updates it silently, while failures, blockers, and
/// completion conflicts surface through the assignment's ordinary report
/// path.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossOutcome {
    pub id: Uuid,
    /// What the assignments should achieve — the row's outcome text.
    pub outcome: String,
    /// What "done" means — a `finishesOutcome` summon refuses an
    /// outcome whose criteria are not explicit.
    #[serde(default)]
    pub success_criteria: String,
    /// The stored lifecycle — attention and per-assignment states stay
    /// derived. Set only through `setOutcomeState` or an accepted
    /// finishing success.
    #[serde(default)]
    pub state: OutcomeState,
    /// The designated finishing assignment's employee session id — the only
    /// assignment whose success may complete the task. A cancelled finisher
    /// clears it; an expired one's replacement overwrites it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finishing_assignment: Option<Uuid>,
    /// Every ordinary-assignment success handoff, in creation order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<OutcomeHandoff>,
    /// The unresolved closure conflict, when a closing success could not
    /// close. Cleared by an accepted close, an explicit outcome change,
    /// or a replacement closer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completion_conflict: Option<CompletionConflict>,
    /// The evidence recorded at completion — the finishing assignment's
    /// transcript index or the owner's completion note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub evidence: Option<String>,
    /// The approved plan attached to this task — a `BossPlan::id` set by
    /// `attachPlan` or a `newOutcome` summon carrying `plan`. The plan
    /// describes the approach; the task alone owns execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_id: Option<Uuid>,
    /// A tracked wait the boss recorded — a date or dependency that
    /// explains the pause. Its presence suppresses unattended reminders
    /// until it clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub waiting: Option<OutcomeWait>,
    /// Reminders for this task sleep until this timestamp — a snooze
    /// with an expiry, never an indefinite untracked promise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snoozed_until: Option<u64>,
    /// The last meaningful activity: assignment, result, or a recorded
    /// decision. The unattended grace clock starts here — merely viewing
    /// the task does not move it.
    #[serde(default)]
    pub last_activity_at: u64,
    /// When the task first entered reminder eligibility — open, idle,
    /// and with no pending handoff or issue covering it. The reminder
    /// scan maintains it: `None` whenever eligibility conditions fail,
    /// so a new eligible stretch starts a fresh grace period.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unattended_since: Option<u64>,
    /// Coordinator responsible for the original request, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reminder_coordinator: Option<Uuid>,
    /// One reminder per unattended period. A new period re-arms delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_reminder: Option<OutcomeReminder>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completed_at: Option<u64>,
    /// Audited outcome transitions — closes, cancels, and reopens in
    /// order, each with actor and time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<OutcomeTransition>,
    /// Durable assignment history — one row per admission attempt, in
    /// admission order. The outcome owns the list so the history reads
    /// the same after the employees' roster records retire or the
    /// daemon restarts; rows recovered from older data carry only what
    /// survived.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<OutcomeAssignment>,
}

/// A tracked pause on a task — why nothing is assigned right now. A
/// reminder skips a waiting task until the wait clears: a `until` wait
/// clears at its timestamp, a `dependency` wait clears when the boss
/// clears it or the named work resolves.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OutcomeWait {
    /// Waiting until a point in time — a deliberate deferral, not an
    /// unattended task.
    Until {
        at: u64,
        /// When the daemon persisted the wait — `None` on records that
        /// predate the stamp. The write site stamps it so attention
        /// evidence can order against the wait's own time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recorded_at: Option<u64>,
    },
    /// Waiting on a tracked dependency described in `note` — another
    /// task or external event the boss can point at.
    Dependency {
        note: String,
        /// When the daemon persisted the wait — `None` on records that
        /// predate the stamp.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recorded_at: Option<u64>,
    },
}

impl OutcomeWait {
    /// Whether the wait still explains the pause at `now` — an `until`
    /// wait lapses at its timestamp; a dependency holds until cleared.
    pub fn active(&self, now: u64) -> bool {
        match self {
            Self::Until { at, .. } => *at > now,
            Self::Dependency { .. } => true,
        }
    }

    /// When the daemon persisted the wait — `None` on records that
    /// predate the stamp.
    pub fn recorded_at(&self) -> Option<u64> {
        match self {
            Self::Until { recorded_at, .. } | Self::Dependency { recorded_at, .. } => *recorded_at,
        }
    }

    /// Stamp the record time — the write site overwrites any carried
    /// value so the stamp stays the persistence's own truth.
    pub fn stamp(&mut self, at: u64) {
        match self {
            Self::Until { recorded_at, .. } | Self::Dependency { recorded_at, .. } => {
                *recorded_at = Some(at)
            }
        }
    }
}

/// One delivered unattended-task reminder: which unattended period it
/// covered (`unattended_since` value at send time) and when it went out.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeReminder {
    pub unattended_since: u64,
    pub at: u64,
    /// When the scheduler flagged this period for human attention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub escalated_at: Option<u64>,
}

/// Nudge the coordinator after an hour, then flag still-unattended
/// work for the human a day later without starting another turn.
pub const OUTCOME_UNATTENDED_GRACE: u64 = 60 * 60;
pub const OUTCOME_ESCALATION_DELAY: u64 = 24 * 60 * 60;

/// The `newOutcome` summon input — the parent outcome and success criteria
/// created atomically with the assignment's first assignment.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NewOutcome {
    /// The outcome the assignments work toward — the row's title.
    pub outcome: String,
    /// What "done" means — required up front so a `finishesOutcome`
    /// assignment can be assigned into the task without a second step.
    #[serde(default)]
    pub success_criteria: String,
}

impl BossOutcome {
    /// Closed outcomes refuse new work until reopened.
    pub fn terminal(&self) -> bool {
        self.state.terminal()
    }

    /// Handoffs still owed a boss decision — they count as unresolved
    /// goal work and block closure.
    pub fn pending_handoffs(&self) -> impl Iterator<Item = &OutcomeHandoff> {
        self.handoffs.iter().filter(|handoff| handoff.pending())
    }

    /// The assignment's outcome for completion purposes: an accepted success is
    /// an expired record with a clean finish and no flagged blocker;
    /// cancelled assignments count for nothing.
    pub fn assignment_succeeded(employee: &BossEmployee) -> bool {
        employee.expired()
            && !employee.cancelled
            && employee.blocker.is_none()
            && employee
                .expiry
                .as_ref()
                .map(|expiry| expiry.cause == ExpiryCause::Finished)
                // Records predating `expiry` carry no settle — an expired
                // row reads as finished rather than as a phantom failure.
                .unwrap_or(true)
    }

    /// An unresolved failure or intervention blocker on this assignment —
    /// the task's needs-attention source besides a completion conflict.
    /// A cancelled assignment's issue is resolved by the cancel itself; a
    /// retried or resumed one returns to active work when re-admission
    /// clears its expiry and blocker.
    pub fn assignment_unresolved(employee: &BossEmployee) -> bool {
        if employee.cancelled {
            return false;
        }
        employee.blocker.is_some()
            || (employee.expired()
                && employee
                    .expiry
                    .as_ref()
                    .is_some_and(|expiry| expiry.cause.reports()))
    }

    /// Whether an unresolved failure, intervention blocker, or closure
    /// conflict exists — the derived half of [`OutcomeStatus`]. Pending
    /// handoffs are "awaiting follow-up" — Open, not attention.
    pub fn needs_attention(&self, employees: &[BossEmployee]) -> bool {
        self.completion_conflict.is_some()
            || employees.iter().any(|employee| {
                employee
                    .assignment
                    .as_ref()
                    .is_some_and(|assignment| assignment.outcome_id == self.id)
                    && Self::assignment_unresolved(employee)
            })
    }

    /// The renderable status — stored outcome, or attention over open.
    pub fn status(&self, employees: &[BossEmployee]) -> OutcomeStatus {
        match self.state {
            OutcomeState::Completed => OutcomeStatus::Completed,
            OutcomeState::Cancelled => OutcomeStatus::Cancelled,
            OutcomeState::Open if self.needs_attention(employees) => OutcomeStatus::NeedsAttention,
            OutcomeState::Open => OutcomeStatus::Open,
        }
    }

    /// Whether the recorded wait or snooze still suppresses reminders at
    /// `now` — an expired `until` wait or elapsed snooze stops shielding
    /// the task so a forgotten deferral cannot hide it forever.
    pub fn wait_shields(&self, now: u64) -> bool {
        if self.snoozed_until.is_some_and(|until| until > now) {
            return true;
        }
        self.waiting
            .as_ref()
            .is_some_and(|wait| wait.active(now))
    }

    /// Whether the recorded wait currently answers attention evidence
    /// whose newest stamp is `evidence_at` — the panel's "the wait is
    /// the newer truth" reading. Only a still-active wait supersedes: an
    /// elapsed `until` defer explains nothing, and a reminder snooze is
    /// not an acknowledgment. Waits persisted before `recorded_at`
    /// existed carry no stamp and stay the current truth over every
    /// record — the same reading the reminder scan has always given
    /// them; evidence without a stamp predates the stamp fields, so a
    /// stamped wait is always newer. Evidence stamped after the wait —
    /// a failure or stall the boss could not have seen — still
    /// surfaces.
    pub fn wait_supersedes(&self, now: u64, evidence_at: Option<u64>) -> bool {
        let Some(wait) = self.waiting.as_ref().filter(|wait| wait.active(now)) else {
            return false;
        };
        wait.recorded_at()
            .is_none_or(|recorded| evidence_at.is_none_or(|at| at <= recorded))
    }

    /// The outcome's attention flag and the newest stamp among its
    /// evidence — an open completion conflict, an unresolved roster
    /// record assigned to the outcome, a settled history row whose
    /// roster record is gone so a failure cannot lose attention when
    /// the employee retires, and a paused chain's unhandled exception —
    /// stalled work the owner still owes an answer, matching the
    /// reminder scan's reading. `roster` is the full employee roster —
    /// live and retired records; the method keeps the rows this outcome
    /// owns. Pending handoffs are owed decisions, not attention. The
    /// stamp is `None` when every piece predates the stamp fields —
    /// always older than any wait stamped since — which is what
    /// [`Self::wait_supersedes`] orders a recorded wait against.
    pub fn attention_evidence<'a>(
        &self,
        roster: impl IntoIterator<Item = &'a BossEmployee>,
        chains: &[crate::chains::EmployeeChain],
    ) -> (bool, Option<u64>) {
        let members: Vec<&BossEmployee> = roster
            .into_iter()
            .filter(|employee| {
                employee
                    .assignment
                    .as_ref()
                    .is_some_and(|assignment| assignment.outcome_id == self.id)
            })
            .collect();
        let mut attention = false;
        let mut attention_at: Option<u64> = None;
        let mut flag = |at: Option<u64>| {
            attention = true;
            if let Some(at) = at {
                attention_at = Some(attention_at.map_or(at, |newest| newest.max(at)));
            }
        };
        if let Some(at) = self.unattended_attention_at() {
            flag(Some(at));
        }
        if let Some(conflict) = &self.completion_conflict {
            flag(Some(conflict.at));
        }
        for member in &members {
            if Self::assignment_unresolved(*member) {
                flag(member.expired_at);
            }
        }
        // A session's latest recorded attempt still failed or blocked
        // while its roster record is gone — the durable row is all that
        // remembers the failure. A rostered member defers to the
        // record's own verdict: a resume reopens its row, so a settled
        // failure here is one nothing answered.
        let mut latest = BTreeMap::new();
        for row in &self.assignments {
            latest.insert(row.session, row);
        }
        for row in latest.values() {
            if row.settled.as_ref().is_some_and(|settle| {
                matches!(settle.verdict, AssignmentVerdict::Failed) || settle.blocked
            }) && !members
                .iter()
                .any(|member| member.session_id == row.session)
            {
                flag(row.settled.as_ref().and_then(|settle| settle.at));
            }
        }
        // A paused chain carrying an unhandled exception is stalled work
        // awaiting a decision — the reminder scan surfaces it the same
        // way.
        for chain in chains {
            if chain.request.outcome_id == self.id
                && chain.status == crate::chains::ChainStatus::Paused
                && let Some(chain_attention) = &chain.attention
                && chain_attention.handled_at.is_none()
            {
                flag(chain_attention.raised_at);
            }
        }
        (attention, attention_at)
    }

    /// A assignment this task's reminders treat as live work — not expired
    /// and not cancelled. Queued, dispatching, and working all count:
    /// capacity waiting is already-visible Waiting work.
    fn live_assignment(employee: &BossEmployee) -> bool {
        !employee.expired() && !employee.cancelled
    }

    /// Whether the task currently qualifies for an unattended reminder:
    /// open, no live assignment, no pending handoff, no intervention issue —
    /// and not shielded by a recorded wait or snooze. A task covered by
    /// its own pending delivery is never "missing coordination."
    ///
    /// A chain bound to the outcome counts as live work for every status
    /// that still owns its step — Waiting through CheckingHandoff are
    /// dispatching or executing, Pausing and Cancelling hold the outcome
    /// while they settle — so a long-running step stays covered between
    /// lifecycle events. A Paused chain shields only when the pause itself
    /// was the decision: an owner hold carries no unhandled exception, so
    /// it reads like a recorded wait. A pause the daemon raised on a failed
    /// gate or seal keeps its `ChainAttention` unread — that is genuine
    /// stalled work awaiting a decision, and the reminder still surfaces
    /// it. Terminal chains no longer own anything.
    pub fn reminder_eligible(
        &self,
        employees: &[BossEmployee],
        chains: &[crate::chains::EmployeeChain],
        now: u64,
    ) -> bool {
        !self.terminal()
            && !self.wait_shields(now)
            && self.completion_conflict.is_none()
            && self.pending_handoffs().next().is_none()
            && !chains.iter().any(|chain| {
                chain.request.outcome_id == self.id
                    && match chain.status {
                        crate::chains::ChainStatus::Completed
                        | crate::chains::ChainStatus::Cancelled => false,
                        crate::chains::ChainStatus::Paused => chain
                            .attention
                            .as_ref()
                            .is_none_or(|attention| attention.handled_at.is_some()),
                        _ => true,
                    }
            })
            && !employees.iter().any(|employee| {
                employee
                    .assignment
                    .as_ref()
                    .is_some_and(|assignment| assignment.outcome_id == self.id)
                    && (Self::live_assignment(employee) || Self::assignment_unresolved(employee))
            })
    }

    /// When the current unattended stretch became reminder-eligible —
    /// the grace clock's start. `unattended_since` marks entry into
    /// eligibility; `last_activity_at` marks the last meaningful event,
    /// and the reminder waits past both.
    fn grace_started(&self) -> Option<u64> {
        self.unattended_since
            .map(|since| since.max(self.last_activity_at))
    }

    pub fn reminder_due(&self, now: u64) -> bool {
        self.grace_started()
            .is_some_and(|start| now.saturating_sub(start) >= OUTCOME_UNATTENDED_GRACE)
            && self
                .last_reminder
                .as_ref()
                .is_none_or(|reminder| Some(reminder.unattended_since) != self.unattended_since)
    }

    pub fn unattended_attention_at(&self) -> Option<u64> {
        let reminder = self.last_reminder.as_ref()?;
        (self.unattended_since == Some(reminder.unattended_since) && !self.terminal())
            .then_some(reminder.escalated_at)
            .flatten()
    }

    /// The specific items standing between the outcome and accepting
    /// `closer`'s success — unfinished non-cancelled assignments, unresolved
    /// failures, and pending handoffs, named for the conflict report or
    /// a waiting closer's detail. Closure also re-checks these, so a
    /// state that could not dispatch never settles as completed.
    pub fn completion_outstanding(
        &self,
        employees: &[BossEmployee],
        retired: &[BossEmployee],
        closer: Uuid,
    ) -> Vec<String> {
        let mut outstanding = Vec::new();
        for employee in employees.iter().chain(retired.iter()) {
            let belongs = employee
                .assignment
                .as_ref()
                .is_some_and(|assignment| assignment.outcome_id == self.id);
            if !belongs || employee.session_id == closer || employee.cancelled {
                continue;
            }
            if !employee.expired() {
                outstanding.push(format!(
                    "assignment \"{}\" ({}) is still working",
                    employee.job_title, employee.identity.name
                ));
            } else if !Self::assignment_succeeded(employee) {
                outstanding.push(format!(
                    "assignment \"{}\" ({}) has an unresolved failure or blocker",
                    employee.job_title, employee.identity.name
                ));
            }
        }
        let pending = self.pending_handoffs().count();
        if pending > 0 {
            outstanding.push(format!(
                "{pending} handoff{} await{} a decision",
                if pending == 1 { "" } else { "s" },
                if pending == 1 { "s" } else { "" }
            ));
        }
        outstanding
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossFile {
    pub path: String,
    pub directory: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AssistantDelivery {
    /// Assistant answers the originating question.
    Answer,
    /// The result is for the coordinator alone.
    Internal,
    /// Actor publishes a result without requesting follow-up.
    ReportOnly,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossResetPreview {
    pub revision: u64,
    pub default_personas: usize,
    pub custom_personas: usize,
    pub pins: Vec<BossResetPinScope>,
    pub memories: usize,
    pub memory_version: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossResetPinScope {
    pub project_id: Option<Uuid>,
    pub active: usize,
    pub pending: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BossOperation {
    PreviewResetData,
    ResetData {
        personas: bool,
        instructions: bool,
        memories: bool,
        reviewed: BossResetPreview,
    },
    /// Fetch the latest page, or extend a cached suffix backward one page.
    GetChatPage { cursor: Option<crate::boss_chat::ChatCursor> },
    GetChatChanges { cursor: crate::boss_chat::ChatCursor },
    SubmitChatPrompt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        configuration: Option<crate::PromptConfiguration>,
        prompt: crate::boss_chat::Prompt,
        presentation: Option<crate::protocol::PromptPresentation>,
        attachments: Vec<crate::model::MessageAttachment>,
    },
    /// Associate the active coordinator request with a registered project root.
    SetChatRequestProject { project_path: String },
    QaReport {
        project_id: Uuid,
        reviewer_id: Uuid,
        action: crate::qa_reports::QaReportAction,
    },
    StopChatRequest {
        request_id: Uuid,
        expected_version: u64,
    },
    RouteChatPrompt {
        prompt: crate::boss_chat::Prompt,
    },
    ChatViewport {
        viewport: Option<crate::boss_chat::ChatViewport>,
    },
    /// Duo has its own global conversation; delegation still belongs to Boss.
    Duo {
        action: crate::duo::DuoOperation,
    },
    ResourceStatus,
    ClearResourceLock {
        reservation_id: Uuid,
    },
    Counsel {
        action: crate::counsel::CounselOperation,
    },
    InstructionPin {
        action: crate::instruction_pins::InstructionPinOperation,
    },
    /// Phase 1 stores safety contracts; provider dispatch remains disabled.
    Chain {
        action: crate::chains::ChainOperation,
    },
    View,
    /// A single authorized employee, optionally with a bounded runtime snapshot.
    InspectEmployee {
        selector: String,
        #[serde(default)]
        runtime: bool,
    },
    /// Inspect settled employees for changes still awaiting handoff.
    TaskHandoffs,
    /// A compact text summary of employee state, without session transcripts.
    Roster,
    /// A bounded digest of the user's projects, tasks, and automations —
    /// the same snapshot the context router attaches to boss prompts.
    Context,
    /// Read-only registered-project discovery: the canonical catalog and
    /// single-selector resolution chain steps consume. Boss principals
    /// and the human only — employees have no catalog-discovery
    /// authority, matching `Context`.
    Projects {
        action: crate::projects::ProjectOperation,
    },
    /// Clear the visible conversation while preserving active requests. Human-only.
    Clear,
    Open {
        provider: ProviderKind,
        model: Option<String>,
        mode: RuntimeMode,
    },
    /// Open a dedicated planning session on an idea. The session is a
    /// managed boss principal — the boss identity agents it — seeded with
    /// `prompt` (the user request that prompted planning) plus a canned
    /// opener. `plan_file` names the plan document under `plans/` in the
    /// Boss files root; `title` is the idea the sidebar row displays.
    /// Boss-only; the user never creates one directly. Omitted
    /// provider/model/effort fields take the daemon's planning default
    /// (codex `gpt-6.1-sol` at medium effort) rather than inheriting the
    /// boss chat's own pick.
    CreatePlan {
        title: String,
        plan_file: String,
        prompt: String,
        #[serde(default)]
        provider: Option<ProviderKind>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        reasoning_effort: Option<String>,
    },
    /// Open a web page in the boss chat's right panel. Boss principals only.
    Browse {
        url: String,
        #[serde(default)]
        title: Option<String>,
    },
    /// Ask the connected desktop app to create a pinned, standalone terminal.
    /// Terminals belong to the app rather than the daemon; the daemon emits
    /// this intent on the principal's session stream to the client that
    /// prompted the turn — broadcasting to every client when no prompting
    /// client is recorded. Boss principals and the human may create
    /// terminals, employees may not.
    Terminal {
        title: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        command: Option<String>,
    },
    /// Human-only approval of the exact reviewed text. `reviewed` must
    /// match a preview; missing identity or changed bytes leave it unapproved.
    /// Legacy timestamps require explicit human reconfirmation as a new
    /// revision, preserving history and work state. Initial approval hands
    /// the design to the boss; the session archives after its grace period. `items`
    /// seeds the work breakdown from the approved document's course of
    /// work — what the user signed off on is what the list starts as;
    /// omit it to leave an already-declared breakdown unchanged.
    FinalizePlan {
        #[serde(default)]
        plan_file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        items: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reviewed: Option<PlanReview>,
    },
    /// Shared plan preview; carries the exact identity the human approves.
    PreviewPlan {
        plan: String,
    },
    /// Manage the user's daemon-owned scheduled automations. Boss-only.
    Automation {
        action: AutomationOperation,
    },
    Summon {
        /// The employee role layered on the canonical Employee base — a
        /// shipped specialist or a custom persona. `None` assigns the
        /// base alone; passing the canonical Employee persona is the same
        /// default-only assignment, and the canonical Boss persona is
        /// rejected.
        #[serde(default)]
        persona_id: Option<Uuid>,
        #[serde(alias = "name")]
        job_title: String,
        prompt: String,
        project: String,
        #[serde(default)]
        provider: Option<ProviderKind>,
        #[serde(default)]
        model: Option<String>,
        /// Optional effort pin for the employee's session, validated
        /// against the resolved model's catalog — an unsupported id fails
        /// the summon rather than silently applying another effort.
        #[serde(default)]
        reasoning_effort: Option<String>,
        /// Omit to inherit the supervisor’s tier when compatible, or use "default" to override it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        service_tier: Option<String>,
        /// Where the employee's checkout runs; `None` uses the project
        /// itself, `worktree` forks a daemon-managed Git worktree, and
        /// `adopt` hands it a finished employee's worktree. `existing`
        /// borrows a linked checkout for an Assistant.
        #[serde(default)]
        workspace: Option<AgentWorkspace>,
        /// The ref a worktree summon starts from; required when
        /// `workspace` is `worktree`, ignored otherwise — an `adopt`
        /// summon keeps whatever the worktree already contains.
        #[serde(default)]
        base_branch: Option<String>,
        /// The daemon-managed worktree a `workspace: "adopt"` summon
        /// takes over: a registered worktree of the project repo whose
        /// owning ticket is finished. With `existing`, an absolute path
        /// to a linked checkout of the selected repository.
        #[serde(
            default,
            alias = "existingWorktree",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        #[ts(type = "string")]
        adopt_worktree: Option<PathBuf>,
        /// Per-field grant overrides persisted on the employee record;
        /// `None` inherits the persona's permissions unchanged.
        #[serde(default)]
        permissions: Option<PermissionOverrides>,
        /// Grant this employee Boss-level operation authority for the
        /// life of this admission — Boss-authorized operations accept its
        /// credential while human-only actions still refuse it. Only the
        /// boss or a human may set it: it is fixed at summon, cannot be
        /// added through `setPermissions` or inherited from a persona,
        /// and does not survive re-admission.
        #[serde(default)]
        boss_authority: bool,
        /// New submissions must specify `assistant` or `actor`.
        work_goal: EmployeeGoal,
        /// Icon for this employee — overrides the persona's icon for this
        /// summon only. `None` inherits the persona default; when neither
        /// names one the client derives the icon from the job title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        icon: Option<crate::custom_commands::CustomCommandIcon>,
        /// Host resources the assignment reserves for its lifetime — the
        /// employee's own `resource run` calls borrow subsets of the
        /// granted set rather than re-queuing. Empty means the job claims
        /// no host resources. A set larger than total host capacity fails
        /// the summon at submission.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        resources: Option<crate::resources::ResourceSet>,
        /// Authorize this summon to spend burst slots above the model
        /// rule's `liveLimit` — it still cannot pass `hardCap`. Without
        /// it the ticket waits at `liveLimit`.
        #[serde(default)]
        allow_burst: bool,
        /// Group the summons into a wave: every ticket admitted under
        /// the same id is a member, and the daemon reports once to the
        /// supervisor when all members reach a terminal state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        group_id: Option<String>,
        /// Scheduling hint seam — stored on the admission record; the
        /// strict-FIFO scheduler does not reorder on it yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        priority: Option<i64>,
        /// Link the assignment to a daemon-owned [`BossOutcome`] as one of
        /// its assignments — an unknown or closed task fails the summon.
        /// Ordinary assignment finishes leave a durable handoff on the task;
        /// `finishes_outcome` and `after_success` fix the completion
        /// behavior. Mutually exclusive with `new_outcome`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        outcome_id: Option<Uuid>,
        /// Create the parent task in the same admission — the outcome
        /// and success criteria the first assignment serves. The creation
        /// is atomic with this assignment: a failed summon leaves no
        /// orphan task behind. Mutually exclusive with `outcome_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        new_outcome: Option<NewOutcome>,
        /// What the boss should decide or do with this assignment's result —
        /// captured now, delivered with the finish report, and kept on
        /// the durable handoff. Ordinary assignments only: a `finishes_outcome`
        /// summon carrying intent is rejected, and an omitted intent
        /// stores [`DEFAULT_AFTER_SUCCESS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        after_success: Option<String>,
        /// Designate this assignment the task's finisher — on success it
        /// completes the task without notifying the boss instead of
        /// leaving a handoff. Requires `outcome_id` or `new_outcome`, explicit
        /// success criteria on the task, and no other live finisher.
        #[serde(default)]
        finishes_outcome: bool,
        /// Sibling assignments (employee session ids on the same task) whose
        /// accepted success must land before this assignment dispatches.
        /// A fresh `new_outcome` has no siblings to name — combine it with
        /// an existing `outcome_id` only.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prerequisites: Vec<Uuid>,
        /// Explicit governing plan (id, planning session, or normalized path).
        /// Otherwise inherit the outcome's attached plan; conflicts reject.
        /// Implementation requires an exact approved revision; draft tags
        /// authorize only explicitly classified research.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        plan: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        assignment_kind: Option<PlanAssignmentKind>,
        /// Explicit purpose overrides the selected persona default, then assignmentKind,
        /// without changing access. Admission rejects unresolved purpose;
        /// legacy payloads still decode and legacy request retries remain valid.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        purpose: Option<EmployeePurpose>,
        /// The `PlanItem::id` inside the selected explicit/inherited plan —
        /// an unknown or already done/dropped item
        /// fails the summon. Omitted lists the employee under the plan's
        /// unallocated work.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        item: Option<Uuid>,
        /// Idempotency key: a retry that lost its response returns the
        /// original employee rather than a duplicate. Reusing the id with
        /// different summon fields is an error.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        request_id: Option<Uuid>,
        /// Flag the employee for the user's attention at completion —
        /// its sidebar entry wears the unread marker once expired and is
        /// exempt from the roster-retirement sweep until unflagged. The
        /// flag is a summon property, not a deliverable check: it applies
        /// whether or not the job published anything.
        #[serde(default)]
        needs_attention: bool,
        /// Assistants accept `answer` (default) or `internal`. Direct Boss
        /// Chat Actors accept `internal` or `reportOnly`. Omit for both
        /// publication and a private review of ordinary assignments.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        delivery: Option<AssistantDelivery>,
    },
    /// Replace the boss-set admission policy atomically. `expectedRevision`
    /// must match the current `resource_policy.revision`. Boss/human only —
    /// employees cannot raise caps. Lowering a cap never kills running
    /// work; it blocks new admissions until usage drains.
    SetResourcePolicy {
        expected_revision: u64,
        model_limits: Vec<ModelLimit>,
        /// Optional host section — updates the resource broker's policy
        /// file under its authority lock in the same accepted update.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        host: Option<crate::resources::ResourcePolicy>,
    },
    /// Reshape a plan's ordered work breakdown in one call: an entry
    /// naming an existing item `id` renames and repositions it, an entry
    /// without one appends a new `toDo` item, and an item the list omits
    /// is marked `dropped` — the declared list is the whole course, and
    /// omissions drop (audited, struck, reopenable) rather than delete.
    /// Usable before approval — a planning session declares its course
    /// early — and after; a closed plan refuses until reopened.
    /// Boss/human only.
    UpdatePlanItems {
        /// The `BossPlan::id`, its planning-session id, or its
        /// `plans/<file>.md` path.
        plan: String,
        items: Vec<PlanItemInput>,
    },
    /// Bookkeep one work item: mark it `done` or `dropped`, or return it
    /// to `toDo` on reopen. `inProgress` is derived and never set.
    /// Boss/human only.
    SetPlanItemState {
        plan: String,
        /// The `PlanItem::id` to update.
        item: Uuid,
        state: PlanItemState,
    },
    /// Set a finalized plan's outcome: `completed` or `abandoned` closes
    /// it, `approved` reopens a closed plan. Every transition lands on the
    /// record's audit trail with the caller's actor and time. A draft has
    /// no outcome to set. Boss/human only.
    SetPlanOutcome {
        plan: String,
        outcome: PlanOutcome,
    },
    /// Create a daemon-owned outcome assignments can be assigned to via
    /// summon's `outcomeId`. The outcome opens with no assignments — it
    /// completes only through an accepted finishing assignment or an
    /// explicit `setOutcomeState`, never from an empty or finished
    /// assignment list. Boss/human only.
    CreateOutcome {
        /// The outcome the assignments work toward — the row's title.
        outcome: String,
        /// What "done" means — a `finishesOutcome` summon refuses the task
        /// while this is empty.
        #[serde(default)]
        success_criteria: String,
    },
    /// Move an outcome between `open`, `completed`, and `cancelled`:
    /// `completed` requires `evidence` and no pending handoffs,
    /// `cancelled` abandons the outcome and stops its live assignments,
    /// and `open` reopens a closed outcome — a cancelled outcome's late
    /// results cannot revive it. Every transition lands on the audit
    /// trail and notifies nobody. Boss/human only.
    SetOutcomeState {
        /// The `BossOutcome::id`.
        outcome: Uuid,
        state: OutcomeState,
        /// Required for `completed` — the recorded result evidence;
        /// optional for `cancelled` and `open` as the reason note.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        evidence: Option<String>,
    },
    /// Resolve one pending handoff on an outcome — the boss's explicit
    /// decision on the assignment's result. `completeOutcome` completes
    /// the outcome silently with the given evidence; the other pending
    /// handoffs, if any, still block it. Boss/human only.
    ResolveHandoff {
        /// The `BossOutcome::id`.
        outcome: Uuid,
        /// The `OutcomeHandoff::id` to settle.
        handoff: Uuid,
        decision: HandoffDecision,
    },
    /// Record a tracked wait or snooze on an outcome — how the boss
    /// explains a deliberate pause so unattended reminders leave it
    /// alone. A `null` clears the field. Boss/human only.
    SetOutcomeWaiting {
        /// The `BossOutcome::id`.
        outcome: Uuid,
        /// `until` waits suppress reminders until the timestamp; a
        /// `dependency` wait suppresses them until cleared.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        waiting: Option<OutcomeWait>,
        /// Sleep reminders until this timestamp — `null` clears.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        snoozed_until: Option<u64>,
    },
    /// Attach an approved plan to an outcome — the approach record the
    /// assignments execute against. Attaching supersedes any previous
    /// attachment; it never changes outcome state or starts work.
    /// Boss/human only.
    AttachPlan {
        /// The `BossOutcome::id`.
        outcome: Uuid,
        /// The `BossPlan::id`, its planning-session id, or its
        /// `plans/<file>.md` path to attach.
        plan: String,
    },
    /// Toggle `merge submit` landings for a registered project — off by
    /// default, so the boss opts a project in before its employees can
    /// submit. `project` is a registered project's name, id, or root path.
    /// Boss/human only.
    SetProjectSubmissions {
        project: String,
        enabled: bool,
    },
    /// Retarget a registered project's QA branch — the branch `merge
    /// submit` landings rebase onto and the review train reads. `branch`
    /// must be a usable branch name; omit it or pass null to clear the
    /// override and re-inherit the daemon-global `qa_branch` setting.
    /// `project` is a registered project's name, id, or root path.
    /// Boss/human only.
    SetProjectQaBranch {
        project: String,
        #[serde(default)]
        branch: Option<String>,
    },
    Control {
        session_id: Uuid,
        action: EmployeeControl,
    },
    /// Revive an expired employee in place — re-admit its ticket through
    /// the ordinary queue with a synthesized "verify and continue" prompt
    /// so the transcript, workspace, and provider cursor all survive.
    /// Same caller gate as `control`: the human, the boss, or the
    /// employee's supervisor. A record that is not expired refuses.
    Resume {
        session_id: Uuid,
    },
    /// Revalidate the same required-plan binding in a fresh runtime attempt.
    RetryPlanReview {
        session_id: Uuid,
    },
    /// An employee flags that its job needs supervisor attention — a
    /// blocker, a decision, or a failure. The report interrupts the
    /// supervisor's running turn when the runtime can take it and stays on
    /// the record so the finish delivers a full report instead of expiring
    /// silently. Employee-only.
    ReportBlocker {
        message: String,
    },
    Transcript {
        session_id: Uuid,
        #[serde(default)]
        turn: Option<usize>,
    },
    /// The read-only work-history lookup behind the Employees → History
    /// search: retained task, employee, Boss-chat and planning records,
    /// archives included. Human and boss principal only — scoped agents
    /// use `agentHistorySearch`, which confines the corpus to their
    /// credential's reach. Fields mirror
    /// [`crate::Command::AgentHistorySearch`]: `query` is free text split
    /// into terms over message text and record titles, `project` names a
    /// registered project, `person` an employee or Boss identity name,
    /// `after`/`before` bound the matched messages' recorded dates,
    /// `kind` a [`crate::model::HistorySourceKind`], and `limit`/`offset`
    /// page the per-source hits. Opening a hit never resumes, revives, or
    /// unarchives the record.
    HistorySearch {
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<crate::model::HistorySourceKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        #[serde(default)]
        offset: usize,
    },
    Rename {
        name: String,
    },
    /// Rename an employee's identity. The boss itself uses `Rename`.
    RenameEmployee {
        session_id: Uuid,
        name: String,
    },
    /// Re-roll a managed identity's avatar seed so it draws a new face.
    /// `None` — or the boss's own session id — targets the boss.
    RegenerateAvatar {
        session_id: Option<Uuid>,
    },
    /// Change the avatar generator without re-rolling seeds. The style is
    /// global — it applies to the boss and every employee at once, so
    /// `session_id` is retained for compatibility and ignored. Human-only.
    SetAvatarStyle {
        session_id: Option<Uuid>,
        avatar_style: AvatarStyle,
    },
    UpsertPersona {
        persona: BossPersonaUpsert,
    },
    /// Delete an unreferenced custom persona. Shipped defaults and records
    /// referenced by current or retired employees are protected.
    DeletePersona {
        persona_id: Uuid,
    },
    /// Inspect, reset, or review the shipped Boss/Employee default
    /// instructions — `action` picks the step. Read actions are
    /// boss/human; `keep` and `adopt` are human-only since customized
    /// instructions change only on human approval.
    PersonaDefault {
        action: PersonaDefaultAction,
    },
    SetEmployeeIcon {
        session_id: Uuid,
        #[serde(default)]
        icon: Option<crate::custom_commands::CustomCommandIcon>,
    },
    ListFiles {
        path: String,
    },
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
        content: String,
    },
    CreateFolder {
        path: String,
    },
    /// Voice an utterance through every connected client's speech pipeline.
    /// `parts` are the spoken fragments in order: one element speaks a
    /// whole message, while several chain into a sentence — splitting on
    /// reusable boundaries (proper nouns, stock phrases) lets clients reuse
    /// previously synthesized clips instead of generating fresh audio.
    Speak {
        parts: Vec<String>,
    },
    /// Publish a file or folder to the user's sidebar. `path` is absolute on
    /// this daemon's host; `name` defaults to the path's file name. The
    /// daemon copies the target into its deliverable store so the sidebar
    /// entry survives the workspace it came from — `reference: true` opts
    /// out and keeps a live filesystem path, for artifacts too large to copy
    /// or meant to stay current.
    PublishDeliverable {
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        reference: bool,
    },
    DismissDeliverable {
        id: Uuid,
    },
    /// Direct deterministic access to the Boss's file-canonical memory store.
    Memory {
        operation: MemoryOperation,
    },
    /// Pin or unpin a deliverable's sidebar row; pinned deliverables lead the group
    /// and never age out of it.
    PinDeliverable {
        id: Uuid,
        pinned: bool,
    },
    /// Sweep a deliverable behind the group's dormant fold, or restore it to the
    /// live list.
    SweepDeliverable {
        id: Uuid,
        dormant: bool,
    },
    /// Archive or unarchive a deliverable — archived deliverables leave the sidebar
    /// but keep their record.
    ArchiveDeliverable {
        id: Uuid,
        archived: bool,
    },
    /// Run a Rhai script inside the daemon with the other boss operations
    /// bound as native functions — one call batches operations and chains
    /// their results. Variables persist in the boss session's eval scope
    /// between calls. Boss-only.
    Eval {
        script: String,
    },
    /// Stamp the deliverable viewed at the daemon's clock — opening its page or
    /// preview retires the sidebar's unread marker.
    MarkDeliverableViewed {
        id: Uuid,
    },
    /// Stamp the Goals page viewed at the daemon's clock — goal finishes
    /// older than the stamp stop counting toward the sidebar's unread dot.
    MarkGoalsViewed,
    /// Stamp a flagged employee viewed at the daemon's clock — opening its
    /// session retires the sidebar's unread dot while `needs_attention`
    /// stays set, so a later re-expiry re-arms the marker.
    MarkEmployeeViewed {
        session_id: Uuid,
    },
    /// Set or clear an employee's user-attention flag directly — the
    /// sidebar's manual mark-unread path for a finished employee whose
    /// summon did not flag it. Setting the flag re-arms the unread
    /// marker; clearing it releases the retirement exemption.
    SetEmployeeAttention {
        session_id: Uuid,
        needs_attention: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AutomationOperation {
    List,
    Create { input: AutomationInput },
    Update { input: AutomationInput },
    Delete { automation_id: Uuid },
    Pause { automation_id: Uuid },
    Resume { automation_id: Uuid },
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MemoryOperation {
    ListBuckets,
    CreateBucket {
        name: String,
        #[serde(default)]
        purpose: String,
    },
    /// `bucket` is an explicit bucket id; `project` names a registered
    /// project or an absolute project root and resolves to that project's
    /// shared bucket. When both are absent, an employee caller's assigned
    /// project bucket is used. `bucket` and `project` are mutually
    /// exclusive.
    Overview {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    Record {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        kind: MemoryNoteKind,
        text: String,
        retry_key: String,
    },
    /// Save the caller's exact, unexpired proposal after reconsidering it.
    /// The proposal fixes the bucket and contents; neither can be overridden.
    Confirm {
        proposal_id: Uuid,
    },
    SubmitSummary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        start: u64,
        end: u64,
        text: String,
    },
    Scan {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        query: String,
    },
    ZoomBucket {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        start: u64,
        end: u64,
    },
    /// Remove one recorded note from its bucket — the transcript memory
    /// card's undo. The note's sequence slot is preserved so summary
    /// ranges keep resolving; the record stops appearing in overview,
    /// scan, zoom, and the feed. `session` optionally names the transcript
    /// holding the note's memory card, so the daemon can settle that
    /// marker to its removed state; callers without a transcript context
    /// omit it.
    Retract {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        note_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<Uuid>,
    },
    /// Every original note across the caller's visible buckets, newest
    /// first, decorated with its bucket label and resolved project
    /// association — the unified Memory Records feed. Read-only: it
    /// materializes nothing beyond the caller's own project bucket, which
    /// every memory operation already does.
    Feed,
    /// Inspect or append old memory files into an explicit named bucket.
    /// `source` is `boss` or an absolute project root. This operation is
    /// Boss-only; dry runs return every candidate without changing storage.
    MigrateLegacy {
        bucket: String,
        source: String,
        #[serde(default = "default_true")]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MemoryNoteKind {
    Fact,
    Observation,
    Question,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryMigrationCandidate {
    pub source: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryMigrationReport {
    pub bucket: String,
    pub source: String,
    pub dry_run: bool,
    pub candidates: Vec<MemoryMigrationCandidate>,
    pub imported: usize,
}

fn default_true() -> bool {
    true
}

/// An employee conversation with outstanding changes or an inaccessible checkout.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BossTaskHandoff {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub job_title: String,
    pub outcome: Option<String>,
    pub stopped_at: u64,
    pub workspace_unavailable: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BossResult {
    ResetDataPreview {
        preview: BossResetPreview,
    },
    /// Metadata is current. On a delta, chat records are upserts and each
    /// appearance has an insertion index in the resulting reader window.
    ChatPage {
        state: BossState,
        cursor: crate::boss_chat::ChatCursor,
        reset: bool,
        positions: Vec<usize>,
        /// Current coordinator messages, replaced wholesale on every page.
        /// These never contribute to the durable cursor or insertion indices.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<crate::boss_chat::Event>>")]
        live: Vec<crate::boss_chat::Event>,
    },
    ChatRouting { routing: crate::boss_chat::Routing },
    QaReportCaptureTarget {
        process_groups: Vec<i32>,
    },
    QaReports { reports: Vec<crate::qa_reports::QaReport> },
    DuoDelegated {
        request_id: Uuid,
        boss_session_id: Uuid,
    },
    Resources {
        status: crate::resources::ResourceStatus,
    },
    Counsel {
        state: crate::counsel::CounselState,
    },
    InstructionPins {
        pins: Vec<crate::instruction_pins::InstructionPin>,
    },
    /// Recoverable approval/binding rejection; does not authorize execution.
    PlanRejected {
        error: PlanContractError,
    },
    PlanPreview {
        reviewed: PlanReview,
        content: String,
    },
    State {
        state: BossState,
    },
    TaskHandoffs {
        rows: Vec<BossTaskHandoff>,
    },
    EmployeeInspection {
        employee: Box<BossEmployee>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        runtime: Option<Box<EmployeeRuntimeSnapshot>>,
    },
    Roster {
        roster: String,
    },
    Context {
        context: String,
    },
    /// The canonical registered-project catalog — `projects list`.
    Projects {
        projects: Vec<crate::projects::CanonicalProject>,
    },
    /// The one canonical record a selector resolved — `projects resolve`.
    Project {
        project: crate::projects::CanonicalProject,
    },
    /// Recoverable selection rejection — a stable machine-readable code,
    /// the submitted selector, and bounded candidates; does not select.
    ProjectRejected {
        error: crate::projects::ProjectSelectionError,
    },
    Automations {
        state: crate::automations::AutomationsState,
    },
    Files {
        files: Vec<BossFile>,
    },
    File {
        path: String,
        content: String,
    },
    Saved,
    /// An accepted publish — the stored record plus the `deliverable:<id>`
    /// artifact reference chain results and handoffs resolve. Re-publishing
    /// a source refreshes the same record, so the id stays stable.
    DeliverablePublished {
        deliverable: BossDeliverable,
        /// The `deliverable:<id>` reference form chain artifacts accept.
        reference: String,
    },
    Session {
        session: Box<AgentSession>,
        project: Box<Project>,
    },
    /// The client should reveal the URL in the given managed boss session.
    Browse {
        session_id: Uuid,
        url: String,
        title: Option<String>,
    },
    /// A plan document froze on user approval: its path beneath `memory/`
    /// in the Boss files root and the freeze stamp. The owning session
    /// archives once the grace period elapses.
    PlanFinalized {
        session_id: Uuid,
        plan_file: String,
        finalized_at: u64,
    },
    /// The daemon accepted a terminal intent and emitted it to the app.
    TerminalRequested {
        title: String,
        cwd: String,
    },
    /// `Summoned` always means accepted — a `queued` state is a ticket
    /// that starts when capacity frees, never an error. `state` and
    /// `admission` default for results read by older clients.
    Summoned {
        session_id: Uuid,
        #[serde(default)]
        state: EmployeeLifecycle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        admission: Option<SummonAdmission>,
    },
    /// The accepted resource policy — both effective policies after the
    /// atomic replace.
    ResourcePolicySet {
        policy: BossResourcePolicy,
    },
    Transcript {
        transcript: crate::model::AgentSessionTranscript,
    },
    /// The hits and coverage a `historySearch` operation resolved — the
    /// same shape `agentHistorySearch` returns, scoped to the boss's
    /// reach rather than the caller's grants.
    HistorySearch {
        result: crate::model::AgentHistorySearchResult,
    },
    /// The shipped-default inspection report — one record per canonical
    /// role with full texts, revision labels, provenance, and diffs.
    PersonaDefaults {
        defaults: Vec<PersonaDefaultInfo>,
    },
    /// The `speak` request was broadcast to this many client connections.
    /// Each receiving client decides whether its voice settings voice it —
    /// zero means no client could possibly have heard it.
    Speak {
        delivered: usize,
    },
    /// A finished `eval` script's return value plus the text its
    /// `print`/`debug` calls emitted (bounded). `value` is `null` when the
    /// script returns `()`.
    Eval {
        value: serde_json::Value,
        output: String,
    },
    Memory {
        #[serde(default)]
        buckets: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overview: Option<serde_json::Value>,
        #[serde(default)]
        notes: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compression: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recorded: Option<serde_json::Value>,
        /// A temporary proposal and its reconsideration instructions. No
        /// note or transcript memory card exists until confirmation succeeds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proposal: Option<serde_json::Value>,
        /// The `Retract` operation's removed note — `None` for every other
        /// memory operation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retracted: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket: Option<String>,
        /// The resolved bucket's display name — `Some` whenever `bucket`
        /// names a known bucket. Transcript memory cards freeze it so the
        /// row still labels correctly after a rename.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bucket_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        migration: Option<MemoryMigrationReport>,
        /// The `Feed` operation's page — `{"records": [...]}` of decorated
        /// notes. `None` for every other memory operation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feed: Option<serde_json::Value>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EmployeeControl {
    SetAccess {
        mode: crate::model::RuntimeMode,
    },
    /// Classify or reclassify an assignment without restarting it or changing
    /// its completion behavior, plan authority, grants, or retention.
    SetPurpose {
        purpose: EmployeePurpose,
    },
    Prompt {
        prompt: String,
        /// How the prompt reaches a working employee: `interrupt`
        /// (default) steers into an open turn and parks behind one when
        /// there is none, `queue` always waits for the current work to
        /// settle, and `steer` requires a live turn. A queued or
        /// dispatching employee takes the prompt into its launch
        /// envelope either way — there is no turn to interrupt yet.
        #[serde(default)]
        #[ts(optional)]
        delivery: Option<crate::protocol::AgentPromptDelivery>,
        /// Short public summary of a consequential decision resolving the current Actor blocker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        decision_summary: Option<String>,
    },
    Steer {
        prompt: String,
        /// Retitles the job when the steer redirects the assignment —
        /// bookkeeping on the roster record only: it queues no prompt,
        /// wakes nothing, and writes no transcript entry. Omitted leaves
        /// the title unchanged.
        #[serde(default)]
        #[ts(optional)]
        job_title: Option<String>,
        /// Short public summary of a consequential decision resolving the current Actor blocker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        decision_summary: Option<String>,
    },
    /// Apply a catalog-listed provider/model selection as one atomic
    /// reconfigure: a turn in flight is interrupted — recorded as an
    /// intentional stop, not a failure — the new selection applies, and
    /// the employee resumes its assignment on it. A provider+model change
    /// re-enters admission against the new pool; a same-model change keeps
    /// the runtime and continues in place. Queued tickets reticket in
    /// place. An omitted `reasoning_effort` resolves inside the target
    /// model's ladder — a rung packed into the model id first, then the
    /// catalog default — never the stale effort a resumed provider thread
    /// would keep.
    SetModel {
        provider: crate::model::ProviderKind,
        model: String,
        #[serde(default)]
        reasoning_effort: Option<String>,
    },
    /// Replace individual grants on the employee's record — memory and
    /// delegation changes take effect immediately, while MCP server and
    /// Computer Use grants apply to the employee's next launch. An
    /// employee supervisor cannot raise a grant past its own.
    SetPermissions {
        permissions: PermissionOverrides,
    },
    /// Move the employee to a different workspace as one action: its
    /// current turn is interrupted, the session rebinds — `worktree` forks
    /// a fresh daemon-managed worktree off `base_branch`, `local` returns
    /// it to the project's primary checkout — and the same transcript
    /// resumes there. A failure anywhere leaves the employee running in
    /// its old workspace. `adopt` is not a move target — adopting another
    /// employee's worktree happens at summon.
    SetWorkspace {
        workspace: AgentWorkspace,
        /// The ref the new worktree detaches at; required when `workspace`
        /// is `worktree`, ignored for `local`.
        #[serde(default)]
        base_branch: Option<String>,
    },
    /// Replace the host-resource set the assignment holds. A queued
    /// ticket is rewritten in place and re-enters admission immediately —
    /// it may now wait on the declared set. A working employee is never
    /// stopped: the daemon retries admission for the new set under a
    /// parked reservation id and swaps it in atomically once granted,
    /// releasing the old claims — until then the employee keeps running
    /// on its current set. Setting the currently held set cancels a
    /// parked update.
    SetResources {
        resources: crate::resources::ResourceSet,
    },
    /// Retag work at explicit intake. Live bindings retain their accepted
    /// revision and reject a different governing plan. Both fields are tri-state: an absent field keeps the
    /// current link, `null` clears it, and a value re-tags. Re-tagging
    /// the plan without restating `item` drops the employee to the plan's
    /// unallocated list; an `item` set resolves against the employee's
    /// effective plan and validates like the summon tag.
    SetPlan {
        #[serde(
            default,
            deserialize_with = "double_option::deserialize",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        plan: Option<Option<String>>,
        #[serde(
            default,
            deserialize_with = "double_option::deserialize",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        item: Option<Option<Uuid>>,
    },
    /// Replace the employee's custom role — the deliberate fix when its
    /// assigned persona became unavailable. The canonical Employee base
    /// always stays composed underneath; `None` drops to the base alone.
    /// The Boss persona is rejected, and instruction text refreshes on
    /// the next turn while recorded grants, pins, and icon stay as they
    /// were assigned.
    SetPersona {
        #[serde(default)]
        persona_id: Option<Uuid>,
    },
    /// Force a queued employee's admission now: the ticket takes the
    /// queue head and claims burst slots up to the model's hard cap —
    /// never past it — and parked resource waiters lose their wait-order
    /// protection while held reservations and physical capacity still
    /// bind. Idempotent and state-resolving: on an employee already past
    /// the queue the op is a no-op that reports the settled lifecycle.
    StartNow,
    ApproveLocalWrites {
        project: String,
    },
    Stop,
}

#[cfg(test)]
mod tests {
    use super::EmployeeControl;
    use uuid::Uuid;

    #[test]
    fn old_identity_keeps_moods_and_removed_styles_map_to_gaze() {
        let identity: super::BossIdentity = serde_json::from_value(serde_json::json!({
            "id": Uuid::nil(), "name": "Boss", "avatarSeed": "existing"
        }))
        .unwrap();
        assert_eq!(identity.avatar_style, super::AvatarStyle::DiceBear);
        let mut value = serde_json::to_value(identity).unwrap();
        value["avatarStyle"] = serde_json::json!("blobby");
        let identity: super::BossIdentity = serde_json::from_value(value).unwrap();
        assert_eq!(identity.avatar_style, super::AvatarStyle::Gaze);
        for removed_style in ["blobby", "dylan", "funEmoji"] {
            let mut value = serde_json::to_value(&identity).unwrap();
            value["avatarStyle"] = serde_json::json!(removed_style);
            let restored: super::BossIdentity = serde_json::from_value(value).unwrap();
            assert_eq!(restored.avatar_style, super::AvatarStyle::Gaze);
        }
        assert_eq!(super::AvatarStyle::default(), super::AvatarStyle::Gaze);
    }

    #[test]
    fn set_model_control_decodes_provider_model_and_effort() {
        let action: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setModel",
            "provider": "codex",
            "model": "gpt-5.5",
            "reasoningEffort": "high"
        }))
        .unwrap();
        assert!(matches!(
            action,
            EmployeeControl::SetModel { provider, model, reasoning_effort }
                if provider == crate::model::ProviderKind::Codex
                    && model == "gpt-5.5"
                    && reasoning_effort.as_deref() == Some("high")
        ));
    }

    #[test]
    fn set_model_control_tolerates_a_stale_interrupt_field() {
        // Clients pinned to the older wire shape send `interrupt` — the
        // flag is gone, and serde ignores it rather than rejecting.
        let action: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setModel",
            "provider": "codex",
            "model": "gpt-5.5",
            "interrupt": true
        }))
        .unwrap();
        assert!(matches!(
            action,
            EmployeeControl::SetModel { model, .. } if model == "gpt-5.5"
        ));
    }

    #[test]
    fn set_workspace_control_decodes_workspace_and_base_branch() {
        let action: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setWorkspace",
            "workspace": "worktree",
            "baseBranch": "dev"
        }))
        .unwrap();
        assert!(matches!(
            action,
            EmployeeControl::SetWorkspace { workspace, base_branch }
                if workspace == crate::AgentWorkspace::Worktree
                    && base_branch.as_deref() == Some("dev")
        ));
        let local: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setWorkspace",
            "workspace": "local"
        }))
        .unwrap();
        assert!(matches!(
            local,
            EmployeeControl::SetWorkspace { workspace, base_branch }
                if workspace == crate::AgentWorkspace::Local && base_branch.is_none()
        ));
    }

    #[test]
    fn set_resources_control_decodes_a_host_set() {
        let action: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setResources",
            "resources": {"exclusive": ["ios:ABC"], "resident_devices": 1, "native_builds": 1}
        }))
        .unwrap();
        assert!(matches!(
            action,
            EmployeeControl::SetResources { resources }
                if resources.native_builds == 1
                    && resources.resident_devices == 1
                    && resources.exclusive == ["ios:ABC".to_owned()]
        ));
        let empty: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setResources",
            "resources": {}
        }))
        .unwrap();
        assert!(matches!(
            empty,
            EmployeeControl::SetResources { resources }
                if resources == crate::resources::ResourceSet::default()
        ));
    }

    #[test]
    fn summon_and_set_permissions_decode_grant_overrides() {
        let summon: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "summon", "workGoal": "actor",
            "personaId": "00000000-0000-0000-0000-000000000001",
            "jobTitle": "Verifier",
            "prompt": "Check the build",
            "project": "/project",
            "reasoningEffort": "high",
            "permissions": {"bucketIds": ["work"], "computerUse": true},
            "bossAuthority": true
        }))
        .unwrap();
        assert!(matches!(
            summon,
            super::BossOperation::Summon { permissions: Some(overrides), reasoning_effort, work_goal, boss_authority, .. }
                if overrides.bucket_ids.as_deref() == Some(&["work".to_string()][..])
                    && overrides.computer_use == Some(true)
                    && overrides.integration_ids.is_none()
                    && reasoning_effort.as_deref() == Some("high")
                    && boss_authority
                    && work_goal == super::EmployeeGoal::Actor
        ));
        let action: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setPermissions",
            "permissions": {"integrationIds": []}
        }))
        .unwrap();
        assert!(matches!(
            action,
            EmployeeControl::SetPermissions { permissions }
                if permissions.integration_ids == Some(Vec::new())
                    && permissions.summon_employees.is_none()
        ));
        // Boss authority is summon-only — the per-field grant override
        // surface rejects it outright rather than ignoring it.
        assert!(
            serde_json::from_value::<super::PermissionOverrides>(serde_json::json!({
                "bossAuthority": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<super::BossOperation>(serde_json::json!({
                "type": "summon", "workGoal": "actor",
                "jobTitle": "T",
                "prompt": "P",
                "project": "/project",
                "bossAuthority": "yes"
            }))
            .is_err()
        );
    }

    #[test]
    fn plan_operations_and_results_decode_camel_case_wire_payloads() {
        let create: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "createPlan",
            "title": "Auth migration",
            "planFile": "auth.md",
            "prompt": "Plan the auth migration",
            "reasoningEffort": "medium"
        }))
        .unwrap();
        assert!(matches!(
            create,
            super::BossOperation::CreatePlan {
                title, plan_file, prompt, provider, model, reasoning_effort
            }
                if title == "Auth migration" && plan_file == "auth.md"
                    && prompt == "Plan the auth migration"
                    && provider.is_none() && model.is_none()
                    && reasoning_effort.as_deref() == Some("medium")
        ));
        let terminal: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "terminal",
            "title": "Dev server",
            "cwd": "/work/app",
            "command": "bun run dev"
        }))
        .unwrap();
        assert!(matches!(
            terminal,
            super::BossOperation::Terminal { title, cwd, command }
                if title == "Dev server" && cwd == "/work/app" && command.as_deref() == Some("bun run dev")
        ));
        // A planning session finalizes its own plan by omitting the file.
        let finalize: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "finalizePlan"
        }))
        .unwrap();
        assert!(matches!(
            finalize,
            super::BossOperation::FinalizePlan {
                reviewed: None,
                plan_file: None,
                items: None
            }
        ));
        let seeded: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "finalizePlan",
            "planFile": "plans/auth.md",
            "items": ["Probe", "Verify"]
        }))
        .unwrap();
        assert!(matches!(
            seeded,
            super::BossOperation::FinalizePlan {
                reviewed: None,
                plan_file: Some(file),
                items: Some(items)
            } if file == "plans/auth.md" && items == ["Probe", "Verify"]
        ));
        let result: super::BossResult = serde_json::from_value(serde_json::json!({
            "type": "planFinalized",
            "sessionId": "00000000-0000-0000-0000-000000000001",
            "planFile": "plans/auth.md",
            "finalizedAt": 1_700_000_000
        }))
        .unwrap();
        assert!(matches!(
            result,
            super::BossResult::PlanFinalized { plan_file, finalized_at, .. }
                if plan_file == "plans/auth.md" && finalized_at == 1_700_000_000
        ));
    }

    #[test]
    fn browse_operation_and_result_decode_camel_case_wire_payloads() {
        let operation: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "browse",
            "url": "https://example.com/docs",
            "title": "Documentation"
        }))
        .unwrap();
        assert!(matches!(
            operation,
            super::BossOperation::Browse { url, title: Some(title) }
                if url == "https://example.com/docs" && title == "Documentation"
        ));
        let result: super::BossResult = serde_json::from_value(serde_json::json!({
            "type": "browse",
            "sessionId": "00000000-0000-0000-0000-000000000001",
            "url": "https://example.com/docs",
            "title": null
        }))
        .unwrap();
        assert!(
            matches!(result, super::BossResult::Browse { url, title: None, .. } if url == "https://example.com/docs")
        );
    }

    #[test]
    fn work_breakdown_operations_decode_camel_case_payloads() {
        let items: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "updatePlanItems",
            "plan": "plans/auth.md",
            "items": [{"title": "Probe"}, {"id": "00000000-0000-0000-0000-000000000002", "title": "Verify"}]
        }))
        .unwrap();
        assert!(matches!(
            items,
            super::BossOperation::UpdatePlanItems { plan, items }
                if plan == "plans/auth.md"
                    && items.len() == 2
                    && items[0].id.is_none()
                    && items[1].id == Some(Uuid::from_u128(2))
        ));
    }

    #[test]
    fn plan_tag_and_retag_operations_decode_camel_case_payloads() {
        let summon: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "summon", "workGoal": "actor",
            "personaId": "00000000-0000-0000-0000-000000000001",
            "jobTitle": "Worker",
            "prompt": "Do work",
            "project": "/tmp",
            "plan": "plans/auth.md",
            "item": "00000000-0000-0000-0000-000000000002"
        }))
        .unwrap();
        assert!(matches!(
            summon,
            super::BossOperation::Summon { plan, item, .. }
                if plan.as_deref() == Some("plans/auth.md")
                    && item == Some(Uuid::from_u128(2))
        ));
        // Absent keeps the link, null clears it, a value re-tags.
        let retag: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setPlan",
            "plan": "plans/auth.md",
            "item": "00000000-0000-0000-0000-000000000002"
        }))
        .unwrap();
        assert!(matches!(
            retag,
            EmployeeControl::SetPlan { plan, item }
                if plan == Some(Some("plans/auth.md".to_owned()))
                    && item == Some(Some(Uuid::from_u128(2)))
        ));
        let clear: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setPlan",
            "plan": null,
            "item": null
        }))
        .unwrap();
        assert!(matches!(
            clear,
            EmployeeControl::SetPlan { plan, item }
                if plan == Some(None) && item == Some(None)
        ));
        let keep: EmployeeControl = serde_json::from_value(serde_json::json!({
            "type": "setPlan"
        }))
        .unwrap();
        assert!(matches!(
            keep,
            EmployeeControl::SetPlan { plan, item }
                if plan.is_none() && item.is_none()
        ));
    }

    #[test]
    fn plan_lifecycle_operations_decode_camel_case_payloads() {
        let item_state: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "setPlanItemState",
            "plan": "plans/auth.md",
            "item": "00000000-0000-0000-0000-000000000002",
            "state": "dropped"
        }))
        .unwrap();
        assert!(matches!(
            item_state,
            super::BossOperation::SetPlanItemState { state, .. }
                if state == super::PlanItemState::Dropped
        ));
        let outcome: super::BossOperation = serde_json::from_value(serde_json::json!({
            "type": "setPlanOutcome",
            "plan": "plans/auth.md",
            "outcome": "completed"
        }))
        .unwrap();
        assert!(matches!(
            outcome,
            super::BossOperation::SetPlanOutcome { outcome, .. }
                if outcome == super::PlanOutcome::Completed
        ));
    }

    #[test]
    fn a_plan_record_predating_the_work_fields_still_decodes() {
        let plan: super::BossPlan = serde_json::from_value(serde_json::json!({
            "sessionId": "00000000-0000-0000-0000-000000000001",
            "planFile": "plans/auth.md",
            "idea": "Auth",
            "finalizedAt": 1_700_000_000
        }))
        .unwrap();
        assert!(!plan.id.is_nil());
        assert!(plan.items.is_empty());
        assert_eq!(plan.outcome(), super::PlanOutcome::Approved);
        assert_eq!(plan.lifecycle(), super::PlanLifecycle::Approved);
        assert!(plan.history.is_empty());
        let draft: super::BossPlan = serde_json::from_value(serde_json::json!({
            "sessionId": "00000000-0000-0000-0000-000000000001",
            "planFile": "plans/draft.md",
            "idea": "Draft"
        }))
        .unwrap();
        assert_eq!(draft.lifecycle(), super::PlanLifecycle::Planning);
    }

    #[test]
    fn boss_operations_reject_unknown_fields() {
        let error = serde_json::from_value::<super::BossOperation>(serde_json::json!({
            "type": "summon", "workGoal": "actor",
            "personaId": "00000000-0000-0000-0000-000000000001",
            "jobTitle": "Worker",
            "prompt": "Do work",
            "project": "/tmp",
            "misspelled": true
        }))
        .unwrap_err();
        assert!(error.to_string().contains("unknown field"));
    }

    #[test]
    fn a_boss_state_saved_before_planning_decodes_with_an_empty_registry() {
        let state: super::BossState = serde_json::from_value(serde_json::json!({
            "identity": {
                "id": "00000000-0000-0000-0000-000000000001",
                "name": "Boss",
                "avatarSeed": "seed"
            },
            "personaId": "00000000-0000-0000-0000-000000000002",
            "sessionId": null,
            "personas": [],
            "employees": [],
            "deliverables": [],
            "revision": 0
        }))
        .unwrap();
        assert!(state.planning.is_empty());
    }
}

#[cfg(test)]
mod employee_lifecycle_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_employee_lifecycles_normalize_at_the_wire_boundary() {
        let typescript = BossEmployee::export_to_string(&ts_rs::Config::new()).unwrap();
        assert!(typescript.contains("state: EmployeeLifecycle"));
        assert!(typescript.contains("expired: boolean"));
        for (state, expired, expected) in [
            (None, false, EmployeeLifecycle::Working),
            (None, true, EmployeeLifecycle::Expired),
            (Some("working"), true, EmployeeLifecycle::Expired),
            (Some("expired"), false, EmployeeLifecycle::Expired),
            (Some("queued"), false, EmployeeLifecycle::Queued),
            (Some("dispatching"), false, EmployeeLifecycle::Dispatching),
            (Some("finishing"), false, EmployeeLifecycle::Finishing),
        ] {
            let mut wire = json!({
                "sessionId": Uuid::new_v4(),
                "supervisorId": Uuid::new_v4(),
                "identity": { "id": Uuid::new_v4(), "name": "Employee", "avatarSeed": "seed" },
                "personaId": Uuid::new_v4(),
                "permissions": PersonaPermissions::default(),
                "expired": expired
            });
            if let Some(state) = state {
                wire["state"] = json!(state);
            }
            let mut employee: BossEmployee = serde_json::from_value(wire).unwrap();
            assert_eq!(employee.lifecycle(), expected);
            assert_eq!(employee.expired(), expected == EmployeeLifecycle::Expired);
            let stored = serde_json::to_value(&employee).unwrap();
            assert_eq!(stored["state"], serde_json::to_value(expected).unwrap());
            assert_eq!(stored["expired"], expected == EmployeeLifecycle::Expired);
            // Resuming changes the canonical state; the compatibility flag
            // follows without a second mutable field to synchronize.
            employee.set_lifecycle(EmployeeLifecycle::Queued, 100);
            let stored = serde_json::to_value(&employee).unwrap();
            assert_eq!(stored["state"], "queued");
            assert_eq!(stored["expired"], false);
            let resumed: BossEmployee = serde_json::from_value(stored).unwrap();
            assert_eq!(resumed.lifecycle(), EmployeeLifecycle::Queued);
            assert!(!resumed.expired());
        }
    }
}

#[cfg(test)]
mod outcome_wait_tests {
    use super::*;

    fn outcome(waiting: Option<OutcomeWait>) -> BossOutcome {
        BossOutcome {
            id: Uuid::new_v4(),
            outcome: "Ship it".into(),
            success_criteria: String::new(),
            state: OutcomeState::Open,
            finishing_assignment: None,
            handoffs: Vec::new(),
            completion_conflict: None,
            evidence: None,
            plan_id: None,
            waiting,
            snoozed_until: None,
            last_activity_at: 0,
            unattended_since: None,
            reminder_coordinator: None,
            last_reminder: None,
            created_at: 0,
            completed_at: None,
            history: Vec::new(),
            assignments: Vec::new(),
        }
    }

    /// The recorded wait's own stamp orders it against attention
    /// evidence: only a still-active wait supersedes, evidence stamped
    /// after it still surfaces, and records predating the stamp fields
    /// keep the reminder scan's long-standing reading — an unstamped
    /// wait is the current truth, and undated evidence is always the
    /// older of the pair.
    #[test]
    fn wait_supersedes_only_evidence_it_postdates() {
        let now = 1_000;
        let stamped = outcome(Some(OutcomeWait::Dependency {
            note: "waiting on the human".into(),
            recorded_at: Some(20),
        }));
        assert!(stamped.wait_supersedes(now, Some(10)));
        assert!(stamped.wait_supersedes(now, Some(20)));
        assert!(!stamped.wait_supersedes(now, Some(30)));
        // Undated evidence predates the stamp fields — always older.
        assert!(stamped.wait_supersedes(now, None));

        // An unstamped wait is the current truth over every record.
        let legacy = outcome(Some(OutcomeWait::Dependency {
            note: "waiting on the human".into(),
            recorded_at: None,
        }));
        assert!(legacy.wait_supersedes(now, Some(30)));

        // An elapsed defer supersedes nothing, and a snooze is no
        // acknowledgment at all.
        let elapsed = outcome(Some(OutcomeWait::Until {
            at: now - 1,
            recorded_at: Some(40),
        }));
        assert!(!elapsed.wait_supersedes(now, Some(10)));
        let mut snoozed = outcome(None);
        snoozed.snoozed_until = Some(now + 600);
        assert!(!snoozed.wait_supersedes(now, Some(10)));
        assert!(!outcome(None).wait_supersedes(now, Some(10)));

        // Waits persisted before `recordedAt` existed still decode, and
        // the write stamps the record's own time.
        let decoded: OutcomeWait = serde_json::from_value(serde_json::json!({
            "type": "dependency",
            "note": "waiting on the human"
        }))
        .unwrap();
        assert_eq!(decoded.recorded_at(), None);
        let mut stamped_wait = decoded;
        stamped_wait.stamp(50);
        assert_eq!(stamped_wait.recorded_at(), Some(50));
    }
}
