//! The Boss context router: a compact brief and a fuller work digest.
//! Every outbound Boss prompt carries current work, pending decisions, and
//! project counts so essential continuity is never gated. Jev still
//! decides per user prompt whether the full digest rides along; a gate miss
//! only withholds bulk detail, and the boss can pull it on demand through
//! the `context` operation.
//!
//! Jev judges whether the digest is worth attaching. A missing, malformed,
//! or failed evaluation leaves the default standing: no digest attachment.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use waku_protocol::automations::AutomationsState;
use waku_protocol::boss::BossState;
use waku_protocol::eval::{EvalAnswer, EvalQuestion, Evaluation};
use waku_protocol::model::{
    AgentSession, Project, SessionStatus, SessionWorkspace, truncate_chars, unix_time,
};

/// The decision-log feature tag every router call records under.
pub const FEATURE: &str = "boss-context-router";

/// The attach Noul must reach this probability before the digest steers in.
/// Misses are recoverable — the boss can call the `context` operation
/// itself — so the bar sits at the middle of the scale, not below it.
const ATTACH_THRESHOLD: f64 = 0.5;

/// Session lines a single project section may carry before folding.
const SESSIONS_PER_PROJECT: usize = 10;
/// Total digest budget — large enough to cover a busy project catalog,
/// small enough to attach to a prompt without crowding it.
const DIGEST_CAP: usize = 12_000;
const BRIEF_CAP: usize = 6_000;
/// Header budget — the always-on block stays near 200 tokens. Over-cap
/// projects fold into a count rather than dropping silently.
const HEADER_CAP: usize = 1_000;
const TITLE_CAP: usize = 80;
const EMPLOYEES_LISTED: usize = 8;
/// The user prompt's budget inside eval `state`.
const PROMPT_CAP: usize = 4_000;

/// The work snapshot: an always-on header and brief, plus an optional digest.
pub struct WorkContext {
    /// Compact per-project active/waiting counts — attaches to every boss prompt,
    /// never gated.
    pub header: String,
    /// Current work and pending decisions, always available to the Boss.
    pub brief: String,
    /// The full digest Jev gates per prompt.
    pub digest: String,
}

/// Render a cheap employee overview from the persisted boss and task
/// snapshots used by `view()`. This deliberately reads no transcript data.
pub fn employee_roster(
    boss: &BossState,
    sessions: &[AgentSession],
    projects: &[Project],
) -> String {
    let now = unix_time();
    let mut rows = boss
        .employees
        .iter()
        .map(|employee| {
            let session = sessions
                .iter()
                .find(|session| session.id == employee.session_id);
            let status = if employee.expired() {
                "expired"
            } else if employee.blocker.is_some() {
                "blocked"
            } else {
                match session.map(|session| session.status) {
                    Some(SessionStatus::Connecting | SessionStatus::Working) => "working",
                    Some(SessionStatus::Waiting | SessionStatus::Background) => "finishing",
                    Some(SessionStatus::Failed) => "blocked",
                    _ => "idle",
                }
            };
            let queued = session.is_some_and(|session| !session.queued_messages.is_empty());
            let rank = if status == "working" {
                0
            } else if queued {
                1
            } else if status == "expired" {
                3
            } else {
                2
            };
            let project = session
                .and_then(|session| {
                    projects
                        .iter()
                        .find(|project| project.id == session.project_id)
                })
                .map(|project| project.name.as_str())
                .unwrap_or("unknown project");
            let branch = session.and_then(|session| match &session.workspace {
                SessionWorkspace::Worktree {
                    branch,
                    base_branch,
                    ..
                } => branch.as_deref().or(base_branch.as_deref()),
                SessionWorkspace::NewWorktree { base_branch } => base_branch.as_deref(),
                SessionWorkspace::Local => None,
            });
            let provider = session
                .map(|session| {
                    serde_json::to_value(session.provider)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "unknown".into())
                })
                .unwrap_or_else(|| "unknown".into());
            let model = session
                .and_then(|session| session.model.as_deref())
                .unwrap_or("auto");
            let state_since = employee
                .expired_at
                .or_else(|| session.map(|session| session.updated_at))
                .unwrap_or(now);
            let elapsed = compact_duration(now.saturating_sub(state_since));
            let location = branch.map_or_else(
                || project.to_owned(),
                |branch| format!("{project}/{branch}"),
            );
            let flags = match (employee.blocker.is_some(), queued) {
                (true, true) => " [blocker, queued]",
                (true, false) => " [blocker]",
                (false, true) => " [queued]",
                (false, false) => "",
            };
            // An expired row names its settle cause so the boss can tell
            // an interrupted (resumable) job from a finished one.
            let expiry = employee
                .expiry
                .as_ref()
                .map(|expiry| format!(" ({})", expiry.cause.label()))
                .unwrap_or_default();
            (
                rank,
                employee.identity.name.to_lowercase(),
                format!(
                    "{} ({}) — {provider}/{model}, {status}{expiry} {elapsed}, {location}{flags}",
                    employee.handle(),
                    employee.job_title
                ),
                status,
                queued,
                employee.expired(),
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let live = rows.iter().filter(|row| !row.5).count();
    let count = |status: &str| rows.iter().filter(|row| !row.5 && row.3 == status).count();
    let queued = rows.iter().filter(|row| !row.5 && row.4).count();
    let mut digest = format!(
        "{live} live: {} working, {} idle, {} finishing, {} blocked, {queued} queued",
        count("working"),
        count("idle"),
        count("finishing"),
        count("blocked")
    );
    for row in rows {
        digest.push('\n');
        digest.push_str(&row.2);
    }
    for wave in &boss.waves {
        let done = wave
            .members
            .iter()
            .filter(|member| member.outcome.is_some())
            .count();
        let line = if wave.resolved_at.is_some() {
            format!(
                "wave \"{}\" resolved — {done}/{} members done",
                wave.id,
                wave.members.len()
            )
        } else {
            format!(
                "wave \"{}\" in flight — {done}/{} members done",
                wave.id,
                wave.members.len()
            )
        };
        digest.push('\n');
        digest.push_str(&line);
    }
    digest
}

fn compact_duration(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3_600)
    } else {
        format!("{}d", seconds / 86_400)
    }
}

/// Render current work for every prompt, with project/task inventory available
/// in the optional digest. Automation details and employee history are fetched
/// through their dedicated commands. Both representations are bounded.
pub fn work_context(
    project_snapshot: &[Project],
    session_snapshot: &[AgentSession],
    boss: &BossState,
    automations: &AutomationsState,
) -> WorkContext {
    let now = unix_time();
    let boss_project = boss.identity.id;
    let boss_session = boss.session_id;
    let employee = |session_id| {
        boss.employees
            .iter()
            .find(|entry| entry.session_id == session_id)
    };
    // Sessions the digest lists: started, unarchived, top-level, and not the
    // boss's own chat — the boss is the reader, not the subject.
    let live = |session: &&AgentSession| {
        Some(session.id) != boss_session
            && session.has_started()
            && session.archived_at.is_none()
            && session.side_chat_of.is_none()
    };
    let mut projects: Vec<&Project> = project_snapshot
        .iter()
        .filter(|project| project.id != boss_project)
        .collect();
    projects.sort_by(|a, b| {
        let activity = |project: &&Project| {
            session_snapshot
                .iter()
                .filter(|session| session.project_id == project.id)
                .filter(live)
                .map(|session| session.updated_at)
                .max()
                .unwrap_or(project.created_at)
        };
        activity(b).cmp(&activity(a))
    });
    // Live employees attribute to the project their task session lives in,
    // looked up over every stored session — an employee's task may be idle
    // or archived while the employee still counts as live.
    let employee_project = |employee: &waku_protocol::boss::BossEmployee| {
        session_snapshot
            .iter()
            .find(|session| session.id == employee.session_id)
            .map(|session| session.project_id)
    };
    let current = |session: &&AgentSession| {
        matches!(
            session.status,
            SessionStatus::Connecting
                | SessionStatus::Working
                | SessionStatus::Background
                | SessionStatus::Waiting
        )
    };
    let live_employees = || boss.employees.iter().filter(|entry| !entry.expired());
    let mut digest = String::new();
    let mut header_lines = Vec::new();
    let mut mapped_employees = 0usize;
    let mut omitted_projects = 0usize;
    for project in &projects {
        let mut sessions: Vec<&AgentSession> = session_snapshot
            .iter()
            .filter(|session| session.project_id == project.id)
            .filter(live)
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        // Historical idle/failed sessions remain discoverable in the digest.
        let employees_here: Vec<_> = live_employees()
            .filter(|employee| employee_project(employee) == Some(project.id))
            .collect();
        mapped_employees += employees_here.len();
        let current_sessions: Vec<_> = sessions.iter().copied().filter(current).collect();
        if !current_sessions.is_empty() || !employees_here.is_empty() {
            header_lines.push(header_line(
                project,
                &current_sessions,
                employees_here.len(),
                employees_here
                    .iter()
                    .filter(|employee| employee.blocker.is_some())
                    .count(),
            ));
        }
        let mut section = String::new();
        // Every listed project entry carries its canonical registered id
        // alongside name and path — chain steps and `projects resolve`
        // selectors consume exactly that triple.
        let mut header = format!(
            "## {} — {} · id {}",
            project.name,
            project.path.display(),
            project.id
        );
        if project.starred {
            header.push_str(" (starred)");
        }
        if project.is_friends() {
            header.push_str(" (friend chats)");
        }
        section.push_str(&header);
        section.push('\n');
        let extra = sessions.len().saturating_sub(SESSIONS_PER_PROJECT);
        for session in sessions.iter().take(SESSIONS_PER_PROJECT) {
            section.push_str(&session_line(session, employee(session.id), now));
        }
        if extra > 0 {
            section.push_str(&format!("  - …{extra} more tasks\n"));
        }
        if !digest.is_empty() && digest.len() + section.len() > DIGEST_CAP {
            omitted_projects += 1;
            continue;
        }
        digest.push_str(&section);
    }
    if omitted_projects > 0 {
        digest.push_str(&format!(
            "## …{omitted_projects} more projects omitted — `goddard-agent boss projects list` returns the complete registered catalog\n"
        ));
    }
    // The always-on header: counts only for projects with current work, then the
    // fleet tallies no project line can carry. It points at the `context`
    // operation so a gate miss still leaves the boss a path to the detail.
    let unmapped_employees = live_employees().count() - mapped_employees;
    let open_tasks = boss.outcomes.iter().filter(|task| !task.terminal()).count();
    let pending_handoffs: usize = boss
        .outcomes
        .iter()
        .map(|task| task.pending_handoffs().count())
        .sum();
    let has_fleet = unmapped_employees > 0
        || open_tasks > 0
        || pending_handoffs > 0
        || boss
            .outcomes
            .iter()
            .any(|task| task.completion_conflict.is_some());
    let mut header = String::new();
    if !header_lines.is_empty() || has_fleet {
        header.push_str(
            "Work overview — the `context` operation returns the full digest; `boss projects list` returns every registered project's canonical id, name, and path.\n",
        );
    }
    let mut folded = 0usize;
    for line in header_lines {
        if header.len() + line.len() > HEADER_CAP {
            folded += 1;
            continue;
        }
        header.push_str(&line);
        header.push('\n');
    }
    if folded > 0 {
        header.push_str(&format!("…{folded} more projects\n"));
    }
    if unmapped_employees > 0 {
        header.push_str(&format!("employees: {unmapped_employees} live\n"));
    }
    if open_tasks > 0 {
        header.push_str(&format!(
            "tasks: {open_tasks} open ({pending_handoffs} handoff{} awaiting a decision)\n",
            if pending_handoffs == 1 { "" } else { "s" }
        ));
    }
    // Pending decisions take priority; project inventory stays out of the brief.
    let project_digest = std::mem::take(&mut digest);
    let mut task_digest = String::new();
    let mut employees: Vec<_> = boss
        .employees
        .iter()
        .filter(|entry| {
            !entry.expired()
                || entry.blocker.is_some()
                || boss
                    .outcomes
                    .iter()
                    .flat_map(|task| task.pending_handoffs())
                    .any(|handoff| handoff.assignment == entry.session_id)
        })
        .collect();
    employees.sort_by_key(|entry| (entry.blocker.is_none(), entry.expired()));
    if !employees.is_empty() {
        digest.push_str("## Employees\n");
        let extra = employees.len().saturating_sub(EMPLOYEES_LISTED);
        for entry in employees.iter().take(EMPLOYEES_LISTED) {
            let status = session_snapshot
                .iter()
                .find(|session| session.id == entry.session_id)
                .map(|session| status_label(session.status))
                .unwrap_or("idle");
            digest.push_str(&format!(
                "  - {} ({}) — {status}{}{}\n",
                entry.handle(),
                truncate_chars(&entry.job_title, TITLE_CAP),
                if entry.expired() { " — finished" } else { "" },
                if entry.blocker.is_some() {
                    " · blocker flagged"
                } else {
                    ""
                },
            ));
            if let Some(link) = &entry.assignment {
                digest.push_str(&format!("    outcome: {}\n", link.outcome_id));
            }
            if let Some(text) = entry
                .blocker
                .as_deref()
                .or_else(|| entry.expiry.as_ref()?.pending_question.as_deref())
            {
                digest.push_str(&format!("    blocker: {}\n", truncate_chars(text, 240)));
            }
        }
        if extra > 0 {
            digest.push_str(&format!(
                "  - …{extra} more employees — use `goddard-agent boss roster`\n"
            ));
        }
    }
    if !boss.outcomes.is_empty() {
        // Durable task records ride the digest so a rotated boss session
        // still discovers the handoffs it owes decisions on — the record
        // outlives whichever chat delivered the result.
        // Attention reads like the panel's: the stamped evidence set —
        // conflict, unresolved members, orphaned settled failures, a
        // paused chain's unhandled exception — minus whatever an active
        // recorded wait postdates. An owed handoff decision always
        // surfaces.
        let mut tasks: Vec<_> = boss
            .outcomes
            .iter()
            .filter(|task| {
                !task.terminal()
                    || task.pending_handoffs().next().is_some()
                    || task.completion_conflict.is_some()
            })
            .map(|task| {
                let (evidence, evidence_at) = task.attention_evidence(
                    boss.employees.iter().chain(boss.retired_employees.iter()),
                    &boss.chains,
                );
                let attention = (evidence && !task.wait_supersedes(now, evidence_at))
                    || task.pending_handoffs().next().is_some();
                (task, attention)
            })
            .collect();
        tasks.sort_by_key(|entry| (!entry.1, std::cmp::Reverse(entry.0.created_at)));
        let employee_digest = std::mem::take(&mut digest);
        if !tasks.is_empty() {
            digest.push_str("## Tasks\n");
        }
        for (task, attention) in tasks {
            let status = if task.terminal() {
                task.state.label()
            } else if attention {
                "needs attention"
            } else if task.waiting.as_ref().is_some_and(|wait| wait.active(now)) {
                "waiting"
            } else {
                "open"
            };
            let pending = task.pending_handoffs().count();
            digest.push_str(&format!(
                "  - \"{}\" — {status} · {}\n",
                truncate_chars(&task.outcome, TITLE_CAP),
                task.id
            ));
            if attention && !task.success_criteria.trim().is_empty() {
                digest.push_str(&format!(
                    "    done when: {}\n",
                    truncate_chars(&task.success_criteria.replace('\n', " "), 200)
                ));
            }
            if let Some(waiting) = task.waiting.as_ref().filter(|_| attention) {
                let reason = match waiting {
                    waku_protocol::boss::OutcomeWait::Until { at, .. } => format!("until {at}"),
                    waku_protocol::boss::OutcomeWait::Dependency { note, .. } => {
                        truncate_chars(note, 200)
                    }
                };
                digest.push_str(&format!("    waiting: {reason}\n"));
            }
            for handoff in task.handoffs.iter().filter(|handoff| handoff.pending()) {
                let assignment = boss
                    .employees
                    .iter()
                    .chain(boss.retired_employees.iter())
                    .find(|entry| entry.session_id == handoff.assignment);
                let label = assignment
                    .map(|entry| format!("{} ({})", entry.identity.name, entry.job_title))
                    .unwrap_or_else(|| handoff.assignment.to_string());
                digest.push_str(&format!(
                    "    handoff {} pending — {label} · intent: {}\n",
                    handoff.id,
                    truncate_chars(&handoff.intent, TITLE_CAP)
                ));
            }
            if pending == 0 && task.completion_conflict.is_none() {
                continue;
            }
            if let Some(conflict) = &task.completion_conflict {
                digest.push_str(&format!(
                    "    closure conflict — {}\n",
                    truncate_chars(&conflict.reason, TITLE_CAP)
                ));
            }
        }
        task_digest = std::mem::take(&mut digest);
        digest = employee_digest;
    }
    let brief = bounded_brief(format!("{task_digest}{digest}"), BRIEF_CAP);
    if !automations.automations.is_empty() {
        digest.push_str(&format!("## Automations\n{} configured — use `goddard-agent boss automation list` for schedules and details.\n", automations.automations.len()));
    }
    digest = format!("{task_digest}{digest}{project_digest}");
    digest = bounded_brief(digest, DIGEST_CAP);
    WorkContext {
        header,
        brief,
        digest,
    }
}

fn bounded_brief(mut brief: String, cap: usize) -> String {
    if brief.chars().count() > cap {
        let tail = "\n…Work brief shortened. Use `goddard-agent boss context` or `boss roster` and `boss inspect EMPLOYEE_ID` for details; `goddard-agent boss projects list` returns the complete registered project catalog.\n";
        brief = truncate_chars(&brief, cap - tail.chars().count());
        if let Some(line_end) = brief.rfind('\n') {
            brief.truncate(line_end);
        }
        brief.push_str(tail);
    }
    brief
}

/// One header line — `name: N tasks (M active, …), K employees` — names
/// and live counts only; titles and paths stay in the digest. The state
/// breakdown lists only non-empty buckets, and idle needs no label.
fn header_line(
    project: &waku_protocol::model::Project,
    sessions: &[&AgentSession],
    employees: usize,
    blocked: usize,
) -> String {
    let active = sessions
        .iter()
        .filter(|session| {
            matches!(
                session.status,
                SessionStatus::Connecting | SessionStatus::Working | SessionStatus::Background
            )
        })
        .count();
    let waiting = sessions
        .iter()
        .filter(|session| session.status == SessionStatus::Waiting)
        .count();
    let failed = sessions
        .iter()
        .filter(|session| session.status == SessionStatus::Failed)
        .count();
    let mut line = format!("{}: {}", project.name, plural(sessions.len(), "task"));
    let breakdown = [(active, "active"), (waiting, "waiting"), (failed, "failed")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>();
    if !breakdown.is_empty() {
        line.push_str(&format!(" ({})", breakdown.join(", ")));
    }
    if employees > 0 {
        line.push_str(&format!(", {}", plural(employees, "employee")));
        if blocked > 0 {
            line.push_str(&format!(" ({blocked} blocked)"));
        }
    }
    if project.starred {
        line.push_str(" · starred");
    }
    if project.is_friends() {
        line.push_str(" · friend chats");
    }
    line
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn session_line(
    session: &AgentSession,
    employee: Option<&waku_protocol::boss::BossEmployee>,
    now: u64,
) -> String {
    let mut line = format!(
        "  - \"{}\" — {} · {}",
        truncate_chars(session.display_title(), TITLE_CAP),
        status_label(session.status),
        session.provider.id(),
    );
    if let Some(employee) = employee {
        line.push_str(&format!(" · employee {}", employee.identity.name));
    }
    if session.landed_at.is_some() {
        line.push_str(" · landed");
    }
    if !session.queued_messages.is_empty() {
        line.push_str(&format!(" · {} queued", session.queued_messages.len()));
    }
    line.push_str(&format!(" · {}\n", age_label(session.updated_at, now)));
    line
}

fn status_label(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Connecting => "connecting",
        SessionStatus::Working => "working",
        SessionStatus::Waiting => "waiting for input",
        SessionStatus::Background => "working in background",
        SessionStatus::Failed => "failed",
    }
}

fn age_label(updated_at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(updated_at);
    let (count, unit) = if seconds < 90 {
        return "just now".to_owned();
    } else if seconds < 3_600 {
        (seconds / 60, "m")
    } else if seconds < 86_400 {
        (seconds / 3_600, "h")
    } else {
        (seconds / 86_400, "d")
    };
    format!("{count}{unit} ago")
}

/// The eval `state` one prompt routes through: the message itself, the
/// conversation's recent user prompts, and the work snapshot it could carry.
pub fn router_state(prompt: &str, recent_prompts: &[String], work: &WorkContext) -> Value {
    json!({
        "prompt": truncate_chars(prompt, PROMPT_CAP),
        "recentPrompts": recent_prompts,
        "work": work.digest,
    })
}

/// Should the work snapshot attach to this prompt?
pub fn router_questions() -> BTreeMap<String, EvalQuestion> {
    BTreeMap::from([(
        "attach".to_owned(),
        EvalQuestion::Noul {
            instructions: "The state's work field is a snapshot of the user's \
                    projects, tasks, and automations that the daemon can attach to the \
                    boss's context for this message. Should it? Yes when the message \
                    concerns the user's work — a project, task, employee, automation, \
                    status, or progress — or delegates new work, and when the recent \
                    conversation makes shared context about that work likely necessary. \
                    No for greetings, small talk, self-contained questions, and replies \
                    that stay inside what the boss already knows."
                .to_owned(),
            criteria: None,
        },
    )])
}

/// The attachment decision for one evaluation.
pub struct RouterVerdict {
    pub attach: bool,
}

/// Threshold an evaluation into the verdict code may apply. Untrusted
/// input: a missing or low-probability answer changes nothing.
pub fn apply_verdict(evaluation: &Evaluation) -> RouterVerdict {
    let attach = matches!(
        evaluation.answers.get("attach"),
        Some(EvalAnswer::Noul { noul }) if *noul >= ATTACH_THRESHOLD
    );
    RouterVerdict { attach }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    use waku_protocol::automations::AutomationSchedule;
    use waku_protocol::boss::{
        BossEmployee, BossIdentity, BossResourcePolicy, EmployeeGoal, EmployeeLifecycle,
        PersonaPermissions,
    };
    use waku_protocol::model::{AgentSession, Project, ProviderKind};

    fn boss_state() -> BossState {
        BossState {
            counsel: Default::default(),
            chat_prompts: Vec::new(),
            chat_timeline: Default::default(),
            chat_submissions: Vec::new(),
            chat_requests: Vec::new(),
            chat_events: Vec::new(),
            chat_appearances: Vec::new(),
            chat_read_position: None,
            employee_prompt_controls: Default::default(),
            identity: BossIdentity {
                id: Uuid::new_v4(),
                name: "Boss".into(),
                avatar_seed: String::new(),
                avatar_style: Default::default(),
            },
            persona_id: Uuid::new_v4(),
            employee_persona_id: None,
            specialist_persona_ids: Default::default(),
            persona_defaults: Default::default(),
            persona_default_notice: None,
            session_id: Some(Uuid::new_v4()),
            personas: Vec::new(),
            employees: Vec::new(),
            retired_employees: Default::default(),
            deliverables: Vec::new(),
            planning: Vec::new(),
            outcomes: Vec::new(),
            instruction_pins: Vec::new(),
            completion_reports: Vec::new(),
            goals_viewed_at: None,
            resource_policy: BossResourcePolicy::default(),
            next_sequence: 0,
            next_event_id: 0,
            name_cursor: 0,
            outbox: Vec::new(),
            waves: Vec::new(),
            wave_outbox: Vec::new(),
            chains: Vec::new(),
            revision: 0,
        }
    }

    #[derive(Default)]
    struct WorkSnapshot {
        projects: Vec<Project>,
        sessions: Vec<AgentSession>,
    }

    fn project(name: &str) -> Project {
        Project {
            id: Uuid::new_v4(),
            name: name.into(),
            path: format!("/work/{name}").into(),
            bookmark: None,
            created_at: unix_time(),
            temporary: false,
            starred: false,
            submissions_enabled: false,
            qa_branch: None,
            friend_peer_id: None,
            kind: None,
            resolved_name: None,
        }
    }

    fn session(project: &Project, title: &str, status: SessionStatus) -> AgentSession {
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.set_title(title);
        session.status = status;
        session.updated_at = unix_time();
        // A stored row the daemon never hydrated: started, by definition.
        session.detail_loaded = false;
        session
    }

    fn employee(session_id: Uuid, name: &str, expired: bool, supervisor_id: Uuid) -> BossEmployee {
        BossEmployee {
            number: None,
            controller_id: None,
            purpose: None,
            assignment_kind: Default::default(),
            plan_binding: None,
            plan_readiness: None,
            plan_blockers: Vec::new(),
            session_id,
            supervisor_id,
            identity: BossIdentity {
                id: Uuid::new_v4(),
                name: name.into(),
                avatar_seed: String::new(),
                avatar_style: Default::default(),
            },
            job_title: "Engineer".into(),
            persona_id: Uuid::new_v4(),
            work_goal: EmployeeGoal::Errand,
            created_at: None,
            icon: None,
            permissions: PersonaPermissions::default(),
            boss_authority: false,
            pinned_files: Vec::new(),
            workspace_transition: false,
            expired_at: expired.then(unix_time),
            retired_at: None,
            needs_attention: false,
            attention_viewed_at: None,
            blocker: None,
            blocker_event_id: None,
            cancelled: false,
            expiry: None,
            state: if expired {
                EmployeeLifecycle::Expired
            } else {
                EmployeeLifecycle::Working
            }
            .into(),
            ticket: None,
            queued_at: None,
            request_id: None,
            request_fingerprint: None,
            plan_id: None,
            item_id: None,
            assignment: None,
        }
    }

    fn automation(name: &str) -> waku_protocol::automations::Automation {
        use waku_protocol::automations::{Automation, AutomationWorkspace};
        Automation {
            id: Uuid::new_v4(),
            name: name.into(),
            prompt: "do the thing".into(),
            provider: ProviderKind::Claude,
            model: None,
            project_path: "/work/app".into(),
            workspace: AutomationWorkspace::Local,
            base_branch: None,
            session_id: None,
            schedule: Some(AutomationSchedule::Daily { hour: 9, minute: 0 }),
            webhook_secret: None,
            timezone: None,
            enabled: true,
            precheck: None,
            missed_run_grace_minutes: None,
            reuse_session: false,
            last_session_id: None,
            next_run_at: None,
            last_run_at: None,
            last_run_status: None,
            last_refusal_key: None,
            created_at: unix_time(),
            updated_at: unix_time(),
        }
    }

    #[test]
    fn employee_roster_sorts_working_before_expired_and_includes_project_and_model() {
        let mut boss = boss_state();
        let project = project("workspace");
        let active = session(&project, "active", SessionStatus::Working);
        let mut done = session(&project, "done", SessionStatus::Idle);
        done.id = Uuid::new_v4();
        let supervisor_id = boss.session_id.unwrap();
        boss.employees = vec![
            employee(done.id, "Zed", true, supervisor_id),
            employee(active.id, "Ada", false, supervisor_id),
        ];

        let digest = employee_roster(&boss, &[active], &[project]);
        assert!(digest.starts_with("1 live: 1 working, 0 idle"));
        assert!(digest.find("Ada (Engineer)").unwrap() < digest.find("Zed (Engineer)").unwrap());
        assert!(digest.contains("claude/auto, working"));
        assert!(digest.contains("workspace"));
    }

    #[test]
    fn work_brief_preserves_current_criteria_and_bounds_large_histories() {
        let root = std::env::temp_dir().join(format!("boss-work-brief-{}", Uuid::new_v4()));
        let service = crate::BossService::open(root.clone()).unwrap();
        let urgent = service
            .create_outcome(
                None,
                "Repair the daemon",
                "Fix landed and the user confirms a restart",
            )
            .unwrap();
        let mut boss = boss_state();
        let mut urgent = urgent;
        urgent.created_at = u64::MAX;
        urgent.waiting = Some(waku_protocol::boss::OutcomeWait::Dependency {
            note: "User restart confirmation".into(),
            recorded_at: Some(0),
        });
        urgent.completion_conflict = Some(waku_protocol::boss::CompletionConflict {
            assignment: Uuid::new_v4(),
            attempt: 1,
            reason: "User restart confirmation still required".into(),
            at: 1,
        });
        boss.outcomes.push(urgent.clone());
        for index in 0..100 {
            let mut outcome = urgent.clone();
            outcome.id = Uuid::new_v4();
            outcome.outcome = format!("Other current outcome {index}");
            outcome.created_at = index;
            boss.outcomes.push(outcome);
        }
        let mut completed = urgent;
        completed.id = Uuid::new_v4();
        completed.outcome = "Old completed outcome".into();
        completed.state = waku_protocol::boss::OutcomeState::Completed;
        completed.completion_conflict = None;
        boss.outcomes.push(completed);
        let projects: Vec<_> = (0..40)
            .map(|index| project(&format!("project-{index}")))
            .collect();
        let work = work_context(&projects, &[], &boss, &AutomationsState::default());
        assert!(work.brief.starts_with("## Tasks"));
        assert!(work.brief.contains("Repair the daemon"));
        assert!(
            work.brief
                .contains("Fix landed and the user confirms a restart")
        );
        assert!(work.brief.contains("User restart confirmation"));
        assert!(!work.brief.contains("Old completed outcome"));
        assert!(work.brief.chars().count() <= BRIEF_CAP);
        assert!(work.digest.chars().count() <= DIGEST_CAP);
        assert!(work.brief.contains("Work brief shortened"));
        let mut finished = boss.outcomes[0].clone();
        finished.state = waku_protocol::boss::OutcomeState::Completed;
        let assignment = Uuid::new_v4();
        finished.handoffs.push(waku_protocol::boss::OutcomeHandoff {
            id: Uuid::new_v4(),
            assignment,
            attempt: 1,
            intent: "Review result".into(),
            created_at: 0,
            resolution: None,
        });
        boss.outcomes = vec![finished];
        boss.employees = (0..10)
            .map(|_| {
                employee(
                    Uuid::new_v4(),
                    "Old employee",
                    true,
                    boss.session_id.unwrap(),
                )
            })
            .collect();
        boss.employees.push(employee(
            assignment,
            "Pending review",
            true,
            boss.session_id.unwrap(),
        ));
        let work = work_context(&projects, &[], &boss, &AutomationsState::default());
        assert!(work.brief.contains("handoff"));
        assert!(work.brief.contains("closure conflict"));
        assert!(work.brief.contains("Pending review"));
        assert!(!work.brief.contains("Old employee"));
        assert!(!work.brief.contains("/work/"));
        // Either unresolved decision alone must survive terminal state.
        let conflict = boss.outcomes[0].completion_conflict.take();
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.brief.contains("handoff"));
        boss.outcomes[0].handoffs.clear();
        boss.outcomes[0].completion_conflict = conflict;
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.brief.contains("closure conflict"));
        boss.outcomes[0].completion_conflict = None;
        boss.outcomes[0].state = waku_protocol::boss::OutcomeState::Open;
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.brief.contains("Repair the daemon"));
        assert!(!work.brief.contains("done when:"));
        assert!(!work.brief.contains("waiting:"));
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn instruction_pins_are_private_even_to_an_employee_with_boss_authority() {
        use waku_protocol::boss::{BossOperation, BossResult};
        use waku_protocol::instruction_pins::InstructionPinOperation;
        let root = std::env::temp_dir().join(format!("boss-private-pins-{}", Uuid::new_v4()));
        let service = crate::BossService::open(root.clone()).unwrap();
        let main = Uuid::new_v4();
        service.set_session_id(main).unwrap();
        let mut deputy = employee(Uuid::new_v4(), "Deputy", false, main);
        deputy.boss_authority = true;
        service
            .update(|state| {
                state.employees.push(deputy.clone());
                Ok(())
            })
            .unwrap();
        service
            .instruction_pin_operation(
                None,
                InstructionPinOperation::Pin {
                    instruction: "A private user obligation".into(),
                    retire_when: "User releases it".into(),
                    project_id: None,
                    all_projects: Some(true),
                    retire_on: None,
                    source_session_id: None,
                    source_message_id: None,
                },
                None,
            )
            .unwrap();
        let BossResult::State { state } = service
            .handle(Some(deputy.session_id), BossOperation::View)
            .unwrap()
        else {
            panic!("expected state");
        };
        assert!(state.instruction_pins.is_empty());
        let BossResult::State { state } = service.handle(Some(main), BossOperation::View).unwrap()
        else {
            panic!("expected state");
        };
        assert_eq!(state.instruction_pins.len(), 1);
        assert!(
            service
                .instruction_pin_operation(
                    Some(deputy.session_id),
                    InstructionPinOperation::List {
                        include_retired: true
                    },
                    None
                )
                .is_err()
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn digest_lists_live_tasks_and_skips_the_boss_and_archived() {
        let boss = boss_state();
        let app = project("app");
        let lib = project("lib");
        let mut state = WorkSnapshot::default();
        state.projects.push(app.clone());
        state.projects.push(lib.clone());
        state
            .sessions
            .push(session(&app, "Fix login", SessionStatus::Working));
        state
            .sessions
            .push(session(&app, "Old task", SessionStatus::Idle));
        state.sessions.last_mut().unwrap().archived_at = Some(unix_time());
        state
            .sessions
            .push(session(&lib, "Ship it", SessionStatus::Waiting));
        // The boss's own chat is the reader, never a listed task.
        let mut own = session(&app, "Boss", SessionStatus::Working);
        own.id = boss.session_id.unwrap();
        state.sessions.push(own);

        let work = work_context(
            &state.projects,
            &state.sessions,
            &boss,
            &AutomationsState::default(),
        );
        assert!(work.digest.contains("## app — /work/app"));
        assert!(work.digest.contains("\"Fix login\" — working"));
        assert!(work.digest.contains("\"Ship it\" — waiting for input"));
        assert!(!work.digest.contains("Old task"));
        assert!(!work.digest.contains("\"Boss\""));
        // Every listed project entry carries its canonical registered id
        // alongside name and path — chain selectors consume that triple.
        assert!(
            work.digest
                .contains(&format!("## app — /work/app · id {}", app.id)),
            "digest: {}",
            work.digest
        );
        assert!(
            work.digest
                .contains(&format!("## lib — /work/lib · id {}", lib.id))
        );
    }

    fn outcome(title: &str) -> waku_protocol::boss::BossOutcome {
        waku_protocol::boss::BossOutcome {
            id: Uuid::new_v4(),
            outcome: title.into(),
            success_criteria: String::new(),
            state: waku_protocol::boss::OutcomeState::Open,
            finishing_assignment: None,
            handoffs: Vec::new(),
            completion_conflict: None,
            evidence: None,
            plan_id: None,
            waiting: None,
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

    fn paused_chain(outcome_id: Uuid, raised_at: u64) -> waku_protocol::chains::EmployeeChain {
        use waku_protocol::chains::*;
        EmployeeChain {
            schema_version: 1,
            id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            request: ChainDefinition {
                outcome_id,
                finishes_outcome: false,
                steps: Vec::new(),
            },
            supervisor_id: None,
            definition_version: 1,
            revision: 0,
            current_step: 0,
            status: ChainStatus::Paused,
            reason: None,
            finisher_reserved: false,
            steps: Vec::new(),
            attention: Some(ChainAttention {
                id: Uuid::new_v4(),
                reason: "gate failed".into(),
                raised_at: Some(raised_at),
                handled_at: None,
            }),
            history: Vec::new(),
        }
    }

    /// The digest reads an outcome like the panel: a recorded wait the
    /// boss wrote after the attention evidence is the newer truth and
    /// the task lists as waiting, not needs attention. Evidence stamped
    /// after the wait still surfaces, an owed review always does, an
    /// unstamped legacy wait stays the current truth, and an elapsed
    /// defer supersedes nothing.
    #[test]
    fn digest_wait_supersedes_only_older_attention() {
        use waku_protocol::boss::{
            AssignmentSettle, AssignmentVerdict, OutcomeAssignment, OutcomeHandoff, OutcomeWait,
        };
        let now = unix_time();
        let mut task = outcome("Wait versus failure");
        // A settled failure nothing answered — stamped evidence.
        task.assignments.push(OutcomeAssignment {
            session: Uuid::new_v4(),
            generation: 1,
            identity: None,
            job_title: None,
            finishes_outcome: None,
            after_success: None,
            prerequisites: Vec::new(),
            assigned_at: Some(now - 200),
            settled: Some(AssignmentSettle {
                verdict: AssignmentVerdict::Failed,
                cause: None,
                blocked: false,
                at: Some(now - 100),
            }),
        });
        // The boss recorded a newer wait explaining the pause.
        task.waiting = Some(OutcomeWait::Dependency {
            note: "waiting on the human".into(),
            recorded_at: Some(now - 50),
        });
        let mut boss = boss_state();
        boss.outcomes = vec![task.clone()];

        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— waiting ·"), "{}", work.digest);
        assert!(!work.digest.contains("needs attention"));

        // A failure stamped after the wait still surfaces.
        boss.outcomes[0].assignments[0].settled.as_mut().unwrap().at = Some(now - 10);
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— needs attention ·"));

        // A wait persisted before the stamp existed stays the current
        // truth over every record.
        boss.outcomes[0].waiting = Some(OutcomeWait::Dependency {
            note: "waiting on the human".into(),
            recorded_at: None,
        });
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— waiting ·"));

        // An owed review never hides behind a superseding wait.
        boss.outcomes[0].handoffs.push(OutcomeHandoff {
            id: Uuid::new_v4(),
            assignment: Uuid::new_v4(),
            attempt: 1,
            intent: "Review the result".into(),
            created_at: now - 60,
            resolution: None,
        });
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— needs attention ·"));
        assert!(work.digest.contains("handoff"));
        boss.outcomes[0].handoffs.clear();

        // A paused chain's unhandled exception counts with its own
        // stamp: raised before the wait it is superseded, after it the
        // stall still surfaces. The settled row drops back under the
        // wait so the chain's stamp is the deciding evidence.
        boss.outcomes[0].assignments[0].settled.as_mut().unwrap().at = Some(now - 100);
        let mut chain = paused_chain(boss.outcomes[0].id, now - 60);
        boss.chains = vec![chain.clone()];
        boss.outcomes[0].waiting = Some(OutcomeWait::Dependency {
            note: "waiting on the human".into(),
            recorded_at: Some(now - 50),
        });
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— waiting ·"));
        chain.attention.as_mut().unwrap().raised_at = Some(now - 10);
        boss.chains = vec![chain.clone()];
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— needs attention ·"));
        // Handling the exception or unpausing the chain settles it.
        chain.attention.as_mut().unwrap().handled_at = Some(now);
        boss.chains = vec![chain.clone()];
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— waiting ·"));
        boss.chains.clear();

        // An elapsed defer supersedes nothing — the deferral already
        // ended — and no longer reads as waiting at all.
        boss.outcomes[0].waiting = Some(OutcomeWait::Until {
            at: now - 1,
            recorded_at: Some(now + 10),
        });
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— needs attention ·"));

        // A clean open outcome still reads open.
        boss.outcomes = vec![outcome("Unblocked work")];
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.digest.contains("— open ·"));
    }

    #[test]
    fn empty_catalog_means_no_header_digest_or_focus_options() {
        let boss = boss_state();
        let work = work_context(&[], &[], &boss, &AutomationsState::default());
        assert!(work.header.is_empty());
        assert!(work.digest.is_empty());
    }

    #[test]
    fn header_counts_live_states_and_keeps_digest_detail_out() {
        let boss = boss_state();
        let app = project("app");
        let lib = project("lib");
        let mut state = WorkSnapshot::default();
        state.projects.push(app.clone());
        state.projects.push(lib.clone());
        state
            .sessions
            .push(session(&app, "Fix login", SessionStatus::Working));
        state
            .sessions
            .push(session(&app, "Awaiting review", SessionStatus::Waiting));
        state
            .sessions
            .push(session(&app, "Nap", SessionStatus::Idle));
        state
            .sessions
            .push(session(&lib, "Ship it", SessionStatus::Failed));
        // The boss's own chat and archived tasks never count.
        let mut own = session(&app, "Boss", SessionStatus::Working);
        own.id = boss.session_id.unwrap();
        state.sessions.push(own);
        let mut archived = session(&lib, "Old", SessionStatus::Working);
        archived.archived_at = Some(unix_time());
        state.sessions.push(archived);

        let work = work_context(
            &state.projects,
            &state.sessions,
            &boss,
            &AutomationsState::default(),
        );
        assert!(work.header.starts_with("Work overview"));
        assert!(work.header.contains("app: 2 tasks (1 active, 1 waiting)"));
        assert!(!work.header.contains("lib:"));
        // Names and counts only — titles and paths stay in the digest.
        assert!(!work.header.contains("Fix login"));
        assert!(!work.header.contains("/work/app"));
        assert!(!work.brief.contains("Fix login"));
        assert!(!work.brief.contains("Nap"));
        assert!(!work.brief.contains("/work/app"));
    }

    #[test]
    fn header_counts_employees_per_project_and_fleet_automations() {
        let mut boss = boss_state();
        let app = project("app");
        let mut state = WorkSnapshot::default();
        state.projects.push(app.clone());
        let working = session(&app, "Job", SessionStatus::Working);
        let idle_task = session(&app, "Other job", SessionStatus::Idle);
        state.sessions.push(working.clone());
        state.sessions.push(idle_task.clone());
        let supervisor = boss.session_id.unwrap();
        let mut blocked = employee(idle_task.id, "Bea", false, supervisor);
        blocked.blocker = Some("needs a decision".into());
        boss.employees = vec![
            employee(working.id, "Ada", false, supervisor),
            blocked,
            // Expired employees and their counts drop out of the header.
            employee(Uuid::new_v4(), "Cas", true, supervisor),
            // A live employee whose task session is gone lands in the
            // fleet tally, not on a project line.
            employee(Uuid::new_v4(), "Dee", false, supervisor),
        ];
        let mut automations = AutomationsState::default();
        automations.automations.push(automation("nightly"));
        automations.automations.push(automation("standup"));

        let work = work_context(&state.projects, &state.sessions, &boss, &automations);
        assert!(
            work.header
                .contains("app: 1 task (1 active), 2 employees (1 blocked)")
        );
        assert!(work.header.contains("employees: 1 live"));
        assert!(!work.header.contains("automations:"));
        assert!(!work.digest.contains("nightly"));
        assert!(work.digest.contains("boss automation list"));
        assert!(!work.header.contains("Bea"));
    }

    #[test]
    fn header_lists_every_project_when_the_digest_folds() {
        let boss = boss_state();
        let mut state = WorkSnapshot::default();
        // Sixteen busy projects overflow the digest cap but not the
        // header's — the tail folds only from the digest.
        for index in 0..16 {
            let busy = project(&format!("busy-{index:02}"));
            state.projects.push(busy.clone());
            for _ in 0..SESSIONS_PER_PROJECT {
                state.sessions.push(session(
                    &busy,
                    &"x".repeat(TITLE_CAP),
                    SessionStatus::Working,
                ));
            }
        }

        let work = work_context(
            &state.projects,
            &state.sessions,
            &boss,
            &AutomationsState::default(),
        );
        assert!(work.digest.contains("more projects omitted"));
        assert!(!work.digest.contains("## busy-15"));
        assert!(work.header.contains("busy-15"));
        assert!(work.header.len() <= HEADER_CAP + 32);
    }

    #[test]
    fn header_folds_past_its_own_budget() {
        let boss = boss_state();
        let mut state = WorkSnapshot::default();
        for index in 0..60 {
            let project = project(&format!("project-{index:02}"));
            state
                .sessions
                .push(session(&project, "Working", SessionStatus::Working));
            state.projects.push(project);
        }

        let work = work_context(
            &state.projects,
            &state.sessions,
            &boss,
            &AutomationsState::default(),
        );
        assert!(work.header.len() <= HEADER_CAP + 32);
        assert!(work.header.contains("project-00"));
        assert!(work.header.contains("more projects"));
        assert!(!work.header.contains("project-59:"));
    }

    #[test]
    fn verdict_preserves_the_attachment_threshold_and_defaults() {
        let evaluation = |answers| Evaluation {
            model: "test".into(),
            answers,
            usage: Default::default(),
            latency_ms: 1,
            provider_metadata: None,
        };
        for (probability, expected) in [(0.49, false), (0.5, true), (0.7, true)] {
            let result = evaluation(BTreeMap::from([(
                "attach".into(),
                EvalAnswer::Noul { noul: probability },
            )]));
            assert_eq!(apply_verdict(&result).attach, expected);
        }
        assert!(!apply_verdict(&evaluation(BTreeMap::new())).attach);
    }
}
