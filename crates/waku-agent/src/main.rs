//! `goddard-agent`: the scoped control surface Goddard exposes to agents running
//! inside a provider session.
//!
//! The daemon places this binary on the session's `PATH` together with a
//! per-session credential (`GODDARD_AGENT_TOKEN`), this session's task id
//! (`GODDARD_TASK_ID`), and the daemon address (`GODDARD_DAEMON_ADDRESS`). The
//! token grants only the commands below — nothing else — and dies with the
//! session.
//!
//! Usage contract: `command` manages the user's settings — today their
//! custom commands — and is available whenever changing one would help them.
//! Invoke `create` or `prompt` only when the human you are working for has
//! explicitly asked you to create another task or to send a message to one.
//! `ask` blocks on the human's answer to a structured question shown in
//! their client — reach for it when their decision must come back before
//! you can proceed, not for questions a reply can carry.
//! There is no per-call approval gate; the daemon stamps every accepted
//! write with this task's id so agent-originated changes stay visible to the
//! user.

mod boss_contract;
mod counsel;
mod employee;
mod help;
mod instruction_pins;
mod resources;
mod transport;
mod wireframe;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, anyhow, bail};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use waku_protocol::computer_use::ComputerUseRunRequest;
use waku_protocol::custom_commands::{CustomCommand, CustomCommandIcon};
use waku_protocol::model::{
    HistorySourceKind, ProjectMapIntent, ProjectMapRanking, ProviderKind, UserInputOption,
    UserInputQuestion,
};
use waku_protocol::{
    AGENT_TASK_ENV, AgentPromptDelivery, AgentWorkspace, Command, ResponsePayload,
};

const USAGE: &str = "\
goddard-agent — scoped task and Boss commands

    goddard-agent boss --help       Complete Boss guide and companion operations
    goddard-agent boss              Same local, readable guide
    goddard-agent boss employee --help  Focused family guide
    goddard-agent COMMAND --help    Focused command help
    goddard-agent COMMAND --schema  Precise machine contract
    goddard-agent schema [--all]    Command index or all contracts
    goddard-agent --help | -h | help  This orientation

Invoke operations with command paths, positionals, and flags. Whole-operation
JSON payload invocation is retired. JSON remains valid for documented structured
input data, machine schemas, and --output json. Help is local, read-only, and
complete when piped; it never requires a daemon or credential. Operation output
defaults to readable text everywhere; use --output json for structured output.

Use create or prompt only when the human explicitly asked. There is no per-call approval
gate for ordinary task/settings writes; role grants and human-review requirements
still apply. Employees report actionable blockers with boss report-blocker and
results at turn end; task prompts and steer-supervisor are unavailable to them.
Find code context with goddard-agent map --text QUESTION.
Open a shell for the user with goddard-agent terminal open.
Inspect workspace files and Git changes with goddard-agent workspace --help.
Run goddard-agent boss --help for usage, authority, outcomes and recovery.";

const VALUE_OPTIONS: &[&str] = &[
    "--text",
    "--file",
    "--json",
    "--json-file",
    "--persona",
    "--title",
    "--icon",
    "--project",
    "--provider",
    "--model",
    "--effort",
    "--assignment-kind",
    "--purpose",
    "--workspace",
    "--base-branch",
    "--adopt-worktree",
    "--existing-worktree",
    "--request-id",
    "--delivery",
    "--turn",
    "--person",
    "--after",
    "--before",
    "--kind",
    "--limit",
    "--offset",
    "--last-turns",
    "--output",
    "--timeout-ms",
    "--cwd",
    "--script",
    "--name",
    "--id",
    "--path",
    "--glob",
    "--lines",
    "--reason",
    "--url",
    "--permissions-json",
    "--permissions-json-file",
    "--resources-json",
    "--resources-json-file",
    "--new-outcome-json",
    "--new-outcome-json-file",
    "--prerequisites-json",
    "--prerequisites-json-file",
    "--priority",
    "--outcome-id",
    "--after-success",
    "--plan",
    "--item",
    "--items",
    "--plan-file",
    "--intent",
    "--anchors",
    "--known-paths",
    "--max-tokens",
    "--service-tier",
    "--context-window",
    "--mode",
    "--dry-run",
    "--bucket",
    "--source",
];

static JSON_OUTPUT: AtomicBool = AtomicBool::new(false);
static HELP_JSON_OUTPUT: AtomicBool = AtomicBool::new(false);

/// The `boss` family's dispatch actions — every advertised `boss <action> …`
/// leaf in `schema()` must resolve through one of these. Regression guard:
/// the tests assert every schema leaf's action is listed here.
const BOSS_ACTIONS: &[&str] = &[
    "counsel",
    "assist",
    "act",
    "prompt",
    "steer",
    "inspect",
    "spawn",
    "outcome",
    "search",
    "transcript",
    "roster",
    "chain",
    "projects",
    "script",
    "file",
    "persona",
    "memory",
    "instructions",
    "plan",
    "deliverable",
    "speak",
    "automation",
    "resource-policy",
    "open",
    "browse",
    "terminal",
    "rename",
    "avatar",
    "report-blocker",
    "employee",
    "context",
    "view",
    "stop",
    "resume",
];

macro_rules! println {
    ($($arg:tt)*) => {{
        print_output(&format!($($arg)*));
    }};
}

fn print_output(value: &str) {
    if JSON_OUTPUT.load(Ordering::Relaxed) {
        std::println!("{value}");
    } else {
        std::println!("{}", text_output(value));
    }
}

fn text_output(value: &str) -> String {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(value) else {
        return value.to_owned();
    };
    fn format_value(value: &serde_json::Value, depth: usize) -> String {
        let indent = "  ".repeat(depth);
        match value {
            serde_json::Value::Object(map) => map
                .iter()
                .map(|(key, value)| format!("{indent}{key}: {}", format_value(value, depth + 1)))
                .collect::<Vec<_>>()
                .join("\n"),
            serde_json::Value::Array(items) => items
                .iter()
                .map(|item| format!("{indent}- {}", format_value(item, depth + 1)))
                .collect::<Vec<_>>()
                .join("\n"),
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Null => "null".into(),
            other => other.to_string(),
        }
    }
    format_value(&json, 0)
}

fn discovery(args: &[String]) -> anyhow::Result<bool> {
    if args.first().is_some_and(|arg| arg == "schema") {
        match &args[1..] {
            [] => {
                let paths = schema()["commands"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>();
                std::println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"commands":paths}))?
                );
            }
            [all] if all == "--all" => {
                std::println!("{}", serde_json::to_string_pretty(&schema())?)
            }
            _ => bail!("usage: goddard-agent schema [--all]"),
        }
        return Ok(true);
    }
    let documentation_args = &args[..args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len())];
    let selectors: Vec<_> = documentation_args
        .iter()
        .enumerate()
        .filter(|(i, arg)| {
            let is_content = *i > 0 && VALUE_OPTIONS.contains(&args[*i - 1].as_str());
            !is_content && matches!(arg.as_str(), "--help" | "-h" | "--schema")
        })
        .collect();
    if selectors.len() > 1 {
        bail!("choose exactly one documentation selector: --help (or -h), or --schema");
    }
    let contracts = schema();
    let commands = contracts["commands"].as_object().unwrap();
    let marker = selectors.first().map(|(_, arg)| arg.as_str());
    let mut path = match selectors.first() {
        Some((index, _)) => args[..*index].join(" "),
        None => args.join(" "),
    };
    if matches!(path.as_str(), "" | "help") && marker != Some("--schema") {
        if HELP_JSON_OUTPUT.load(Ordering::Relaxed) {
            std::println!("{}", serde_json::to_string_pretty(&json!({"help":USAGE}))?);
        } else {
            std::println!("{USAGE}");
        }
        return Ok(true);
    }
    if marker.is_some() && !commands.contains_key(&path) {
        if let Some(leaf) = commands
            .keys()
            .filter(|command| path.starts_with(&format!("{command} ")))
            .max_by_key(|command| command.len())
        {
            path = leaf.clone();
        }
    }
    let is_leaf = commands.contains_key(&path);
    let is_family = commands
        .keys()
        .any(|command| command.starts_with(&format!("{path} ")));
    if marker.is_none() && !is_family {
        return Ok(false);
    }
    if !is_leaf && !is_family {
        let token = path.split_whitespace().last().unwrap_or("(root)");
        let parts: Vec<_> = path.split_whitespace().collect();
        let family = (1..parts.len())
            .rev()
            .map(|end| parts[..end].join(" "))
            .find(|prefix| {
                commands
                    .keys()
                    .any(|command| command.starts_with(&format!("{prefix} ")))
            })
            .unwrap_or_else(|| "boss".to_owned());
        let hint = if family == "boss" {
            "run goddard-agent boss --help for valid commands and the complete guide".to_owned()
        } else {
            format!(
                "run goddard-agent {family} --help for valid commands or goddard-agent boss --help for the complete guide"
            )
        };
        bail!("unknown command `{token}`; {hint}");
    }
    if marker == Some("--schema") {
        let contract = if is_leaf {
            leaf_schema(&path)
        } else if path == "boss" {
            boss_contract::aggregate()
        } else {
            let selected = commands
                .iter()
                .filter(|(command, _)| path == "boss" || command.starts_with(&format!("{path} ")))
                .map(|(command, value)| (command.clone(), value.clone()))
                .collect::<serde_json::Map<_, _>>();
            json!({"commands":selected})
        };
        std::println!("{}", serde_json::to_string_pretty(&contract)?);
    } else {
        let guide = help::guide(&contracts, &path);
        if HELP_JSON_OUTPUT.load(Ordering::Relaxed) {
            std::println!("{}", serde_json::to_string_pretty(&guide)?);
        } else {
            std::println!("{}", help::render(&guide));
        }
    }
    Ok(true)
}

fn employee_launch_output() -> serde_json::Value {
    json!({"json":{"id":"employee UUID","decision":"queued|checking|running|blocked|stopped","state":"employee lifecycle","admission":{"provider":"resolved provider","model":"resolved model","reasoningEffort":"resolved effort or null","queuePosition":"optional queue position","blockedBy":"capacity blockers","checks":"ordered access checks with verified runtime evidence or a blocked reason"}}})
}

fn leaf_schema(path: &str) -> serde_json::Value {
    let alias = match path {
        "boss search" => Some("history search"),
        "boss spawn assistant" => Some("boss assist"),
        "boss spawn actor" => Some("boss act"),
        "boss steer" => Some("boss prompt"),
        _ => None,
    };
    if let Some(original) = alias {
        let mut leaf = leaf_schema(original);
        leaf["command"] = json!(path);
        for field in ["example", "help"] {
            if let Some(text) = leaf[field].as_str() {
                leaf[field] = json!(text.replace(original, path));
            }
        }
        return leaf;
    }
    let providers = ProviderKind::ALL
        .iter()
        .copied()
        .map(ProviderKind::id)
        .collect::<Vec<_>>();
    let employee_icons = CustomCommandIcon::EMPLOYEE
        .iter()
        .filter_map(|icon| serde_json::to_value(icon).ok()?.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let command_icons = CustomCommandIcon::ALL
        .iter()
        .filter_map(|icon| serde_json::to_value(icon).ok()?.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let (inputs, output, example) = match path {
        "boss counsel view" => (
            json!({}),
            json!({"json":{"type":"counsel","state":"persistent Counsel conversation and recommendation decisions"}}),
            "goddard-agent boss counsel view".to_owned(),
        ),
        "boss counsel propose" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"type":"object: title, reason, instruction, sources (session UUIDs), optional replaces (pending recommendation UUID)"}}),
            json!({"json":{"type":"counsel","state":"recommendations awaiting human approval; never sends to Boss"}}),
            "goddard-agent boss counsel propose --json-file proposal.json".to_owned(),
        ),
        "boss counsel handoff" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"human-directed message for Boss"}}),
            json!({"json":{"type":"saved","meaning":"Boss handoff accepted for delivery"}}),
            "goddard-agent boss counsel handoff --text 'Check the build and report the result'".to_owned(),
        ),
        "boss counsel complete" => (
            json!({"ID":{"positional":true,"required":true,"type":"recommendation UUID"},"--revision":{"required":true,"type":"integer"},"--evidence":{"required":true,"type":"concrete reported completion evidence"}}),
            json!({"json":{"type":"counsel","state":"recommendation completion with reported evidence"}}),
            "goddard-agent boss counsel complete ID --revision 2 --evidence 'Boss reported the remaining check passed'".to_owned(),
        ),
        "boss instructions list" => (
            json!({"--all":{"optional":true,"type":"boolean flag","notes":"include retired and superseded pins"}}),
            json!({"json":{"type":"instructionPins","pins":"source-backed instruction records, states and revisions"}}),
            "goddard-agent boss instructions list".to_owned(),
        ),
        "boss instructions show" => (
            json!({"ID":{"positional":true,"required":true,"type":"pin UUID"}}),
            json!({"json":{"type":"instructionPins","pins":"one instruction with its saved source excerpt and retirement evidence; quoteTruncated identifies a shortened source"}}),
            "goddard-agent boss instructions show PIN_ID".to_owned(),
        ),
        "boss instructions pin" | "boss instructions edit" | "boss instructions activate" => (
            json!({"ID":{"positional":true,"requiredWhen":"editing","type":"pin UUID"},"--revision":{"requiredWhen":"editing","type":"current pin revision"},"--text|--file":{"required":true,"exactlyOne":true,"type":"instruction text (up to 2000 characters)"},"--retire-when":{"required":true,"type":"release condition (up to 1000 characters)"},"--project-id|--all-projects":{"required":true,"exactlyOne":true,"type":"registered project UUID or explicit all-project scope"},"--retire-outcome":{"optional":true,"type":"outcome UUID","notes":"completed status is the entire automatic release condition; cancellation does not retire the pin; use manual evidence for compound conditions"},"--source-session":{"requiredWhen":"Boss creates a new pin","type":"Boss chat UUID"},"--source-message":{"requiredWhen":"Boss creates a new pin","type":"visible human message UUID"}}),
            json!({"json":{"type":"instructionPins","pins":"the saved instruction, state and revision"}}),
            "goddard-agent boss instructions edit PIN_ID --revision 1 --all-projects --text 'Hold the paused chains' --retire-when 'The user confirms the daemon restart'".to_owned(),
        ),
        "boss instructions retire" => (
            json!({"ID":{"positional":true,"required":true,"type":"pin UUID"},"--revision":{"required":true,"type":"current pin revision"},"--evidence":{"required":true,"type":"evidence that the condition was met, the user released it, or the candidate is inapplicable"},"--superseded-by":{"optional":true,"type":"replacement active pin UUID"}}),
            json!({"json":{"type":"instructionPins","pins":"the retired instruction and recorded evidence"}}),
            "goddard-agent boss instructions retire PIN_ID --revision 2 --evidence 'The user confirmed the restart'".to_owned(),
        ),
        "create" => (
            json!({"--project":{"required":true,"type":"absolute project path"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"--workspace":{"enum":["local","worktree"],"default":"local"},"--base-branch":{"requiredWhen":"workspace=worktree"},"--provider":{"enum":providers,"default":"inherits current provider"},"--model":"optional; inherits current model","--effort":"optional; inherits current effort","--title":"optional task title","--service-tier":"optional provider service tier","--context-window":"optional context window"}),
            json!({"json":{"task_id":"UUID of the created task"}}),
            "goddard-agent create --project /abs/project --file prompt.md".to_owned(),
        ),
        "search" => (
            json!({"QUERY":{"positional":true,"optional":true,"type":"literal UTF-8 query","notes":"supply one query either positionally or with --text; mutually exclusive with --text and --file"},"--text|--file":{"optional":true,"exactlyOne":true,"type":"literal UTF-8 query","notes":"required unless a positional query is supplied"},"--last-turns":{"type":"positive integer","optional":true},"--project":{"type":"project name, absolute path, or UUID","optional":true},"--all-projects":{"type":"boolean flag","optional":true,"notes":"search across readable tasks. Choose at most one of --project, --all-projects, or project:. Defaults to the current project or the calling task if projectless."}}),
            json!({"json":{"results":"matching task/message records with project identity","scope":"resolved search scope","session_link_hint":"how to format Goddard task links"}}),
            "goddard-agent search 'status:idle retry logic'".to_owned(),
        ),
        "history search" => (
            json!({
                "--text|--file":{"optional":true,"exactlyOne":true,"type":"UTF-8 query — natural language; whitespace splits it into terms, each a case-insensitive substring over message text and record titles. A source matching more distinct terms ranks first. Quoting keeps a phrase one term."},
                "--project":{"optional":true,"type":"project name or id","notes":"boss: any registered project; employees: narrows the supervised corpus; other tasks: must be this task's project"},
                "--person":{"optional":true,"type":"employee or Boss name","notes":"case-insensitive exact match, then substring"},
                "--after":{"optional":true,"type":"YYYY-MM-DD | YYYY-MM-DDTHH:MM[:SS] | unix seconds (UTC)","notes":"matched messages recorded at or after"},
                "--before":{"optional":true,"type":"same forms as --after","notes":"a bare date covers through that day"},
                "--kind":{"optional":true,"enum":["task","employee","boss","plan"]},
                "--limit":{"optional":true,"type":"integer 1..=100","default":20},
                "--offset":{"optional":true,"type":"non-negative integer","default":0,"notes":"continuation — pass a previous response's coverage.nextOffset"},
                "notes":"at least one of --text or a filter is required. Archived records are always included. Results are read-only sources you may open — read <taskId> or boss transcript <taskId>; the coverage block says exactly what was searched and what was capped or inaccessible, so an empty result never means the work did not happen outside the searched scope."
            }),
            json!({"json":{"query":"as searched","coverage":{"scope":"what was searched","includesArchived":true,"kinds":"source kinds scanned","sourcesScanned":"records scanned","sourcesMatched":"matching sources before paging","returned":"hits here","truncated":"bool","nextOffset":"continuation for --offset","excludedByAccess":"in-scope records this credential cannot open","notes":"caveats — retention bounds, ambiguous matches, dropped terms"},"results":"per-source hits: kind, person, project, dates, excerpt, matched terms","session_link_hint":"how to format Goddard task links"}}),
            "goddard-agent history search --text 'zed sync highlights' --kind employee --after 2026-10-01".to_owned(),
        ),
        "steer-supervisor" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"description":"Unavailable. Employees use boss report-blocker for actionable blockers or their turn-end/final report for results."}),
            json!({"json":{"ok":"true when the message was accepted"}}),
            "goddard-agent boss report-blocker --text 'Human action is required to proceed.'".to_owned(),
        ),
        "prompt" => (
            json!({"TASK_ID":{"positional":true,"required":true,"type":"UUID"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"--delivery":{"enum":["interrupt","queue","steer"],"default":"interrupt"},"description":"Employees cannot use task prompts. Use boss prompt to control supervised employees; use boss report-blocker for actionable blockers or the turn-end/final report for results."}),
            json!({"json":{"ok":"true when the prompt was accepted"}}),
            "goddard-agent prompt TASK_ID --file followup.md".to_owned(),
        ),
        "read" => (
            json!({"TASK_ID":{"positional":true,"optional":true,"type":"UUID; omitted reads this task"},"--turn":{"type":"positive 1-based turn number","optional":true}}),
            json!({"json":"AgentSessionTranscript for the addressed task or current task"}),
            "goddard-agent read TASK_ID --turn 3".to_owned(),
        ),
        "boss assist" => (
            json!({"--title":{"required":true,"type":"job title"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"--persona":{"type":"exact visible persona name or UUID","optional":true},"--icon":{"enum":employee_icons,"optional":true},"--project":{"type":"absolute project path","default":"CLI current working directory"},"--workspace":{"enum":["local","existing"],"default":"local"},"--existing-worktree":{"requiredWhen":"workspace=existing; absolute linked checkout path"},"--delivery":{"enum":["answer","internal"],"default":"answer"},"--model":"optional Codex model","--effort":"optional reasoning effort","--service-tier":"optional Codex service tier","--request-id":"optional UUID idempotency key","--needs-attention":{"type":"boolean flag","default":false}}),
            employee_launch_output(),
            "goddard-agent boss assist --title 'Explain the task filter' --file question.md".to_owned(),
        ),
        "boss act" => (
            json!({"--persona":{"type":"exact visible persona name or UUID — an employee role layered on the canonical Employee base (a shipped specialist or custom persona); omit for the base alone","optional":true},"--title":{"required":true,"type":"job title"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"--icon":{"enum":employee_icons,"optional":true},"--workspace":{"enum":["worktree","adopt","local"],"notes":"Omit for a managed Git worktree or human-approved edits outside Git."},"--base-branch":{"type":"Git branch or revision","default":"repository default"},"--adopt-worktree":{"requiredWhen":"workspace=adopt; worktree address"},"--assignment-kind":{"enum":["implementation","research"],"optional":true,"notes":"Research is read-only; explicit implementation defaults purpose to Building, explicit research to Helping"},"--purpose":{"enum":["building","helping"],"requiredUnless":"a selected persona default or --assignment-kind","notes":"Lasting changes are Building; research, reviews, checks, monitoring and chores are Helping. Explicit purpose overrides the persona default, then assignment kind fallback without changing access"},"--plan":{"type":"plan id, planning-session id, or plans/<file>.md; otherwise inherit the outcome attached plan","optional":true},"--item":{"type":"work item UUID inside the explicit or outcome attached plan","optional":true},"--project":{"type":"absolute path","default":"current project; required if none is assigned"},"--provider":{"enum":providers,"optional":"inherits current provider"},"--model":"optional; inherits current model","--effort":"optional; inherits current reasoning effort","--service-tier":{"type":"string","optional":true,"notes":"Provider tier ID. Omit to inherit when compatible, or use default to override it."},"--request-id":"optional UUID idempotency key","--needs-attention":{"type":"boolean flag","notes":"flag the employee for user attention: its sidebar entry stays unread once finished and is never swept by roster retirement"},"--boss-authority":{"type":"boolean flag","notes":"grant Boss-level operation authority for this admission — boss or human callers only; fixed at summon, ends with the assignment, cannot be passed on"}}),
            employee_launch_output(),
            "goddard-agent boss act --outcome-id OUTCOME_ID --purpose building --title 'Apply the fix' --file brief.md"
                .to_owned(),
        ),
        "boss inspect" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--full":{"type":"boolean flag","notes":"include the saved record, exclusive with --turn"},"--turn":{"type":"positive 1-based turn number","optional":true}}),
            json!({"json":"Employee status, assignment, blockers, verification checks, requested resources and available runtime details"}),
            "goddard-agent boss inspect June#42".to_owned(),
        ),
        "boss outcome" => (
            json!({"--title":{"required":true,"type":"outcome title"},"--done-when":{"required":true,"type":"success criteria"}}),
            json!({"json":"Matching outcomes with IDs for boss spawn actor"}),
            "goddard-agent boss outcome --title 'Fix retries' --done-when 'Reconnect test passes'".to_owned(),
        ),
        "boss employee access" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--mode":{"required":true,"enum":["ask","autoAcceptEdits","auto","fullAccess"]}}),
            json!({"json":"Saved. Active work resumes with the new access mode. Verified employees require auto."}),
            "goddard-agent boss employee access June#42 --mode ask".to_owned(),
        ),
        "boss prompt" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 prompt"},"--delivery":{"enum":["interrupt","queue","steer"],"default":"interrupt"},"--decision-summary":{"type":"concise public summary of a consequential Actor blocker decision","optional":true}}),
            json!({"json":"BossResult::Saved after accepting immediate Boss delivery (queue is normalized) or admission pending capacity"}),
            "goddard-agent boss prompt EMPLOYEE_ID --file followup.md".to_owned(),
        ),
        "boss transcript" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--turn":{"type":"positive 1-based turn number","optional":true}}),
            json!({"json":{"type":"transcript","transcript":"AgentSessionTranscript"}}),
            "goddard-agent boss transcript EMPLOYEE_ID --turn 3".to_owned(),
        ),
        "boss roster" => (
            json!({"--all":"include finished employees"}),
            json!({"default":{"type":"roster","roster":"compact active employee roster"},"--all":{"employees":"employee and supervisor IDs, names, titles, icons, lifecycle, work goal, project, provider, model and failure reason"}}),
            "goddard-agent boss roster".to_owned(),
        ),
        "boss projects list" => (
            json!({}),
            json!({"json":{"type":"projects","projects":"the daemon-wide registered catalog visible to this caller — canonical records {id, name, path, temporary}, name-sorted; temporary rows leave the catalog once no live session references them"}}),
            "goddard-agent boss projects list".to_owned(),
        ),
        "boss projects resolve" => (
            json!({"SELECTOR":{"positional":true,"optional":true,"type":"bare selector — UUID text selects the project ID, absolute or separator-bearing text a registered root path, anything else an exact name ignoring ASCII case","conflictsWith":"--id/--name/--path"},"--id":{"optional":true,"type":"registered project UUID; preserves legacy direct-lookup behavior, including temporary registrations"},"--name":{"optional":true,"type":"exact registered project name, ASCII case-insensitive only — no substring or fuzzy matching"},"--path":{"optional":true,"type":"absolute registered project root — relative paths, ~, subdirectories, and unregistered worktrees reject","notes":"symlinks canonicalize; the stored root spelling still matches when the location is missing"}}),
            json!({"json":{"type":"project","project":"the one canonical record {id, name, path, temporary}; selection failures exit 2 with a stable code — project_unknown, project_ambiguous (candidate records included), project_selector_invalid, or project_temporary — plus the submitted selector and a next action"}}),
            "goddard-agent boss projects resolve --name goddard".to_owned(),
        ),
        "boss chain" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"schema":{"$ref":"#/definitions/ChainOperation"}},"notes":"Create/revise steps require exactly one of projectId (registered UUID), project.name (exact ASCII case-insensitive name), or project.path (absolute registered root). Run boss projects list or boss projects resolve for discovery. Selectors bind canonical IDs before acceptance; duplicate matches reject with candidates. Retry an unchanged create with the same requestId and supervisor after a lost response. Changed definitions conflict. Controls require expectedRevision."}),
            json!({"json":"compact acknowledgement {type:accepted,chainId,requestId,revision,definitionVersion,status,reason}; show returns {type:chain,chain} with canonical projectId and current projectMetadata (null when missing); RecordResult returns Saved; project selection errors return ProjectRejected with stable code, selector, step, nextAction and candidates"}),
            "goddard-agent boss chain --json-file chain.json".to_owned(),
        ),
        "boss view" => (
            json!({"SECTION":{"positional":true,"optional":true,"enum":["identity","employees","retired-employees","personas","planning","outcomes","deliverables","chains","waves","instruction-pins","outbox","resource-policy"],"notes":"prints only that slice of BossState"},"--full":{"type":"boolean flag","notes":"prints the complete BossState — the historical default; large for established bosses"}}),
            json!({"json":{"type":"stateDigest","digest":"revision, sessionId, per-collection counts, and the selectable sections"},"notes":"a SECTION returns that collection keyed by its BossState field name; --full returns {type:state,state:BossState}"}),
            "goddard-agent boss view outcomes".to_owned(),
        ),
        "boss context" => (
            json!({}),
            json!({"json":{"type":"context","context":"bounded project, task, and automation digest"}}),
            "goddard-agent boss context".to_owned(),
        ),
        "boss stop" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"}}),
            json!({"json":"BossResult::Saved after the employee is stopped"}),
            "goddard-agent boss stop EMPLOYEE_ID".to_owned(),
        ),
        "boss resume" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"}}),
            json!({"json":"BossResult::Saved after the expired employee requeues"}),
            "goddard-agent boss resume EMPLOYEE_ID".to_owned(),
        ),
        "boss employee rename" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"NAME":{"positional":true,"required":true,"type":"employee display name"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss employee rename EMPLOYEE_ID 'API reviewer'".to_owned(),
        ),
        "boss employee icon" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"ICON":{"positional":true,"enum":employee_icons,"requiredUnless":"--clear"},"--clear":{"type":"boolean","requiredUnless":"ICON"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss employee icon EMPLOYEE_ID search".to_owned(),
        ),
        "boss employee model" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--provider":{"required":true,"enum":providers},"--model":{"required":true,"type":"provider model ID"},"--effort":{"type":"provider reasoning effort","optional":true},"notes":"one atomic reconfigure — an open turn is interrupted intentionally (never marked failed), the selection applies, and the employee resumes its assignment; a provider+model change re-enters admission against the new pool; an omitted --effort resolves the model's catalog default — including a rung packed into the model id — never the stale effort the provider thread kept"}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee model EMPLOYEE_ID --provider codex --model gpt-5".to_owned(),
        ),
        "boss employee permissions" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"bucketIds":{"type":"string[]","optional":true,"notes":"Boss-created bucket IDs; project bucket access is automatic"},"integrationIds":{"type":"string[]","optional":true},"summonEmployees":{"type":"boolean","optional":true},"computerUse":{"type":"boolean","optional":true}}}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee permissions EMPLOYEE_ID --json '{\"bucketIds\":[\"operating-rules\"]}'".to_owned(),
        ),
        "boss employee purpose" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"PURPOSE":{"positional":true,"required":true,"enum":["building","helping"],"notes":"Classify existing work, including legacy Employees, without changing lifecycle or access"}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee purpose EMPLOYEE_ID helping".to_owned(),
        ),
        "boss employee plan" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"plan":{"type":"plan id, planning-session id, or plans/<file>.md; null clears the tag","optional":true},"item":{"type":"work item UUID inside the plan; null drops to unallocated","optional":true}}}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee plan EMPLOYEE_ID --json '{\"plan\":\"plans/session.md\"}'".to_owned(),
        ),
        "boss employee persona" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"PERSONA":{"positional":true,"type":"exact visible persona name or UUID — an employee role layered on the Employee base (a shipped specialist or custom persona)","requiredUnless":"--clear"},"--clear":{"type":"boolean","requiredUnless":"PERSONA","notes":"drops the employee to the canonical Employee base alone"}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee persona EMPLOYEE_ID Researcher".to_owned(),
        ),
        "boss employee workspace" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"workspace":{"required":true,"enum":["local","worktree"]},"baseBranch":{"requiredWhen":"workspace=worktree"}}}}),
            json!({"json":{"type":"saved","stateChange":"employee resumes in the selected workspace"}}),
            "goddard-agent boss employee workspace EMPLOYEE_ID --json-file workspace.json".to_owned(),
        ),
        "boss employee resources" => (
            json!({"EMPLOYEE_ID":{"positional":true,"required":true,"type":"UUID, number or Name#number"},"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"exclusive":{"type":"string[]; ios:<UDID>, android:<AVD>, and linux:<name> keys are resident devices","default":[]},"resident_devices":{"type":"integer; must equal the number of ios:/android:/linux: exclusive keys","default":0},"native_builds":{"type":"integer","default":0},"desktop_input":{"type":"integer","default":0}}}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss employee resources EMPLOYEE_ID --json-file resources.json".to_owned(),
        ),
        "boss persona list" => (
            json!({}),
            json!({"json":"array of visible BossPersona records: id, name, markdown, pinnedFiles, permissions, and optional icon"}),
            "goddard-agent boss persona list".to_owned(),
        ),
        "boss persona show" => (
            json!({"ID|NAME":{"positional":true,"required":true,"type":"exact persona UUID or name"}}),
            json!({"json":"array containing the single matching BossPersona record"}),
            "goddard-agent boss persona show Reviewer".to_owned(),
        ),
        "boss script" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"accepts":"literal Rhai source; --file accepts PATH or - for stdin","maxBytes":262144,"scope":"fresh per invocation"}}),
            json!({"json":{"type":"eval","value":"Rhai return value (null for unit)","output":"captured print/debug output"}}),
            "goddard-agent boss script --file script.rhai".to_owned(),
        ),
        "boss file write" => (
            json!({"PATH":{"positional":true,"required":true,"type":"Boss-files relative path"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 content; an empty file clears content"}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss file write plans/auth.md --file auth.md".to_owned(),
        ),
        "boss file list" => (
            json!({"PATH":{"positional":true,"optional":true,"default":"Boss files root","type":"Boss-files relative directory path"}}),
            json!({"json":{"type":"files","files":"array of {path: string, directory: boolean}"}}),
            "goddard-agent boss file list plans".to_owned(),
        ),
        "boss file read" => (
            json!({"PATH":{"positional":true,"required":true,"type":"Boss-files relative path"}}),
            json!({"json":{"type":"file","path":"resolved relative path","content":"UTF-8 file contents"}}),
            "goddard-agent boss file read plans/auth.md".to_owned(),
        ),
        "boss file mkdir" => (
            json!({"PATH":{"positional":true,"required":true,"type":"Boss-files relative directory path"}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss file mkdir plans/archive".to_owned(),
        ),
        "boss persona delete" => (
            json!({"PERSONA_ID":{"positional":true,"required":true,"type":"persona UUID"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss persona delete PERSONA_ID".to_owned(),
        ),
        "boss persona upsert" => (
            json!({"forms":"Use either --name with --text|--file or one --json|--json-file configuration; do not combine forms","--new|--id":{"required":"exactly one; --new creates with a daemon-assigned UUID"},"--name":{"requiredUnless":"--json|--json-file"},"--text|--file":{"requiredUnless":"--json|--json-file","exactlyOne":true,"type":"persona Markdown"},"--json|--json-file":{"requiredUnless":"--name and --text|--file","exactlyOne":true,"object":{"name":{"required":true,"type":"string"},"markdown":{"required":true,"type":"string"},"pinnedFiles":{"type":"string[]","default":[]},"permissions":{"default":"empty grants","fields":{"bucketIds":"string[] of existing Boss-created buckets","integrationIds":"string[]","summonEmployees":"boolean","computerUse":"boolean"}},"defaultPurpose":{"enum":["building","helping"],"nullable":true,"optional":"omitted preserves on update; null clears"},"icon":{"enum":employee_icons,"nullable":true,"optional":"omitted preserves on update; null clears"}}}}),
            json!({"json":{"type":"state","state":"updated BossState including the persona record"},"notes":"editing a canonical default keeps the text beneath the latest shipped base — submissions without the base prefix save whole as the appended customization"}),
            "goddard-agent boss persona upsert --new --name Reviewer --file persona.md".to_owned(),
        ),
        "boss persona defaults" => (
            json!({}),
            json!({"json":{"type":"personaDefaults","defaults":"one record per canonical role: shipped text and revision, saved provenance (starting/reviewed/seen revisions), the preserved customization appended beneath the base, untouched/latest/updatePending flags, diffs, undo and proposal state"}}),
            "goddard-agent boss persona defaults".to_owned(),
        ),
        "boss persona reset" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss persona reset employee".to_owned(),
        ),
        "boss persona undo" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss persona undo boss".to_owned(),
        ),
        "boss persona keep" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"}}),
            json!({"json":{"type":"state","state":"updated BossState"},"notes":"human-only — keeps the current instructions and marks the latest shipped revision reviewed"}),
            "goddard-agent boss persona keep employee".to_owned(),
        ),
        "boss persona propose" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"},"--text|--file":{"required":true,"exactlyOne":true,"type":"complete proposed persona Markdown"}}),
            json!({"json":{"type":"state","state":"updated BossState"},"notes":"stores a proposed update for human review; does not change saved instructions"}),
            "goddard-agent boss persona propose employee --file merged-persona.md".to_owned(),
        ),
        "boss persona adopt" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"},"--text|--file":{"required":true,"exactlyOne":true,"type":"approved persona Markdown"}}),
            json!({"json":{"type":"state","state":"updated BossState"},"notes":"human-only — writes the reviewed result; fails when saved instructions changed since the proposal baseline"}),
            "goddard-agent boss persona adopt employee --file approved-persona.md".to_owned(),
        ),
        "boss persona dismiss-proposal" => (
            json!({"ROLE":{"positional":true,"required":true,"type":"canonical default role — boss, employee, researcher, feature-developer, bug-investigator, or verifier"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss persona dismiss-proposal boss".to_owned(),
        ),
        "boss memory buckets" => (
            json!({}),
            json!({"json":{"type":"memory","buckets":"bucket names and purposes visible to this caller; contents are not loaded"}}),
            "goddard-agent boss memory buckets".to_owned(),
        ),
        "boss memory create" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"name":{"required":true},"purpose":{"optional":true}}}}),
            json!({"json":{"type":"memory","buckets":"created bucket metadata"}}),
            "goddard-agent boss memory create --json '{\"name\":\"Decision context\",\"purpose\":\"Concise rationale costly to rediscover\"}'".to_owned(),
        ),
        "boss memory overview" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use the caller's project bucket","type":"named bucket ID"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","overview":"bounded summaries and recent original notes","compression":"optional agent-written summary request"}}),
            "goddard-agent boss memory overview --project octane".to_owned(),
        ),
        "boss memory record" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"bucket":{"optional":"bucket id; omit with project or to use the caller's project bucket"},"project":{"optional":true,"type":"registered project name/id or absolute project root"},"kind":{"required":true,"enum":["fact","observation","question"]},"text":{"required":true,"notes":waku_protocol::boss::MEMORY_RECORDING_GUIDANCE},"retryKey":{"required":true}}},"--project":{"optional":true,"type":"registered project name/id or absolute project root; injected as the payload's project"}}),
            json!({"json":{"type":"memory","proposal":"not saved: exact proposed text, reconsideration instructions, proposal id and confirm command; expires after ten minutes or daemon restart"}}),
            "goddard-agent boss memory record --project octane --json-file note.json".to_owned(),
        ),
        "boss memory confirm" => (
            json!({"PROPOSAL_ID":{"positional":true,"required":true,"type":"UUID returned by record to this caller; fixes exact text and bucket"}}),
            json!({"json":{"type":"memory","recorded":"confirmed original note","compression":"optional agent-written summary request"}}),
            "goddard-agent boss memory confirm PROPOSAL_ID".to_owned(),
        ),
        "boss memory summary" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"bucket":{"optional":"bucket id; omit with project or to use the caller's project bucket"},"project":{"optional":true,"type":"registered project name/id or absolute project root"},"start":{"required":true,"type":"integer note index"},"end":{"required":true,"type":"integer note index"},"text":{"required":true,"type":"agent-written summary"}}},"--project":{"optional":true,"type":"registered project name/id or absolute project root; injected as the payload's project"}}),
            json!({"json":{"type":"memory","compression":"next summary request, if one is ready"}}),
            "goddard-agent boss memory summary --json-file summary.json".to_owned(),
        ),
        "boss memory scan" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use the caller's project bucket","type":"named bucket ID"},"QUERY":{"positional":true,"required":true,"type":"literal search in original notes"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","notes":"matching original notes"}}),
            "goddard-agent boss memory scan --project octane authentication".to_owned(),
        ),
        "boss memory zoom" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use the caller's project bucket","type":"named bucket ID"},"START":{"positional":true,"required":true,"type":"first note index"},"END":{"positional":true,"required":true,"type":"last note index"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","notes":"two child summaries or the original note"}}),
            "goddard-agent boss memory zoom --project octane 1 8".to_owned(),
        ),
        "boss memory retract" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use the caller's project bucket","type":"named bucket ID"},"NOTE_ID":{"positional":true,"required":true,"type":"note id to remove from the bucket"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","retracted":"removed original note"}}),
            "goddard-agent boss memory retract --project octane 3-a1b2c3".to_owned(),
        ),
        "boss memory migrate" => (
            json!({"BUCKET":{"positional":true,"required":true,"type":"existing named bucket ID"},"SOURCE":{"positional":true,"required":true,"type":"'boss' or absolute project root"},"--dry-run":{"type":"boolean","default":true,"notes":"false is human-only; agents must propose and confirm individual notes; source files are never modified"}}),
            json!({"json":{"type":"memory","migration":{"dryRun":"candidate list when true; imported count when false","candidates":"inspectable source paths and original note text"}}}),
            "goddard-agent boss memory migrate project-abc boss".to_owned(),
        ),
        "memory buckets" => (
            json!({}),
            json!({"json":{"type":"memory","buckets":"bucket names and purposes visible to this caller; contents are not loaded"}}),
            "goddard-agent memory buckets".to_owned(),
        ),
        "memory overview" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use this session's project bucket","type":"named bucket ID"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","overview":"bounded summaries and recent original notes","compression":"optional agent-written summary request"}}),
            "goddard-agent memory overview".to_owned(),
        ),
        "memory record" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"bucket":{"optional":"bucket id; omit with project or to use this session's project bucket"},"project":{"optional":true,"type":"registered project name/id or absolute project root"},"kind":{"required":true,"enum":["fact","observation","question"]},"text":{"required":true,"notes":waku_protocol::boss::MEMORY_RECORDING_GUIDANCE},"retryKey":{"required":true}}},"--project":{"optional":true,"type":"registered project name/id or absolute project root; injected as the payload's project"}}),
            json!({"json":{"type":"memory","proposal":"not saved: exact proposed text, reconsideration instructions, proposal id and confirm command; expires after ten minutes or daemon restart"}}),
            "goddard-agent memory record --json-file note.json".to_owned(),
        ),
        "memory confirm" => (
            json!({"PROPOSAL_ID":{"positional":true,"required":true,"type":"UUID returned by record to this caller; fixes exact text and bucket"}}),
            json!({"json":{"type":"memory","recorded":"confirmed original note","compression":"optional agent-written summary request"}}),
            "goddard-agent memory confirm PROPOSAL_ID".to_owned(),
        ),
        "memory summary" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"bucket":{"optional":"bucket id; omit with project or to use this session's project bucket"},"project":{"optional":true,"type":"registered project name/id or absolute project root"},"start":{"required":true,"type":"integer note index"},"end":{"required":true,"type":"integer note index"},"text":{"required":true,"type":"agent-written summary"}}},"--project":{"optional":true,"type":"registered project name/id or absolute project root; injected as the payload's project"}}),
            json!({"json":{"type":"memory","compression":"next summary request, if one is ready"}}),
            "goddard-agent memory summary --json-file summary.json".to_owned(),
        ),
        "memory scan" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use this session's project bucket","type":"named bucket ID"},"QUERY":{"positional":true,"required":true,"type":"literal search in original notes"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","notes":"matching original notes"}}),
            "goddard-agent memory scan authentication".to_owned(),
        ),
        "memory zoom" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use this session's project bucket","type":"named bucket ID"},"START":{"positional":true,"required":true,"type":"first note index"},"END":{"positional":true,"required":true,"type":"last note index"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","notes":"two child summaries or the original note"}}),
            "goddard-agent memory zoom 1 8".to_owned(),
        ),
        "memory retract" => (
            json!({"BUCKET":{"positional":true,"required":"optional — omit with --project or to use this session's project bucket","type":"named bucket ID"},"NOTE_ID":{"positional":true,"required":true,"type":"note id to remove from the bucket"},"--project":{"optional":true,"type":"registered project name/id or absolute project root; resolves to the project's shared bucket"}}),
            json!({"json":{"type":"memory","retracted":"removed original note"}}),
            "goddard-agent memory retract 3-a1b2c3".to_owned(),
        ),
        "boss plan create" => (
            json!({"--title":{"required":true,"type":"plan display title"},"--plan-file":{"required":true,"type":"relative path under plans/"},"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 planning brief"},"--provider":{"enum":providers,"optional":true,"default":"codex"},"--model":{"type":"provider model ID","optional":true,"default":"gpt-6.1-sol on codex"},"--effort":{"type":"provider effort ID","optional":true,"default":"medium"}}),
            json!({"json":{"type":"session","session":"planning AgentSession","project":"Boss planning Project"}}),
            "goddard-agent boss plan create --title 'Session redesign' --plan-file session.md --file brief.md".to_owned(),
        ),
        "boss plan finalize" => (
            json!({"PLAN_FILE":{"positional":true,"optional":true,"type":"relative plan path; omitted selects the active plan"},"--items":{"type":"JSON string array","optional":true,"notes":"the approved doc's ordered course of work — seeds the plan's work breakdown"}}),
            json!({"json":{"type":"planFinalized","sessionId":"planning session UUID","planFile":"frozen path under memory/","finalizedAt":"Unix timestamp"}}),
            "goddard-agent boss plan finalize plans/session.md --items '[\"Probe\",\"Verify\"]'".to_owned(),
        ),
        "boss plan items" => (
            json!({"PLAN":{"positional":true,"required":true,"type":"plan id, planning-session id, or plans/<file>.md"},"--json|--json-file":{"required":true,"exactlyOne":true,"type":"ordered item list; entries {\"id\": UUID, \"title\": string} rename/reorder, {\"title\": string} appends, omitted items are dropped"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss plan items plans/session.md --json-file items.json".to_owned(),
        ),
        "boss plan item" => (
            json!({"PLAN":{"positional":true,"required":true,"type":"plan id, planning-session id, or plans/<file>.md"},"ITEM_ID":{"positional":true,"required":true,"type":"work item UUID"},"STATE":{"positional":true,"required":true,"enum":["toDo","done","dropped"],"notes":"toDo reopens a done or dropped item"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss plan item plans/session.md ITEM_ID done".to_owned(),
        ),
        "boss plan outcome" => (
            json!({"PLAN":{"positional":true,"required":true,"type":"plan id, planning-session id, or plans/<file>.md"},"OUTCOME":{"positional":true,"required":true,"enum":["completed","abandoned","approved"],"notes":"approved reopens a closed plan"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss plan outcome plans/session.md completed".to_owned(),
        ),
        "boss deliverable publish" => (
            json!({"PATH":{"positional":true,"required":true,"type":"absolute file or directory path","notes":"Publishes to the human-facing Deliverables UI; use only for artifacts the human explicitly or implicitly requested. Internal reports belong in employee transcripts."},"--name":{"type":"optional descriptive title for the human"},"--reference":{"type":"flag; keep a live path instead of copying the file into the daemon's store"}}),
            json!({"json":{"type":"deliverablePublished","deliverable":"the stored BossDeliverable record — id is durable and stable across re-publish","reference":"deliverable:<id> — the artifact-reference form chain results accept"}}),
            "goddard-agent boss deliverable publish /abs/report.md --name Report".to_owned(),
        ),
        "boss deliverable dismiss" => (
            json!({"DELIVERABLE_ID":{"positional":true,"required":true,"type":"UUID"}}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss deliverable dismiss DELIVERABLE_ID".to_owned(),
        ),
        "boss speak" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 speech text"}}),
            json!({"json":{"type":"speak","delivered":"number of client connections notified"}}),
            "goddard-agent boss speak --file briefing.md".to_owned(),
        ),
        "boss report-blocker" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"raw UTF-8 blocker message"},"role":"employee only","description":"Report only when you cannot proceed without supervisor or human action: permission denials, missing external state, destructive ambiguity, or genuine product-intent questions after checking repository conventions. Fix recoverable check failures yourself (wrong flags, missing dependencies, flaky retries); resolve style and approach choices from existing code and docs. Put useful non-blocking findings in your finish report. This interrupts your supervisor."}),
            json!({"json":{"type":"saved"}}),
            "goddard-agent boss report-blocker --text 'Blocked: permission denied; supervisor approval required.'".to_owned(),
        ),
        "boss open" => (
            json!({"--provider":{"required":true,"enum":providers},"--model":{"optional":true,"type":"provider model ID"},"--mode":{"enum":["ask","autoAcceptEdits","auto","fullAccess"],"default":"autoAcceptEdits"},"role":"human only"}),
            json!({"json":{"type":"session","session":"Boss AgentSession","project":"Boss Project"}}),
            "goddard-agent boss open --provider codex".to_owned(),
        ),
        "boss browse" => (
            json!({"URL":{"positional":true,"required":true,"type":"http or https URL"}}),
            json!({"json":{"type":"browse","sessionId":"Boss session UUID","url":"opened URL","title":"optional page title"}}),
            "goddard-agent boss browse https://example.com".to_owned(),
        ),
        "boss terminal" => (
            json!({"--title":{"required":true,"type":"terminal tab title"},"--cwd":{"type":"working directory","default":"current directory"},"--file":{"type":"path to UTF-8 startup script","optional":true,"specialPath":"- is read as a literal filename, not stdin"},"role":"Boss only"}),
            json!({"json":{"type":"terminalRequested","title":"terminal tab title","cwd":"working directory"}}),
            "goddard-agent boss terminal --title 'Build log' --cwd /abs/project --file ./watch.sh".to_owned(),
        ),
        "boss rename" => (
            json!({"NAME":{"positional":true,"required":true,"type":"Boss display name"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss rename 'Release assistant'".to_owned(),
        ),
        "boss avatar regenerate" => (
            json!({"EMPLOYEE_ID":{"positional":true,"optional":true,"type":"UUID; omitted regenerates the Boss avatar"}}),
            json!({"json":{"type":"state","state":"updated BossState"}}),
            "goddard-agent boss avatar regenerate EMPLOYEE_ID".to_owned(),
        ),
        "boss automation list" => (
            json!({}),
            json!({"json":{"type":"automations","state":{"automations":"Automation[]","runs":"AutomationRun[]"}}}),
            "goddard-agent boss automation list".to_owned(),
        ),
        "boss automation create" | "boss automation update" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"id":{"type":"UUID","requiredWhen":"boss automation update","optionalWhen":"boss automation create"},"name":{"required":true},"prompt":{"required":true},"provider":{"required":true,"enum":providers},"model":{"optional":true},"projectPath":{"required":true,"type":"absolute path"},"workspace":{"enum":["local","worktree","existing"],"default":"local"},"baseBranch":{"requiredWhen":"workspace=worktree"},"sessionId":{"requiredWhen":"workspace=existing"},"schedule":{"optional":true,"discriminator":"kind","variants":{"hourly":{"minute":"0..59"},"daily":{"hour":"0..23","minute":"0..59"},"weekdays":{"hour":"0..23","minute":"0..59"},"weekly":{"dayOfWeek":"0..6, Sunday=0","hour":"0..23","minute":"0..59"},"cron":{"expression":"cron expression"}}},"webhook":{"type":"boolean","default":false},"timezone":{"type":"IANA time zone","optional":true},"enabled":{"type":"boolean","default":false},"precheck":{"optional":true,"fields":{"command":"shell command","timeoutSeconds":{"type":"integer","default":60}}},"missedRunGraceMinutes":{"type":"integer","optional":true},"reuseSession":{"type":"boolean","default":false}}}}),
            json!({"json":{"type":"automations","state":{"automations":"updated Automation[]","runs":"AutomationRun[]"}}}),
            format!("goddard-agent {path} --json-file automation.json"),
        ),
        "boss automation delete" | "boss automation pause" | "boss automation resume" => (
            json!({"AUTOMATION_ID":{"positional":true,"required":true,"type":"UUID"}}),
            json!({"json":{"type":"automations","state":"updated AutomationsState"}}),
            format!("goddard-agent {path} AUTOMATION_ID"),
        ),
        "boss resource-policy show" => (
            json!({}),
            json!({"json":{"type":"state","state":{"resourcePolicy":"BossResourcePolicy"}}}),
            "goddard-agent boss resource-policy show".to_owned(),
        ),
        "boss resource-policy set" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"expectedRevision":{"required":true,"type":"current policy revision"},"modelLimits":{"required":true,"items":{"provider":{"required":true,"enum":providers},"model":{"required":true,"type":"provider model ID"},"liveLimit":{"required":true,"type":"integer >= 0"},"hardCap":{"required":true,"type":"integer >= liveLimit"}}},"host":{"optional":true,"fields":{"resident_devices":"integer","native_builds":"integer","desktop_input":"integer"}}}}}),
            json!({"json":{"type":"resourcePolicySet","policy":"accepted BossResourcePolicy with new revision"}}),
            "goddard-agent boss resource-policy set --json-file policy.json".to_owned(),
        ),
        "computer js" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"raw JavaScript source; --file - reads stdin","maxBytes":1048576},"--timeout-ms":{"type":"unsigned integer milliseconds","optional":true,"notes":"Daemon runtime supplies the default and enforces its time budget"},"--title":{"type":"string","optional":true}}),
            json!({"json":"Computer Use result object; failures carry isError=true and an error description"}),
            "goddard-agent computer js --text 'jsRepl.write(1 + 1)'".to_owned(),
        ),
        "computer run" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"maxBytes":65536,"object":{"url":{"required":true,"type":"HTTP(S) URL"},"goal":{"required":true,"type":"nonempty string"},"values":{"type":"object of string values","default":{}},"verify":{"optional":true,"object":{"urlContains":{"type":"string","optional":true},"textContains":{"type":"string[]","default":[]},"fields":{"type":"object of string values","default":{}}}},"maxActions":{"type":"integer","minimum":1,"maximum":32,"default":12},"timeoutMs":{"type":"integer","minimum":1,"maximum":120000,"default":60000}}}}),
            json!({"json":{"status":"verified|not_verified|needs_input|needs_parent|stopped|cancelled|unavailable","reason":"completion or stop reason","actions":"bounded action history","checks":"verification details when requested","fields":"required unsupplied input names for needs_input","page":"redacted page summary or null","cleanup":"ended|incomplete when a browser session was started"}}),
            "goddard-agent computer run --json-file request.json".to_owned(),
        ),
        "computer reset" => (
            json!({}),
            json!({"json":{"ok":true}}),
            "goddard-agent computer reset".to_owned(),
        ),
        "resource acquire" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"resources":{"required":true,"fields":{"exclusive":{"type":"string[]; ios:<UDID>, android:<AVD>, and linux:<name> keys are resident devices","default":[]},"resident_devices":{"type":"integer; must equal the number of ios:/android:/linux: exclusive keys","default":0},"native_builds":{"type":"integer","default":0},"desktop_input":{"type":"integer","default":0}}},"purpose":{"required":true,"type":"string"},"wait_seconds":{"type":"integer 0..86400","default":600},"parent":{"type":"reservation UUID","optional":true}}}}),
            json!({"json":{"id":"reservation UUID","borrowed":"whether an enclosing reservation was reused"}}),
            "goddard-agent resource acquire --json '{\"resources\":{\"native_builds\":1},\"purpose\":\"native build\"}'".to_owned(),
        ),
        "resource run" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"resources":{"required":true,"type":"ResourceSet; exclusive string[] and resident_devices/native_builds/desktop_input unsigned counts, each default 0 — ios:<UDID>/android:<AVD>/linux:<name> exclusive keys are resident devices and must equal the resident_devices count"},"purpose":{"required":true,"type":"string"},"wait_seconds":{"type":"integer 0..86400","default":600},"parent":{"type":"reservation UUID","optional":true}}},"--":{"required":true,"type":"terminates reservation input; followed by executable and arguments"},"COMMAND":{"required":true,"type":"executable and arguments"}}),
            json!({"stdout":"subprocess stdout, passed through","stderr":"subprocess stderr, passed through","exitStatus":"subprocess exit code; reservation stays held until the turn ends, or until command completion outside a turn"}),
            "goddard-agent resource run --json '{\"resources\":{\"native_builds\":1},\"purpose\":\"native build\"}' -- mbx build".to_owned(),
        ),
        "resource release" | "resource cancel" => (
            json!({"RESERVATION_ID":{"positional":true,"required":true,"type":"reservation UUID owned by this task"}}),
            json!({"json":"ResourceStatus snapshot after release or cancellation; live owned workloads/devices retain capacity until stopped"}),
            format!("goddard-agent {path} RESERVATION_ID"),
        ),
        "resource status" => (
            json!({}),
            json!({"json":{"policy":"ResourcePolicy","reservations":"Reservation[]","external_devices":"string[]","observation_errors":"string[]","request_id":"optional UUID","borrowed":"boolean"}}),
            "goddard-agent resource status".to_owned(),
        ),
        "command list" => (
            json!({}),
            json!({"json":"CustomCommand[]"}),
            "goddard-agent command list".to_owned(),
        ),
        "command upsert" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"object":{"id":{"type":"UUID","optional":"omit to create"},"name":{"type":"string","optional":true},"icon":{"enum":command_icons,"default":"terminal"},"shell":{"type":"shell path","optional":true},"script":{"required":true,"type":"shell script"},"close_on_success":{"type":"boolean","default":false}}}}),
            json!({"json":"updated CustomCommand[]"}),
            "goddard-agent command upsert --json '{\"name\":\"Check\",\"script\":\"mbx check -p waku-agent\"}'".to_owned(),
        ),
        "command remove" => (
            json!({"--id|--name":{"required":true,"exactlyOne":true,"type":"saved command UUID or exact name"}}),
            json!({"json":"updated CustomCommand[]"}),
            "goddard-agent command remove --name Check".to_owned(),
        ),
        "land" => (
            json!({"--merge":{"optional":true,"description":"Merge if the base advanced during conflict resolution"}}),
            json!({"json":"LandOutcome; conflicts return a nonzero exit status"}),
            "goddard-agent land".to_owned(),
        ),
        "merge submit" => (
            json!({}),
            json!({"json":{"landed":"true after the worktree is rebased, verified, and landed","sha":"landed commit SHA"}}),
            "goddard-agent merge submit".to_owned(),
        ),
        "scratch" => (
            json!({"NAME":{"positional":true,"optional":true,"type":"folder name, 1–64 of [A-Za-z0-9._-]; omitted selects the task's scratch root"},"--name":{"optional":true,"type":"same as positional NAME"},"description":"Returns the absolute path of a daemon-owned folder that survives machine restarts and is deleted when this task is archived or removed. Contents are reproducible by contract — the daemon drops them without the worktree's uncommitted-work check, so keep anything worth keeping in git. Reclaim Disk Space may also delete an idle task's pool."}),
            json!({"json":{"path":"absolute scratch directory path"}}),
            "goddard-agent scratch fixtures".to_owned(),
        ),
        "scratch list" => (
            json!({}),
            json!({"json":{"path":"this task's scratch pool root","entries":"named scratch folders that already exist"}}),
            "goddard-agent scratch list".to_owned(),
        ),
        "terminal open" => (
            json!({}),
            json!({"json":{"ok":"true when the display request is accepted"}}),
            "goddard-agent terminal open".to_owned(),
        ),
        "wireframe" => (
            json!({"PATH":{"positional":true,"required":true,"type":"workspace-relative .wireframe.html or .wireframe.json file"},"description":"Save task wireframes under temp/wireframes/ by default. Only commit them if the user explicitly asks to version them. Validate the document and request a right-panel preview. HTML previews use the active Goddard theme on macOS and Windows. Requires Settings → Experiments → Wireframes. See formatGuide for authoring and anchored comments."}),
            json!({"accepted":{"ok":true},"meaning":"document validated and preview request broadcast; does not confirm a client opened it"}),
            "goddard-agent wireframe temp/wireframes/main.wireframe.json".to_owned(),
        ),
        "wireframe comment add" => (
            json!({"PATH":{"positional":true,"required":true,"type":"workspace-relative .wireframe.html file"},"--screen":{"required":true,"type":"stable screen ID"},"--anchor":{"type":"stable element ID; omit for screen-level comment"},"--text|--file":{"required":true,"exactlyOne":true,"type":"plain text or file path; - reads stdin"},"--idempotency-key":{"required":true,"type":"stable retry key, 1–128 bytes"}}),
            json!({"json":"WireframeCommentsPage; author is the authenticated agent; discussion persists independently of HTML"}),
            "goddard-agent wireframe comment add temp/wireframes/main.wireframe.html --screen tasks --anchor sidebar --idempotency-key sidebar-v1 --text 'Keep navigation visible.'".to_owned(),
        ),
        "wireframe comment reply" => (
            json!({"PATH":{"positional":true,"required":true,"type":"workspace-relative .wireframe.html file"},"--thread":{"required":true,"type":"thread UUID"},"--text|--file":{"required":true,"exactlyOne":true,"type":"plain text or file path; - reads stdin"},"--idempotency-key":{"required":true,"type":"stable retry key, 1–128 bytes"}}),
            json!({"json":"WireframeCommentsPage; replies append without replacing earlier comments"}),
            "goddard-agent wireframe comment reply temp/wireframes/main.wireframe.html --thread THREAD_UUID --idempotency-key answer-v1 --text 'The sidebar stays fixed.'".to_owned(),
        ),
        "wireframe comment read" => (
            json!({"PATH":{"positional":true,"required":true,"type":"workspace-relative .wireframe.html file"},"--thread":{"required":true,"type":"thread UUID"}}),
            json!({"json":"WireframeCommentsPage containing the requested thread; does not change the user's unread state"}),
            "goddard-agent wireframe comment read temp/wireframes/main.wireframe.html --thread THREAD_UUID".to_owned(),
        ),
        "wireframe comment list" => (
            json!({"PATH":{"positional":true,"required":true,"type":"workspace-relative .wireframe.html file"},"--offset":{"type":"unsigned page offset","default":0}}),
            json!({"json":"WireframeCommentsPage; follow nextOffset until null"}),
            "goddard-agent wireframe comment list temp/wireframes/main.wireframe.html".to_owned(),
        ),
        "rename" => (
            json!({"TITLE":{"positional":true,"required":true,"type":"this task's new title; inspect read first and preserve its unique purpose"}}),
            json!({"accepted":{"ok":true},"approvalRequired":"AgentAskOutcome; waits for human approval unless standing permission exists"}),
            "goddard-agent rename 'Implement CLI discovery'".to_owned(),
        ),
        "archive" => (
            json!({"TASK_ID...":{"positional":true,"required":true,"type":"one or more accessible task UUIDs"},"--reason":{"type":"human-readable reason","optional":true}}),
            json!({"accepted":{"ok":true},"approvalRequired":"AgentAskOutcome; waits for human approval before archiving"}),
            "goddard-agent archive TASK_UUID --reason 'Work is complete'".to_owned(),
        ),
        "ask" => (
            json!({"--json|--json-file":{"required":true,"exactlyOne":true,"type":"question array or {questions: [...]} object","question":{"id":"optional string","header":"required short label","question":"required prompt","options":"optional array of {label, description?}","multiSelect":"boolean, default false"}}}),
            json!({"json":"AgentAskOutcome tagged object: type=answers with answers[], type=clarified with content, or type=cancelled"}),
            "goddard-agent ask --json '{\"questions\":[{\"header\":\"Deploy\",\"question\":\"Which environment?\",\"options\":[{\"label\":\"Staging\"}]}]}'".to_owned(),
        ),
        "models" => (
            json!({}),
            json!({"json":{"options":"provider/model options with supported reasoning efforts"}}),
            "goddard-agent models".to_owned(),
        ),
        "map" => (
            json!({"--text|--file":{"required":true,"exactlyOne":true,"type":"literal UTF-8 question"},"--path":{"type":"workspace-relative scope","optional":true},"--intent":{"enum":["locate","understand","change"],"default":"understand"},"--anchors":{"type":"JSON string array","optional":true},"--known-paths":{"type":"JSON path array","optional":true},"--max-tokens":{"type":"integer","minimum":64,"maximum":4096,"optional":true}}),
            json!({"text":"Ranked source context followed by a compact map status footer (default, including pipes)","json":"AgentProjectMapResult with ranked source locations and map status; select with --output json"}),
            "goddard-agent map --text 'What controls session expiry?'".to_owned(),
        ),
        path if path.starts_with("workspace ") => workspace::contract(path),
        _ => unreachable!("missing input schema for executable leaf `{path}`"),
    };
    let mut help = format!(
        "{example}; output defaults to readable text, including when piped; --output json selects structured output."
    );
    if let Some(description) = inputs
        .get("description")
        .and_then(serde_json::Value::as_str)
    {
        help.push(' ');
        help.push_str(description);
    }
    let mut leaf = boss_contract::enrich_leaf(
        path,
        json!({"command":path,"help":help,"inputs":inputs,"outputs":output,"example":example,"globalOptions":["--help","--schema","--output text|json"]}),
    );
    if path == "wireframe" {
        leaf["formatGuide"] = json!(help::WIREFRAME_GUIDE);
    }
    if path == "computer js" {
        leaf["inputs"].as_object_mut().unwrap().remove("JSON");
    }
    leaf
}

fn schema() -> serde_json::Value {
    let paths = [
        "create",
        "prompt",
        "steer-supervisor",
        "read",
        "search",
        "history search",
        "map",
        "workspace files",
        "workspace grep",
        "workspace read",
        "workspace status",
        "workspace diff",
        "terminal open",
        "wireframe",
        "wireframe comment add",
        "wireframe comment list",
        "wireframe comment read",
        "wireframe comment reply",
        "rename",
        "archive",
        "ask",
        "models",
        "boss assist",
        "boss act",
        "boss prompt",
        "boss steer",
        "boss inspect",
        "boss spawn assistant",
        "boss spawn actor",
        "boss search",
        "boss outcome",
        "boss employee access",
        "boss transcript",
        "boss roster",
        "boss chain",
        "boss projects list",
        "boss projects resolve",
        "boss view",
        "boss context",
        "boss counsel view",
        "boss counsel propose",
        "boss counsel handoff",
        "boss counsel complete",
        "boss instructions list",
        "boss instructions show",
        "boss instructions pin",
        "boss instructions edit",
        "boss instructions activate",
        "boss instructions retire",
        "boss stop",
        "boss resume",
        "boss employee rename",
        "boss employee icon",
        "boss employee model",
        "boss employee permissions",
        "boss employee plan",
        "boss employee purpose",
        "boss employee persona",
        "boss employee workspace",
        "boss employee resources",
        "boss persona list",
        "boss persona show",
        "boss persona upsert",
        "boss persona delete",
        "boss persona defaults",
        "boss persona reset",
        "boss persona undo",
        "boss persona keep",
        "boss persona propose",
        "boss persona adopt",
        "boss persona dismiss-proposal",
        "boss file list",
        "boss file read",
        "boss file write",
        "boss file mkdir",
        "boss memory buckets",
        "boss memory create",
        "boss memory overview",
        "boss memory record",
        "boss memory confirm",
        "boss memory summary",
        "boss memory scan",
        "boss memory zoom",
        "boss memory retract",
        "boss memory migrate",
        "memory buckets",
        "memory overview",
        "memory record",
        "memory confirm",
        "memory summary",
        "memory scan",
        "memory zoom",
        "memory retract",
        "boss plan create",
        "boss plan finalize",
        "boss plan items",
        "boss plan item",
        "boss plan outcome",
        "boss deliverable publish",
        "boss deliverable dismiss",
        "boss speak",
        "boss automation list",
        "boss automation create",
        "boss automation update",
        "boss automation delete",
        "boss automation pause",
        "boss automation resume",
        "boss resource-policy show",
        "boss resource-policy set",
        "boss open",
        "boss browse",
        "boss terminal",
        "boss rename",
        "boss avatar regenerate",
        "boss report-blocker",
        "boss script",
        "computer js",
        "computer run",
        "computer reset",
        "resource acquire",
        "resource run",
        "resource release",
        "resource cancel",
        "resource status",
        "command list",
        "command upsert",
        "command remove",
        "land",
        "merge submit",
        "scratch",
        "scratch list",
    ];
    let commands = paths
        .into_iter()
        .map(|path| (path.to_owned(), leaf_schema(path)))
        .collect::<serde_json::Map<_, _>>();
    json!({
        "commands": commands,
        "contractFormat": "goddard-agent.command-contract",
        "contractVersion": 1,
        "usage_contract": "Use create or prompt only when the human explicitly asked. There is no per-call approval gate. Every leaf supports local help and schema discovery. Rich configuration stays in command-specific JSON; raw content uses --text or --file."
    })
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePayload {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    project: PathBuf,
    workspace: AgentWorkspaceArg,
    #[serde(default)]
    base_branch: Option<String>,
    prompt: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    service_tier: Option<String>,
    #[serde(default)]
    context_window: Option<String>,
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptPayload {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    prompt: String,
    #[serde(default)]
    delivery: DeliveryArg,
}

// `read` — a transcript, not the task. With neither address field the
// daemon reads the caller's own task.
#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadPayload {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    /// Restrict the answer to one turn's entries, by its 1-based turn
    /// number.
    #[serde(default)]
    turn: Option<usize>,
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchPayload {
    query: String,
    /// Restrict matches to each task's last N turns.
    #[serde(default)]
    last_turns: Option<usize>,
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectMapPayload {
    query: String,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    max_tokens: Option<usize>,
    #[serde(default)]
    intent: ProjectMapIntent,
    #[serde(default)]
    anchors: Vec<String>,
    #[serde(default)]
    known_paths: Vec<PathBuf>,
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenamePayload {
    title: String,
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivePayload {
    task_ids: Vec<Uuid>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandUpsertPayload {
    #[serde(default)]
    id: Option<Uuid>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<CustomCommandIcon>,
    #[serde(default)]
    shell: Option<String>,
    script: String,
    #[serde(default)]
    close_on_success: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandRemovePayload {
    #[serde(default)]
    id: Option<Uuid>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PersonaUpsertInput {
    #[serde(default, deserialize_with = "deserialize_optional_purpose")]
    default_purpose: Option<Option<waku_protocol::boss::EmployeePurpose>>,
    name: String,
    markdown: String,
    #[serde(default)]
    pinned_files: Vec<String>,
    #[serde(default)]
    permissions: waku_protocol::boss::PersonaPermissions,
    #[serde(default, deserialize_with = "deserialize_optional_icon")]
    icon: Option<Option<CustomCommandIcon>>,
}

fn deserialize_optional_purpose<'de, D>(
    deserializer: D,
) -> Result<Option<Option<waku_protocol::boss::EmployeePurpose>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<waku_protocol::boss::EmployeePurpose>::deserialize(deserializer).map(Some)
}

fn deserialize_optional_icon<'de, D>(
    deserializer: D,
) -> Result<Option<Option<CustomCommandIcon>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<CustomCommandIcon>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AgentWorkspaceArg {
    Local,
    Worktree,
}

#[cfg(test)]
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum DeliveryArg {
    #[default]
    Interrupt,
    Queue,
    Steer,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let message = format!("{error:#}");
            if JSON_OUTPUT.load(Ordering::Relaxed) {
                let mut payload = json!({"error":{"code":"invalid_input","command":"goddard-agent","message":message,"hint":error_hint()}});
                if let Some(contract) =
                    error.downcast_ref::<waku_protocol::boss::PlanContractError>()
                {
                    payload["error"]["code"] = json!("plan_contract");
                    payload["error"]["planFailure"] = json!(contract);
                }
                if let Some(selection) =
                    error.downcast_ref::<waku_protocol::projects::ProjectSelectionError>()
                {
                    payload["error"]["code"] =
                        serde_json::to_value(selection.code).unwrap_or_default();
                    payload["error"]["projectFailure"] = json!(selection);
                }
                std::eprintln!("{}", payload);
            } else {
                eprintln!("goddard-agent: {message}");
            }
            ExitCode::from(2)
        }
    }
}

fn error_hint() -> String {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let contracts = schema();
    let path = contracts["commands"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|path| {
            let parts: Vec<_> = path.split_whitespace().collect();
            args.len() >= parts.len() && parts.iter().zip(&args).all(|(part, arg)| *part == arg)
        })
        .max_by_key(|path| path.len());
    match path {
        Some(path) => format!("Run goddard-agent {path} --help for usage or goddard-agent {path} --schema for the precise contract."),
        None => "Run goddard-agent boss --help for the complete guide or goddard-agent schema for valid command paths.".to_owned(),
    }
}

fn run() -> anyhow::Result<()> {
    let mut raw_args = std::env::args().skip(1).collect::<Vec<_>>();
    if raw_args == ["--build-commit"] {
        println!("{}", option_env!("GODDARD_COMMIT_SHA").unwrap_or("unknown"));
        return Ok(());
    }
    let mut explicit_output = None;
    let mut index = 0;

    while index < raw_args.len() {
        if raw_args[index] == "--" {
            break;
        }
        if raw_args[index] == "--output" {
            if explicit_output.is_some() {
                bail!("--output may be supplied only once");
            }
            let value = raw_args
                .get(index + 1)
                .ok_or_else(|| anyhow!("--output requires text or json"))?;
            if !matches!(value.as_str(), "text" | "json") {
                bail!("--output must be text or json");
            }
            explicit_output = Some(value.clone());
            raw_args.drain(index..=index + 1);
        } else if VALUE_OPTIONS.contains(&raw_args[index].as_str()) {
            index = (index + 2).min(raw_args.len());
        } else {
            index += 1;
        }
    }
    JSON_OUTPUT.store(
        explicit_output.as_deref() == Some("json"),
        Ordering::Relaxed,
    );
    HELP_JSON_OUTPUT.store(
        explicit_output.as_deref() == Some("json"),
        Ordering::Relaxed,
    );
    if raw_args.first().is_some_and(|s| s == "qa") {
        let output = waku_vcs::qa_checks::cli(&std::env::current_dir()?, &raw_args[1..])?;
        if JSON_OUTPUT.load(Ordering::Relaxed) && !output.starts_with('[') {
            println!("{}", json!({"message": output}));
        } else if output == "[]" && !JSON_OUTPUT.load(Ordering::Relaxed) {
            println!("No pending checks.");
        } else {
            println!("{output}");
        }
        return Ok(());
    }
    reject_retired_payloads(&raw_args)?;
    if raw_args.first().is_some_and(|arg| arg == "boss")
        && raw_args.get(1).is_some_and(|arg| arg == "summon")
    {
        bail!(
            "boss summon is retired. Use goddard-agent boss assist for an answer or goddard-agent boss act for outcome work."
        );
    }
    if discovery(&raw_args)? {
        return Ok(());
    }
    let mut arguments = raw_args.into_iter();
    let subcommand = arguments.next().unwrap_or_default();
    match subcommand.as_str() {
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "schema" => {
            println!("{}", serde_json::to_string_pretty(&schema())?);
            Ok(())
        }
        "boss"
            if arguments
                .clone()
                .next()
                .is_some_and(|s| BOSS_ACTIONS.contains(&s.as_str())) =>
        {
            let action = arguments.next().unwrap();
            boss_everyday(&action, arguments.collect())
        }
        "prompt" | "read" | "steer-supervisor" => task_everyday(&subcommand, arguments.collect()),
        "create" => task_create(arguments.collect()),
        "map" => task_map(arguments.collect()),
        "__workspace-mcp" => workspace::serve_mcp(),
        "workspace" => workspace::run(arguments.collect()),
        "search" => task_search(arguments.collect()),
        "history" => {
            let action = arguments.next().unwrap_or_default();
            if action != "search" {
                bail!(
                    "usage: goddard-agent history search --text QUERY \
                     [--project NAME] [--person NAME] [--after DATE] [--before DATE] \
                     [--kind task|employee|boss|plan] [--limit N] [--offset N]"
                );
            }
            let args: Vec<String> = arguments.collect();
            history_search(args)
        }
        "models" => {
            if arguments.next().is_some() {
                bail!("`models` takes no arguments");
            }
            match connect()?.request(request_session_id(), Uuid::nil(), Command::AgentListModels)? {
                ResponsePayload::AgentModelOptions { options } => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({ "options": options }))?
                    );
                    Ok(())
                }
                other => bail!("daemon returned an unexpected response: {other:?}"),
            }
        }
        "memory" => task_memory(arguments.collect()),
        "computer" => computer(arguments.collect()),
        "land" => {
            use waku_protocol::git::{LandOutcome, PullStrategy};
            use waku_protocol::workspace::WorkspaceResult;

            let strategy = match (arguments.next().as_deref(), arguments.next()) {
                (None, None) => PullStrategy::Rebase,
                (Some("--merge"), None) => PullStrategy::Merge,
                _ => bail!("usage: goddard-agent land [--merge]"),
            };
            match connect()?.request_with_timeout(
                request_session_id(),
                Uuid::nil(),
                Command::AgentLand { strategy },
                None,
            )? {
                ResponsePayload::Workspace {
                    result: WorkspaceResult::Land { outcome },
                } => {
                    println!("{}", serde_json::to_string(&outcome)?);
                    if matches!(outcome, LandOutcome::Conflict { .. }) {
                        bail!("landing stopped on conflicts");
                    }
                    Ok(())
                }
                other => bail!("daemon returned an unexpected response: {other:?}"),
            }
        }
        "merge" => {
            if arguments.next().as_deref() != Some("submit") || arguments.next().is_some() {
                bail!("usage: goddard-agent merge submit");
            }
            match connect()?.request_with_timeout(
                request_session_id(),
                Uuid::nil(),
                Command::AgentMergeSubmit,
                None,
            )? {
                ResponsePayload::AgentMergeSubmitted {
                    sha,
                    backup,
                    cleanup_warning,
                } => {
                    let mut result = json!({ "landed": true, "sha": sha });
                    if let Some(backup) = backup {
                        result["backup"] = serde_json::to_value(backup)?;
                    }
                    if let Some(warning) = cleanup_warning {
                        result["cleanupWarning"] = json!(warning);
                    }
                    println!("{result}");
                    Ok(())
                }
                other => bail!("daemon returned an unexpected response: {other:?}"),
            }
        }
        "resource" => resources::command(arguments),
        #[cfg(unix)]
        "__resource_exec" => resources::exec_child(arguments),
        "command" => command_flags(arguments.collect()),
        "scratch" => {
            let operation = scratch_operation(arguments.collect())?;
            let list = matches!(operation, waku_protocol::scratch::ScratchOperation::List);
            match connect()?.request(
                request_session_id(),
                Uuid::nil(),
                Command::AgentScratch { operation },
            )? {
                ResponsePayload::AgentScratch { path, entries } => {
                    let output = if list {
                        json!({ "path": path, "entries": entries })
                    } else {
                        json!({ "path": path })
                    };
                    println!("{}", serde_json::to_string_pretty(&output)?);
                    Ok(())
                }
                other => bail!("daemon returned an unexpected response: {other:?}"),
            }
        }
        "terminal" | "wireframe" | "rename" | "archive" | "ask" => {
            let args: Vec<String> = arguments.collect();
            let command = match subcommand.as_str() {
                "terminal" => {
                    if args.len() != 1 || args[0] != "open" {
                        bail!("usage: goddard-agent terminal open");
                    }
                    Command::AgentOpenTerminal
                }
                "wireframe" => wireframe::command(args)?,
                "rename" => {
                    let (pos, _) = flags(args, &[], true)?;
                    if pos.len() != 1 {
                        bail!(
                            "usage: goddard-agent rename TITLE; inspect goddard-agent read first"
                        );
                    }
                    Command::AgentRenameSelf {
                        title: pos[0].clone(),
                    }
                }
                "archive" => {
                    let (pos, opts) = flags(args, &["reason"], true)?;
                    if pos.is_empty() {
                        bail!("usage: goddard-agent archive TASK_ID... [--reason TEXT]");
                    }
                    Command::AgentProposeArchive {
                        task_ids: pos
                            .iter()
                            .map(|id| id.parse().context("invalid task ID"))
                            .collect::<anyhow::Result<Vec<_>>>()?,
                        reason: opts.get("reason").cloned(),
                    }
                }
                _ => {
                    let (_, opts) = flags(args, &["json", "json-file"], false)?;
                    Command::AgentAsk {
                        questions: ask_questions(&json_input(&opts)?)?,
                    }
                }
            };
            let client = connect()?;
            // `ask`, `archive`, and an ungranted `rename` wait on a human —
            // a clock can't bound that, so they park until the daemon
            // resolves them or the connection drops.
            let response = if matches!(subcommand.as_str(), "ask" | "rename" | "archive") {
                client.request_with_timeout(request_session_id(), Uuid::nil(), command, None)?
            } else {
                client.request(request_session_id(), Uuid::nil(), command)?
            };
            match response {
                ResponsePayload::WireframeComments { page } => {
                    println!("{}", serde_json::to_string_pretty(&page)?);
                }
                ResponsePayload::Boss { result } => {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                }
                ResponsePayload::AgentSessionCreated { session_id } => {
                    println!("{}", serde_json::json!({ "task_id": session_id }));
                }
                ResponsePayload::AgentSessionTranscript { transcript } => {
                    println!("{}", serde_json::to_string_pretty(&transcript)?);
                }
                ResponsePayload::AgentSessionSearch { scope, hits } => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "results": hits,
                            "scope": scope,
                            "session_link_hint": session_link_hint(),
                        }))?
                    );
                }
                ResponsePayload::AgentProjectMap { result } => {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                }
                ResponsePayload::AgentAskResult { outcome } => {
                    println!("{}", serde_json::to_string_pretty(&outcome)?);
                }
                ResponsePayload::Ack => {
                    println!("{}", serde_json::json!({ "ok": true }));
                }
                other => bail!("daemon returned an unexpected response: {other:?}"),
            }
            Ok(())
        }
        "boss" => bail!("unknown Boss operation; run goddard-agent boss --help for valid paths"),
        "" => {
            eprintln!("{USAGE}");
            Err(anyhow!("a subcommand is required"))
        }
        other => Err(anyhow!(
            "unknown subcommand `{other}`; run `goddard-agent --help`"
        )),
    }
}

fn reject_retired_payloads(args: &[String]) -> anyhow::Result<()> {
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "__resource_exec" | "workspace"))
    {
        return Ok(());
    }
    let mut content = false;
    for arg in args {
        if content {
            content = false;
            continue;
        }
        if arg == "--" {
            break;
        }
        if VALUE_OPTIONS.contains(&arg.as_str()) {
            content = true;
            continue;
        }
        if arg.trim_start().starts_with(['{', '[']) || arg == "--stdin" {
            let path = args
                .iter()
                .take_while(|part| {
                    !part.starts_with('-') && !part.trim_start().starts_with(['{', '['])
                })
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            let hint = if path.is_empty() {
                "goddard-agent --help".to_owned()
            } else {
                format!("goddard-agent {path} --help")
            };
            bail!(
                "whole-operation JSON invocation is retired; use command paths, positionals and flags. Run {hint} for canonical usage. Structured data uses documented --json/--json-file inputs; raw content uses --text/--file"
            );
        }
    }
    Ok(())
}

fn command_flags(args: Vec<String>) -> anyhow::Result<()> {
    let (action, rest) = args
        .split_first()
        .ok_or_else(|| anyhow!("run goddard-agent command --help"))?;
    let payload = match action.as_str() {
        "list" => {
            if !rest.is_empty() {
                bail!("command list takes no arguments");
            }
            None
        }
        "upsert" => {
            let (_, opts) = flags(rest.to_vec(), &["json", "json-file"], false)?;
            Some(json_input(&opts)?)
        }
        "remove" => {
            let (_, opts) = flags(rest.to_vec(), &["id", "name"], false)?;
            if opts.contains_key("id") == opts.contains_key("name") {
                bail!("choose exactly one of --id UUID or --name NAME");
            }
            Some(serde_json::to_string(
                &json!({"id":opts.get("id"),"name":opts.get("name")}),
            )?)
        }
        _ => bail!("unknown saved-command operation; run goddard-agent command --help"),
    };
    command(Some(action), payload)
}

/// Parse the small, explicit flag grammar used by the everyday commands.
/// Values are kept verbatim so text read from a file or stdin is never
/// interpreted as shell or JSON syntax.
fn flags(
    args: Vec<String>,
    value_flags: &[&str],
    positional: bool,
) -> anyhow::Result<(Vec<String>, std::collections::BTreeMap<String, String>)> {
    let mut positionals = Vec::new();
    let mut values = std::collections::BTreeMap::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some(key) = arg.strip_prefix("--") {
            if matches!(
                key,
                "all"
                    | "all-projects"
                    | "new"
                    | "clear"
                    | "full"
                    | "reference"
                    | "allow-burst"
                    | "finishes-outcome"
                    | "needs-attention"
                    | "boss-authority"
            ) && value_flags.contains(&key)
            {
                if values.insert(key.to_owned(), String::new()).is_some() {
                    bail!("`--{key}` may be supplied only once");
                }
                continue;
            }
            if !value_flags.contains(&key) {
                bail!("unknown option `--{key}`");
            }
            let value = iter
                .next()
                .ok_or_else(|| anyhow!("`--{key}` requires a value"))?;
            if values.insert(key.to_owned(), value).is_some() {
                bail!("`--{key}` may be supplied only once");
            }
        } else if positional {
            positionals.push(arg);
        } else {
            bail!("unexpected positional argument; use the documented flags (--help)");
        }
    }
    Ok((positionals, values))
}

fn raw_input(values: &std::collections::BTreeMap<String, String>) -> anyhow::Result<String> {
    let text = values.get("text");
    let file = values.get("file");
    if text.is_some() == file.is_some() {
        bail!("provide exactly one of --text or --file PATH|-");
    }
    match (text, file) {
        (Some(text), None) => Ok(text.clone()),
        (None, Some(path)) => read_content_file(path),
        _ => unreachable!(),
    }
}

/// `history search` accepts at most one of `--text`/`--file` and runs
/// filter-only when neither is present.
fn optional_input(values: &std::collections::BTreeMap<String, String>) -> anyhow::Result<String> {
    let text = values.get("text");
    let file = values.get("file");
    if text.is_some() && file.is_some() {
        bail!("provide at most one of --text or --file PATH|-");
    }
    match (text, file) {
        (Some(text), None) => Ok(text.clone()),
        (None, Some(path)) => read_content_file(path),
        (None, None) => Ok(String::new()),
        _ => unreachable!(),
    }
}

fn read_content_file(path: &str) -> anyhow::Result<String> {
    if path == "-" {
        let mut body = String::new();
        std::io::Read::read_to_string(
            &mut std::io::Read::take(std::io::stdin().lock(), 4 * 1024 * 1024 + 1),
            &mut body,
        )?;
        if body.len() > 4 * 1024 * 1024 {
            bail!("input exceeds 4 MB");
        }
        Ok(body)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("reading {path}"))
    }
}

fn boss_everyday(action: &str, args: Vec<String>) -> anyhow::Result<()> {
    use waku_protocol::boss::BossOperation;
    match action {
        "counsel" => counsel::run(args),
        "chain" => {
            let (_, opts) = flags(args, &["json", "json-file"], false)?;
            let payload = json_input(&opts)?;
            let mut deserializer = serde_json::Deserializer::from_str(&payload);
            let action: waku_protocol::chains::ChainOperation =
                serde_path_to_error::deserialize(&mut deserializer).context(
                    "invalid typed chain operation; provide exactly one of projectId (registered UUID), project.name, or project.path; memory bucket IDs are not project IDs; run `goddard-agent boss projects list`; older daemons need an upgrade or projectId",
                )?;
            let result = boss_request(BossOperation::Chain {
                action: action.clone(),
            })?;
            print_chain_result(&action, result)
        }
        "view" | "context" | "roster" => {
            if action == "view" {
                let (pos, opts) = flags(args, &["full"], true)?;
                if pos.len() > 1 {
                    bail!("usage: boss view [SECTION] [--full]");
                }
                if opts.contains_key("full") && !pos.is_empty() {
                    bail!("boss view --full takes no section");
                }
                let waku_protocol::boss::BossResult::State { state } =
                    boss_request(BossOperation::View)?
                else {
                    bail!("unexpected Boss view result")
                };
                if opts.contains_key("full") {
                    print_boss(waku_protocol::boss::BossResult::State { state })
                } else if let Some(section) = pos.first() {
                    print_view_section(&state, section)
                } else {
                    print_view_digest(&state)
                }
            } else if action == "context" {
                if !args.is_empty() {
                    bail!("boss context takes no arguments");
                }
                print_boss(boss_request(BossOperation::Context)?)
            } else {
                let (_, opts) = flags(args, &["all"], false)?;
                if opts.contains_key("all") {
                    let waku_protocol::boss::BossResult::State { state } =
                        boss_request(BossOperation::View)?
                    else {
                        bail!("unexpected Boss view result")
                    };
                    let employees = state.employees.iter().chain(state.retired_employees.iter()).map(|e| {
                        let ticket = e.ticket.as_ref();
                        json!({
                            "id": e.session_id, "supervisorId": e.supervisor_id, "icon": e.icon,
                            "name": e.identity.name, "handle": e.handle(), "jobTitle": e.job_title,
                            "lifecycle": e.state, "workGoal": e.work_goal, "purpose": e.purpose,
                            "project": ticket.map(|t| &t.project), "provider": ticket.map(|t| t.provider),
                            "model": ticket.map(|t| &t.model),
                            "failureReason": e.expiry.as_ref().and_then(|expiry| expiry.failure_reason.as_deref()),
                        })
                    }).collect::<Vec<_>>();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({"employees":employees}))?
                    );
                    Ok(())
                } else {
                    print_boss(boss_request(BossOperation::Roster)?)
                }
            }
        }
        "script" => {
            let (_, opts) = flags(args, &["text", "file"], false)?;
            let script = raw_input(&opts)?;
            if script.is_empty() {
                bail!("script source must not be empty");
            }
            if script.len() > 256 * 1024 {
                bail!("script source exceeds 262144 bytes");
            }
            print_boss(boss_request(BossOperation::Eval { script })?)
        }
        "inspect" => employee::inspect(args),
        "search" => history_search(args),
        "spawn" => {
            let mut args = args.into_iter();
            let kind = match args.next().as_deref() {
                Some("assistant") => "assist",
                Some("actor") => "act",
                _ => bail!("usage: boss spawn assistant|actor [OPTIONS]"),
            };
            boss_delegate(kind, args.collect())
        }
        "outcome" => {
            let (_, opts) = flags(args, &["title", "done-when"], false)?;
            let outcome = opts.get("title").context("--title is required")?.trim();
            let criteria = opts
                .get("done-when")
                .context("--done-when is required")?
                .trim();
            anyhow::ensure!(!criteria.is_empty(), "--done-when must describe success");
            let waku_protocol::boss::BossResult::State { state } =
                boss_request(BossOperation::CreateOutcome {
                    outcome: outcome.into(),
                    success_criteria: criteria.into(),
                })?
            else {
                bail!("unexpected outcome result")
            };
            let matches = state
                .outcomes
                .iter()
                .filter(|record| record.outcome == outcome && record.success_criteria == criteria)
                .collect::<Vec<_>>();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"outcomes": matches}))?
            );
            Ok(())
        }
        "transcript" => {
            let (pos, opts) = flags(args, &["turn"], true)?;
            if pos.len() != 1 {
                bail!("usage: goddard-agent boss transcript EMPLOYEE_ID [--turn N]");
            }
            let session_id = employee::id(&pos[0])?;
            let turn = opts
                .get("turn")
                .map(|v| v.parse().context("--turn must be a positive integer"))
                .transpose()?;
            print_boss(boss_request(BossOperation::Transcript {
                session_id,
                turn,
            })?)
        }
        "steer" | "prompt" => {
            let (pos, opts) = flags(args, &["file", "text", "delivery", "decision-summary"], true)?;
            if pos.len() != 1 {
                bail!(
                    "usage: goddard-agent boss prompt EMPLOYEE_ID [--decision-summary SUMMARY] [--delivery interrupt|queue|steer] (--text TEXT|--file PATH|-)"
                );
            }
            let prompt = raw_input(&opts)?;
            if prompt.trim().is_empty() {
                bail!("prompt must not be empty");
            }
            let delivery = opts
                .get("delivery")
                .map(String::as_str)
                .unwrap_or("interrupt");
            if !matches!(delivery, "interrupt" | "queue" | "steer") {
                bail!("--delivery must be interrupt, queue, or steer");
            }
            let op = serde_json::from_value(
                json!({"type":"control","sessionId":employee::id(&pos[0])?,"action":{"type":"prompt","prompt":prompt,"delivery":delivery,"decisionSummary":opts.get("decision-summary")}}),
            )?;
            print_boss(boss_request(op)?)
        }
        "assist" | "act" => boss_delegate(action, args),
        "instructions" | "file" | "persona" | "memory" | "plan" | "deliverable" | "speak"
        | "automation" | "resource-policy" | "open" | "browse" | "terminal" | "rename"
        | "avatar" | "report-blocker" | "employee" | "projects" | "stop" | "resume" => {
            boss_admin(action, args)
        }
        _ => unreachable!(),
    }
}

fn boss_admin(group: &str, mut args: Vec<String>) -> anyhow::Result<()> {
    use waku_protocol::boss::BossOperation as Op;
    let operation = args.first().cloned().unwrap_or_default();
    if matches!(
        group,
        "rename" | "speak" | "report-blocker" | "open" | "browse" | "terminal" | "stop" | "resume"
    ) {
        args.insert(0, group.to_owned());
        return boss_admin_leaf(&args);
    }
    if args.is_empty() {
        bail!("run goddard-agent boss {group} --help for valid commands");
    }
    args.remove(0);
    match (group, operation.as_str()) {
        ("instructions", action) => instruction_pins::run(action, args),
        ("avatar", "regenerate") => {
            args.insert(0, "regenerate".to_owned());
            boss_avatar(&args)
        }
        ("file", "list") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() > 1 {
                bail!("usage: boss file list [PATH]");
            }
            print_boss(boss_request(Op::ListFiles {
                path: pos.first().cloned().unwrap_or_default(),
            })?)
        }
        ("file", "read") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 1 {
                bail!("usage: boss file read PATH");
            }
            print_boss(boss_request(Op::ReadFile {
                path: pos[0].clone(),
            })?)
        }
        ("file", "write") => {
            let (pos, opts) = flags(args, &["file", "text"], true)?;
            if pos.len() != 1 {
                bail!("usage: boss file write PATH (--text TEXT|--file PATH|-)");
            }
            let content = raw_input(&opts)?;
            print_boss(boss_request(Op::WriteFile {
                path: pos[0].clone(),
                content,
            })?)
        }
        ("projects", "list") => {
            let (pos, _) = flags(args, &[], true)?;
            if !pos.is_empty() {
                bail!("usage: boss projects list");
            }
            print_boss(boss_request(Op::Projects {
                action: waku_protocol::projects::ProjectOperation::List,
            })?)
        }
        ("projects", "resolve") => {
            let (pos, opts) = flags(args, &["id", "name", "path"], true)?;
            print_boss(boss_request(Op::Projects {
                action: waku_protocol::projects::ProjectOperation::Resolve {
                    selector: project_selector(&pos, &opts)?,
                },
            })?)
        }
        ("file", "mkdir") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 1 {
                bail!("usage: boss file mkdir PATH");
            }
            print_boss(boss_request(Op::CreateFolder {
                path: pos[0].clone(),
            })?)
        }
        ("persona", "list" | "show") => {
            let (pos, _) = flags(args, &[], true)?;
            let waku_protocol::boss::BossResult::State { state } = boss_request(Op::View)? else {
                bail!("unexpected Boss view result")
            };
            if operation == "list" && !pos.is_empty() {
                bail!("usage: boss persona list");
            }
            if operation == "show" && pos.len() != 1 {
                bail!("usage: boss persona show ID|NAME");
            }
            let selected: Vec<_> = if let Some(key) = pos.first() {
                if let Ok(id) = Uuid::parse_str(key) {
                    state.personas.iter().filter(|p| p.id == id).collect()
                } else {
                    state.personas.iter().filter(|p| p.name == *key).collect()
                }
            } else {
                state.personas.iter().collect()
            };
            if operation == "show" && selected.len() != 1 {
                bail!("persona is missing or ambiguous; use an exact name or UUID");
            }
            println!("{}", serde_json::to_string_pretty(&selected)?);
            Ok(())
        }
        ("persona", "delete") => {
            let (pos, _) = flags(args, &[], false)?;
            if pos.len() != 1 {
                bail!("usage: boss persona delete PERSONA_ID");
            }
            let persona_id = pos[0].parse().context("invalid persona ID")?;
            print_boss(boss_request(Op::DeletePersona { persona_id })?)
        }
        ("persona", "upsert") => {
            let (_, opts) = flags(
                args,
                &["id", "name", "file", "text", "json", "json-file", "new"],
                false,
            )?;
            let is_new = opts.contains_key("new");
            let id = opts.get("id");
            if is_new == id.is_some() {
                bail!("choose exactly one of --new or --id ID");
            }
            let persona_id = id
                .map(|id| id.parse().context("invalid persona ID"))
                .transpose()?
                .unwrap_or_else(Uuid::nil);
            let advanced = opts.contains_key("json") || opts.contains_key("json-file");
            let persona = if advanced {
                if opts.contains_key("file")
                    || opts.contains_key("text")
                    || opts.contains_key("name")
                {
                    bail!("--json/--json-file cannot be combined with --name, --text, or --file");
                }
                let input: PersonaUpsertInput = serde_json::from_str(&json_input(&opts)?)
                    .context("invalid persona configuration")?;
                waku_protocol::boss::BossPersonaUpsert {
                    default_purpose: input.default_purpose,
                    id: persona_id,
                    name: input.name,
                    markdown: input.markdown,
                    pinned_files: input.pinned_files,
                    permissions: input.permissions,
                    icon: input.icon,
                }
            } else {
                let name = opts
                    .get("name")
                    .ok_or_else(|| anyhow!("persona upsert requires --name"))?;
                waku_protocol::boss::BossPersonaUpsert {
                    default_purpose: None,
                    id: persona_id,
                    name: name.clone(),
                    markdown: raw_input(&opts)?,
                    pinned_files: Vec::new(),
                    permissions: Default::default(),
                    icon: None,
                }
            };
            print_boss(boss_request(Op::UpsertPersona { persona })?)
        }
        (
            "persona",
            "defaults" | "reset" | "undo" | "keep" | "propose" | "adopt" | "dismiss-proposal",
        ) => {
            use waku_protocol::boss::{PersonaDefaultAction as DefaultAction, PersonaDefaultRole};
            let role = |pos: &[String]| -> anyhow::Result<PersonaDefaultRole> {
                match pos.first().map(String::as_str) {
                    Some("boss") => Ok(PersonaDefaultRole::Boss),
                    Some("employee") => Ok(PersonaDefaultRole::Employee),
                    Some("researcher") => Ok(PersonaDefaultRole::Researcher),
                    Some("feature-developer") => Ok(PersonaDefaultRole::FeatureDeveloper),
                    Some("bug-investigator") => Ok(PersonaDefaultRole::BugInvestigator),
                    Some("verifier") => Ok(PersonaDefaultRole::Verifier),
                    _ => bail!(
                        "usage: boss persona {operation} BOSS|EMPLOYEE|RESEARCHER|FEATURE-DEVELOPER|BUG-INVESTIGATOR|VERIFIER"
                    ),
                }
            };
            let action = match operation.as_str() {
                "defaults" => {
                    let (pos, _) = flags(args, &[], true)?;
                    if !pos.is_empty() {
                        bail!("usage: boss persona defaults");
                    }
                    DefaultAction::Inspect
                }
                "propose" | "adopt" => {
                    let (pos, opts) = flags(args, &["text", "file"], true)?;
                    let role = role(&pos)?;
                    if pos.len() != 1 {
                        bail!("usage: boss persona {operation} ROLE --text|--file");
                    }
                    let markdown = raw_input(&opts)?;
                    if operation == "propose" {
                        DefaultAction::Propose { role, markdown }
                    } else {
                        DefaultAction::Adopt {
                            role,
                            markdown,
                            expected_saved: None,
                        }
                    }
                }
                _ => {
                    let (pos, _) = flags(args, &[], true)?;
                    let role = role(&pos)?;
                    if pos.len() != 1 {
                        bail!("usage: boss persona {operation} ROLE");
                    }
                    match operation.as_str() {
                        "reset" => DefaultAction::Reset { role },
                        "undo" => DefaultAction::Undo { role },
                        "keep" => DefaultAction::Keep { role },
                        _ => DefaultAction::DismissProposal { role },
                    }
                }
            };
            print_boss(boss_request(Op::PersonaDefault { action })?)
        }
        ("deliverable", "publish") => {
            let (pos, opts) = flags(args, &["name", "reference"], true)?;
            if pos.len() != 1 {
                bail!("usage: boss deliverable publish ABSOLUTE_PATH [--name NAME] [--reference]");
            }
            print_boss(boss_request(Op::PublishDeliverable {
                path: pos[0].clone(),
                name: opts.get("name").cloned(),
                reference: opts.contains_key("reference"),
            })?)
        }
        ("deliverable", "dismiss") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 1 {
                bail!("usage: boss deliverable dismiss ID");
            }
            print_boss(boss_request(Op::DismissDeliverable {
                id: pos[0].parse().context("invalid deliverable ID")?,
            })?)
        }
        (
            "memory",
            "buckets" | "create" | "overview" | "record" | "confirm" | "summary" | "scan" | "zoom" | "retract",
        ) => {
            let memory = memory_leaf("boss memory", &operation, args)?;
            print_boss(boss_request(Op::Memory { operation: memory })?)
        }
        ("memory", "migrate") => {
            let (pos, options) = flags(args, &["dry-run"], true)?;
            if pos.len() != 2 {
                bail!("usage: boss memory migrate BUCKET boss|PROJECT_PATH [--dry-run true|false]");
            }
            let dry_run = options
                .get("dry-run")
                .map(|value| {
                    value
                        .parse::<bool>()
                        .context("--dry-run must be true or false")
                })
                .transpose()?
                .unwrap_or(true);
            let operation = waku_protocol::boss::MemoryOperation::MigrateLegacy {
                bucket: pos[0].clone(),
                source: pos[1].clone(),
                dry_run,
            };
            print_boss(boss_request(Op::Memory { operation })?)
        }
        ("plan", "finalize") => {
            let (pos, opts) = flags(args, &["items"], true)?;
            if pos.len() > 1 {
                bail!("usage: boss plan finalize [PLAN_FILE] [--items JSON]");
            }
            let items = opts
                .get("items")
                .map(|raw| {
                    serde_json::from_str::<Vec<String>>(raw)
                        .context("--items takes a JSON string array")
                })
                .transpose()?;
            print_boss(boss_request(Op::FinalizePlan {
                reviewed: None,
                plan_file: pos.first().cloned(),
                items,
            })?)
        }
        ("plan", "items") => {
            let (pos, opts) = flags(args, &["json", "json-file"], true)?;
            if pos.len() != 1 {
                bail!("usage: boss plan items PLAN --json-file ITEMS.json");
            }
            let items: Vec<waku_protocol::boss::PlanItemInput> =
                serde_json::from_str(&json_input(&opts)?).context("invalid work item list")?;
            print_boss(boss_request(Op::UpdatePlanItems {
                plan: pos[0].clone(),
                items,
            })?)
        }
        ("plan", "item") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 3 {
                bail!("usage: boss plan item PLAN ITEM_ID toDo|done|dropped");
            }
            let op: Op = serde_json::from_value(json!({
                "type": "setPlanItemState",
                "plan": pos[0],
                "item": pos[1],
                "state": pos[2],
            }))
            .context("invalid setPlanItemState payload")?;
            print_boss(boss_request(op)?)
        }
        ("plan", "outcome") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 2 {
                bail!("usage: boss plan outcome PLAN completed|abandoned|approved");
            }
            let op: Op = serde_json::from_value(json!({
                "type": "setPlanOutcome",
                "plan": pos[0],
                "outcome": pos[1],
            }))
            .context("invalid setPlanOutcome payload")?;
            print_boss(boss_request(op)?)
        }
        ("plan", "create") => {
            let (_, opts) = flags(
                args,
                &[
                    "title",
                    "plan-file",
                    "file",
                    "text",
                    "provider",
                    "model",
                    "effort",
                ],
                false,
            )?;
            for key in ["title", "plan-file"] {
                if !opts.contains_key(key) {
                    bail!("boss plan create requires --{key}");
                }
            }
            let prompt = raw_input(&opts)?;
            let provider = opts.get("provider").map(|p| provider_kind(p)).transpose()?;
            print_boss(boss_request(Op::CreatePlan {
                title: opts["title"].clone(),
                plan_file: opts["plan-file"].clone(),
                prompt,
                provider,
                model: opts.get("model").cloned(),
                reasoning_effort: opts.get("effort").cloned(),
            })?)
        }
        ("employee", "rename") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 2 {
                bail!("usage: boss employee rename EMPLOYEE_ID NAME");
            }
            print_boss(boss_request(Op::RenameEmployee {
                session_id: employee::id(&pos[0])?,
                name: pos[1].clone(),
            })?)
        }
        ("employee", "icon") => {
            let (pos, opts) = flags(args, &["clear"], true)?;
            let clear = opts.contains_key("clear");
            if pos.len() != if clear { 1 } else { 2 } {
                bail!("usage: boss employee icon EMPLOYEE_ID ICON|--clear");
            }
            let icon = if clear {
                None
            } else {
                Some(serde_json::from_value(json!(pos[1])).context("invalid employee icon")?)
            };
            print_boss(boss_request(Op::SetEmployeeIcon {
                session_id: employee::id(&pos[0])?,
                icon,
            })?)
        }
        ("employee", "persona") => {
            let (pos, opts) = flags(args, &["clear"], true)?;
            let clear = opts.contains_key("clear");
            if pos.len() != if clear { 1 } else { 2 } {
                bail!("usage: boss employee persona EMPLOYEE_ID PERSONA|--clear");
            }
            let id: Uuid = employee::id(&pos[0])?;
            let persona_id = if clear {
                None
            } else {
                let state = match boss_request(Op::View)? {
                    waku_protocol::boss::BossResult::State { state } => state,
                    other => bail!("unexpected Boss view result: {other:?}"),
                };
                let key = &pos[1];
                let persona = if let Ok(uuid) = Uuid::parse_str(key) {
                    state.personas.iter().find(|p| p.id == uuid)
                } else {
                    let matches: Vec<_> =
                        state.personas.iter().filter(|p| p.name == *key).collect();
                    if matches.len() > 1 {
                        bail!("persona name is ambiguous; use an ID");
                    }
                    matches.first().copied()
                }
                .ok_or_else(|| anyhow!("unknown persona `{key}`"))?;
                Some(persona.id)
            };
            let op: Op = serde_json::from_value(
                json!({"type":"control","sessionId":id,"action":{"type":"setPersona","personaId":persona_id}}),
            )?;
            print_boss(boss_request(op)?)
        }
        ("employee", "purpose") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 2 {
                bail!("usage: boss employee purpose EMPLOYEE_ID building|helping");
            }
            let id: Uuid = employee::id(&pos[0])?;
            let purpose =
                serde_json::from_value(json!(pos[1])).context("invalid employee purpose")?;
            print_boss(boss_request(Op::Control {
                session_id: id,
                action: waku_protocol::boss::EmployeeControl::SetPurpose { purpose },
            })?)
        }
        ("employee", "plan") => {
            let (pos, opts) = flags(args, &["json", "json-file"], true)?;
            if pos.len() != 1 {
                bail!("usage: boss employee plan EMPLOYEE_ID --json JSON");
            }
            let id: Uuid = employee::id(&pos[0])?;
            let input: serde_json::Value =
                serde_json::from_str(&json_input(&opts)?).context("invalid setPlan payload")?;
            let mut action = serde_json::Map::new();
            action.insert("type".into(), json!("setPlan"));
            for key in ["plan", "item"] {
                if let Some(value) = input.get(key) {
                    action.insert(key.into(), value.clone());
                }
            }
            let op: Op =
                serde_json::from_value(json!({"type":"control","sessionId":id,"action":action}))?;
            print_boss(boss_request(op)?)
        }
        ("employee", "permissions" | "workspace" | "resources") => {
            let (pos, opts) = flags(args, &["json", "json-file"], true)?;
            if pos.len() != 1 {
                bail!("usage: boss employee {operation} EMPLOYEE_ID --json-file CONFIG.json");
            }
            let id: Uuid = employee::id(&pos[0])?;
            let input: serde_json::Value = serde_json::from_str(&json_input(&opts)?)
                .context("invalid employee configuration")?;
            let (action_type, field) = match operation.as_str() {
                "permissions" => ("setPermissions", "permissions"),
                "workspace" => ("setWorkspace", "workspace"),
                _ => ("setResources", "resources"),
            };
            let mut action = serde_json::Map::new();
            action.insert("type".into(), json!(action_type));
            if operation == "workspace" {
                let fields = input
                    .as_object()
                    .ok_or_else(|| anyhow!("workspace configuration must be an object"))?;
                for key in fields.keys() {
                    if !matches!(key.as_str(), "workspace" | "baseBranch") {
                        bail!("unknown workspace configuration field");
                    }
                }
                action.insert(
                    "workspace".into(),
                    fields
                        .get("workspace")
                        .cloned()
                        .ok_or_else(|| anyhow!("workspace configuration requires workspace"))?,
                );
                if let Some(branch) = fields.get("baseBranch") {
                    action.insert("baseBranch".into(), branch.clone());
                }
            } else {
                action.insert(field.into(), input);
            }
            let op: Op =
                serde_json::from_value(json!({"type":"control","sessionId":id,"action":action}))?;
            print_boss(boss_request(op)?)
        }
        ("employee", "access") => {
            let (pos, opts) = flags(args, &["mode"], true)?;
            anyhow::ensure!(
                pos.len() == 1,
                "usage: boss employee access EMPLOYEE_ID --mode MODE"
            );
            let mode = opts.get("mode").context("--mode is required")?;
            anyhow::ensure!(
                matches!(
                    mode.as_str(),
                    "ask" | "autoAcceptEdits" | "auto" | "fullAccess"
                ),
                "expected ask, autoAcceptEdits, auto or fullAccess"
            );
            print_boss(boss_request(Op::Control {
                session_id: employee::id(&pos[0])?,
                action: waku_protocol::boss::EmployeeControl::SetAccess {
                    mode: serde_json::from_value(json!(mode))?,
                },
            })?)
        }
        ("employee", "model") => {
            let (pos, opts) = flags(args, &["provider", "model", "effort"], true)?;
            if pos.len() != 1 {
                bail!(
                    "usage: boss employee model EMPLOYEE_ID --provider PROVIDER --model MODEL [--effort ID]"
                );
            }
            let provider = opts
                .get("provider")
                .map(|p| provider_kind(p))
                .transpose()?
                .ok_or_else(|| anyhow!("--provider is required"))?;
            let model = opts
                .get("model")
                .cloned()
                .ok_or_else(|| anyhow!("--model is required"))?;
            let op: Op = serde_json::from_value(
                json!({"type":"control","sessionId":employee::id(&pos[0])?,"action":{"type":"setModel","provider":provider,"model":model,"reasoningEffort":opts.get("effort")}}),
            )?;
            print_boss(boss_request(op)?)
        }
        ("automation", "list") => print_boss(boss_request(Op::Automation {
            action: waku_protocol::boss::AutomationOperation::List,
        })?),
        ("automation", "create" | "update") => {
            let (_, opts) = flags(args, &["json", "json-file"], false)?;
            let input = json_input(&opts)?;
            let input = serde_json::from_str(&input).context("invalid automation configuration")?;
            let action = if operation == "create" {
                waku_protocol::boss::AutomationOperation::Create { input }
            } else {
                waku_protocol::boss::AutomationOperation::Update { input }
            };
            print_boss(boss_request(Op::Automation { action })?)
        }
        ("automation", "delete" | "pause" | "resume") => {
            let (pos, _) = flags(args, &[], true)?;
            if pos.len() != 1 {
                bail!("usage: boss automation {operation} AUTOMATION_ID");
            }
            let id = pos[0].parse().context("invalid automation ID")?;
            let action = match operation.as_str() {
                "delete" => waku_protocol::boss::AutomationOperation::Delete { automation_id: id },
                "pause" => waku_protocol::boss::AutomationOperation::Pause { automation_id: id },
                _ => waku_protocol::boss::AutomationOperation::Resume { automation_id: id },
            };
            print_boss(boss_request(Op::Automation { action })?)
        }
        ("resource-policy", "show") => print_boss(boss_request(Op::View)?),
        ("resource-policy", "set") => {
            let (_, opts) = flags(args, &["json", "json-file"], false)?;
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields, rename_all = "camelCase")]
            struct PolicyInput {
                expected_revision: u64,
                model_limits: Vec<waku_protocol::boss::ModelLimit>,
                #[serde(default)]
                host: Option<waku_protocol::resources::ResourcePolicy>,
            }
            let input: PolicyInput = serde_json::from_str(&json_input(&opts)?)
                .context("invalid resource policy configuration")?;
            print_boss(boss_request(Op::SetResourcePolicy {
                expected_revision: input.expected_revision,
                model_limits: input.model_limits,
                host: input.host,
            })?)
        }
        _ => {
            let mut leaf = vec![group.to_owned(), operation];
            leaf.extend(args);
            boss_admin_leaf(&leaf)
        }
    }
}

/// Parse one `memory` operation's flags into its wire shape. `command` is
/// the usage-string label — `boss memory` for the boss surface, `memory`
/// for the session-scoped top-level command.
fn memory_leaf(
    command: &str,
    operation: &str,
    args: Vec<String>,
) -> anyhow::Result<waku_protocol::boss::MemoryOperation> {
    let kind = match operation {
        "buckets" => "listBuckets",
        "create" => "createBucket",
        "record" => "record",
        "summary" => "submitSummary",
        "scan" => "scan",
        "zoom" => "zoomBucket",
        other => other,
    };
    let memory = if matches!(operation, "create" | "record" | "summary") {
        let (_, opts) = flags(args, &["json", "json-file", "project"], false)?;
        let mut value: serde_json::Value =
            serde_json::from_str(&json_input(&opts)?).context("invalid memory input")?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| anyhow!("memory input must be a JSON object"))?;
        object.insert("type".into(), json!(kind));
        if let Some(project) = opts.get("project") {
            if operation == "create" {
                bail!("--project is not valid for {command} create");
            }
            if object.contains_key("project") {
                bail!("--project duplicates the payload's project field");
            }
            object.insert("project".into(), json!(project));
        }
        serde_json::from_value(value)?
    } else {
        let (pos, opts) = flags(args, &["project"], true)?;
        let project = opts.get("project");
        let value = match operation {
            "buckets" if pos.is_empty() && project.is_none() => json!({"type":kind}),
            "confirm" => {
                if pos.len() != 1 || project.is_some() {
                    bail!("usage: {command} confirm PROPOSAL_ID");
                }
                json!({"type":kind,"proposalId":pos[0].parse::<Uuid>().context("invalid memory proposal id")?})
            }
            "overview" => match (pos.len(), project) {
                (0, Some(project)) => json!({"type":kind,"project":project}),
                (0, None) => json!({"type":kind}),
                (1, None) => json!({"type":kind,"bucket":pos[0]}),
                _ => bail!("usage: {command} overview [BUCKET|--project PROJECT]"),
            },
            "scan" => match (pos.len(), project) {
                (1, Some(project)) => {
                    json!({"type":kind,"project":project,"query":pos[0]})
                }
                (1, None) => json!({"type":kind,"query":pos[0]}),
                (2, None) => json!({"type":kind,"bucket":pos[0],"query":pos[1]}),
                _ => bail!("usage: {command} scan [BUCKET|--project PROJECT] QUERY"),
            },
            "zoom" => match (pos.len(), project) {
                (2, Some(project)) => {
                    json!({"type":kind,"project":project,"start":pos[0].parse::<u64>().context("invalid start note index")?,"end":pos[1].parse::<u64>().context("invalid end note index")?})
                }
                (2, None) => {
                    json!({"type":kind,"start":pos[0].parse::<u64>().context("invalid start note index")?,"end":pos[1].parse::<u64>().context("invalid end note index")?})
                }
                (3, None) => {
                    json!({"type":kind,"bucket":pos[0],"start":pos[1].parse::<u64>().context("invalid start note index")?,"end":pos[2].parse::<u64>().context("invalid end note index")?})
                }
                _ => bail!("usage: {command} zoom [BUCKET|--project PROJECT] START END"),
            },
            "retract" => match (pos.len(), project) {
                (1, Some(project)) => {
                    json!({"type":kind,"project":project,"noteId":pos[0]})
                }
                (1, None) => json!({"type":kind,"noteId":pos[0]}),
                (2, None) => json!({"type":kind,"bucket":pos[0],"noteId":pos[1]}),
                _ => bail!("usage: {command} retract [BUCKET|--project PROJECT] NOTE_ID"),
            },
            _ => bail!("usage: {command} {operation} [BUCKET|--project PROJECT] [QUERY|START END]"),
        };
        serde_json::from_value(value)?
    };
    Ok(memory)
}

fn boss_admin_leaf(args: &[String]) -> anyhow::Result<()> {
    use waku_protocol::boss::BossOperation as Op;
    match args.first().map(String::as_str).unwrap_or("") {
        "stop" => {
            if args.len() != 2 {
                bail!("usage: boss stop EMPLOYEE_ID");
            }
            let operation = serde_json::from_value(
                json!({"type":"control","sessionId":employee::id(&args[1])?,"action":{"type":"stop"}}),
            )?;
            print_boss(boss_request(operation)?)
        }
        "resume" => {
            if args.len() != 2 {
                bail!("usage: boss resume EMPLOYEE_ID");
            }
            let session_id = employee::id(&args[1])?;
            print_boss(boss_request(Op::Resume { session_id })?)
        }
        "rename" => {
            if args.len() != 2 {
                bail!("usage: boss rename NAME");
            }
            print_boss(boss_request(Op::Rename {
                name: args[1].clone(),
            })?)
        }
        "report-blocker" => {
            let (_, opts) = flags(args[1..].to_vec(), &["text", "file"], false)?;
            let message = raw_input(&opts)?;
            print_boss(boss_request(Op::ReportBlocker { message })?)
        }
        "speak" => {
            let (_, opts) = flags(args[1..].to_vec(), &["text", "file"], false)?;
            print_boss(boss_request(Op::Speak {
                parts: vec![raw_input(&opts)?],
            })?)
        }
        "browse" => {
            if args.len() != 2 {
                bail!("usage: boss browse URL");
            }
            print_boss(boss_request(Op::Browse {
                url: args[1].clone(),
                title: None,
            })?)
        }
        "open" => {
            let (_, opts) = flags(args[1..].to_vec(), &["provider", "model", "mode"], false)?;
            let provider = opts
                .get("provider")
                .map(|p| provider_kind(p))
                .transpose()?
                .ok_or_else(|| anyhow!("boss open requires --provider"))?;
            let mode: waku_protocol::model::RuntimeMode = serde_json::from_value(json!(
                opts.get("mode")
                    .map(String::as_str)
                    .unwrap_or("autoAcceptEdits")
            ))
            .context("invalid runtime mode")?;
            print_boss(boss_request(Op::Open {
                provider,
                model: opts.get("model").cloned(),
                mode,
            })?)
        }
        "terminal" => {
            let (_, opts) = flags(args[1..].to_vec(), &["title", "cwd", "file"], false)?;
            let title = opts
                .get("title")
                .cloned()
                .ok_or_else(|| anyhow!("boss terminal requires --title"))?;
            let cwd = opts
                .get("cwd")
                .cloned()
                .unwrap_or(std::env::current_dir()?.display().to_string());
            let command = opts
                .get("file")
                .map(|p| std::fs::read_to_string(p).with_context(|| format!("reading {p}")))
                .transpose()?;
            print_boss(boss_request(Op::Terminal {
                title,
                cwd,
                command,
            })?)
        }
        _ => bail!("unsupported Boss command path; run goddard-agent boss --help"),
    }
}

fn boss_avatar(args: &[String]) -> anyhow::Result<()> {
    if args.len() > 2 {
        bail!("usage: boss avatar regenerate [EMPLOYEE_ID]");
    }
    let session_id = args.get(1).map(|id| employee::id(id)).transpose()?;
    print_boss(boss_request(
        waku_protocol::boss::BossOperation::RegenerateAvatar { session_id },
    )?)
}

fn json_input(opts: &std::collections::BTreeMap<String, String>) -> anyhow::Result<String> {
    let json = opts.get("json");
    let file = opts.get("json-file");
    if json.is_some() == file.is_some() {
        bail!("provide exactly one of --json OBJECT or --json-file PATH|-");
    }
    if let Some(value) = json {
        return Ok(value.clone());
    }
    let path = file.unwrap();
    if path != "-" {
        return std::fs::read_to_string(path).with_context(|| format!("reading {path}"));
    }
    let mut body = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(std::io::stdin().lock(), 4 * 1024 * 1024 + 1),
        &mut body,
    )?;
    if body.len() > 4 * 1024 * 1024 {
        bail!("JSON input exceeds 4 MB");
    }
    Ok(body)
}

fn boss_delegate(action: &str, args: Vec<String>) -> anyhow::Result<()> {
    use waku_protocol::boss::BossOperation;
    let assist = action == "assist";
    let work_goal = if assist { "assistant" } else { "actor" };
    let common = [
        "workspace",
        "persona",
        "title",
        "icon",
        "project",
        "model",
        "effort",
        "service-tier",
        "request-id",
        "needs-attention",
        "file",
        "text",
    ];
    let actor_options = [
        "base-branch",
        "provider",
        "assignment-kind",
        "purpose",
        "plan",
        "item",
        "adopt-worktree",
        "existing-worktree",
        "permissions-json",
        "permissions-json-file",
        "resources-json",
        "resources-json-file",
        "new-outcome-json",
        "new-outcome-json-file",
        "prerequisites-json",
        "prerequisites-json-file",
        "allow-burst",
        "finishes-outcome",
        "priority",
        "outcome-id",
        "after-success",
        "boss-authority",
    ];
    let mut options = common.to_vec();
    if assist {
        options.push("delivery");
    } else {
        options.extend(actor_options);
    }
    let (_, opts) = flags(args, &options, false)?;
    if !opts.contains_key("title") {
        bail!("boss {action} requires --title");
    }
    let prompt = raw_input(&opts)?;
    if prompt.trim().is_empty() {
        bail!("prompt must not be empty");
    }
    let existing_outcome = opts.contains_key("outcome-id");
    let new_outcome =
        opts.contains_key("new-outcome-json") || opts.contains_key("new-outcome-json-file");
    if !assist && existing_outcome == new_outcome {
        bail!("boss act requires exactly one of --outcome-id or --new-outcome-json[-file]");
    }
    // `--persona` names the employee role layered on the canonical Employee
    // base — omitted assigns the base alone.
    let persona = match opts.get("persona") {
        Some(persona_key) => {
            let state = match boss_request(BossOperation::View)? {
                waku_protocol::boss::BossResult::State { state } => state,
                other => bail!("unexpected Boss view result: {other:?}"),
            };
            let persona = if let Ok(id) = Uuid::parse_str(persona_key) {
                state.personas.iter().find(|p| p.id == id)
            } else {
                let matches: Vec<_> = state
                    .personas
                    .iter()
                    .filter(|p| p.name == *persona_key)
                    .collect();
                if matches.len() > 1 {
                    bail!(
                        "persona name is ambiguous; use an ID: {}",
                        matches
                            .iter()
                            .map(|p| p.id.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                matches.first().copied()
            }
            .ok_or_else(|| anyhow!("unknown persona `{persona_key}`"))?;
            Some((persona.id, persona.name.clone()))
        }
        None => None,
    };
    let workspace = opts.get("workspace").map(String::as_str);
    anyhow::ensure!(
        !opts.contains_key("existing-worktree")
            || (assist && workspace == Some("existing") && !opts.contains_key("adopt-worktree")),
        "--existing-worktree requires Assistant workspace existing"
    );
    match workspace {
        Some("existing") if assist => {
            anyhow::ensure!(
                opts.contains_key("existing-worktree"),
                "--existing-worktree is required with --workspace existing"
            );
        }
        None | Some("local") => {}
        Some("worktree") if !assist => {}
        Some("adopt") if !assist => {
            anyhow::ensure!(
                opts.contains_key("adopt-worktree"),
                "--adopt-worktree is required with --workspace adopt"
            );
        }
        _ => bail!("Invalid workspace for this employee role"),
    }
    let project = opts
        .get("project")
        .cloned()
        .unwrap_or(std::env::current_dir()?.display().to_string());
    let icon: Option<CustomCommandIcon> = opts
        .get("icon")
        .map(|i| serde_json::from_value(json!(i)).context("invalid employee icon"))
        .transpose()?;
    let structured = |name: &str| -> anyhow::Result<serde_json::Value> {
        let inline = opts.get(&format!("{name}-json"));
        let file = opts.get(&format!("{name}-json-file"));
        match (inline, file) {
            (Some(_), Some(_)) => {
                bail!("choose at most one of --{name}-json or --{name}-json-file")
            }
            (Some(value), None) => {
                serde_json::from_str(value).with_context(|| format!("invalid --{name}-json"))
            }
            (None, Some(path)) => serde_json::from_str(&read_content_file(path)?)
                .with_context(|| format!("invalid --{name}-json-file")),
            (None, None) => Ok(serde_json::Value::Null),
        }
    };
    let priority = opts
        .get("priority")
        .map(|value| {
            value
                .parse::<i64>()
                .context("--priority must be a signed 64-bit integer")
        })
        .transpose()?;
    if opts.contains_key("item") && !opts.contains_key("plan") && !opts.contains_key("outcome-id") {
        bail!("--item requires --plan or an --outcome-id with an attached plan");
    }
    let prerequisites = if opts.contains_key("prerequisites-json")
        || opts.contains_key("prerequisites-json-file")
    {
        structured("prerequisites")?
    } else {
        json!([])
    };
    if !assist
        && !opts.contains_key("purpose")
        && !opts.contains_key("assignment-kind")
        && persona.is_none()
    {
        bail!(
            "boss act requires --purpose building|helping or a persona default or explicit --assignment-kind implementation|research"
        );
    }
    let operation: BossOperation = serde_json::from_value(json!({
        "type":"summon", "personaId":persona.as_ref().map(|persona| persona.0), "jobTitle":opts["title"], "prompt":prompt,
        "project":project, "provider":if assist { Some("codex") } else { opts.get("provider").map(String::as_str) }, "model":opts.get("model"),
        "reasoningEffort":opts.get("effort"), "serviceTier":opts.get("service-tier"),
        "workspace":workspace, "baseBranch":opts.get("base-branch"),
        "adoptWorktree":opts.get("existing-worktree").or_else(|| opts.get("adopt-worktree")), "workGoal":work_goal,
        "icon":icon, "plan":opts.get("plan"), "item":opts.get("item"), "requestId":opts.get("request-id"),
        "assignmentKind":opts.get("assignment-kind"), "purpose":opts.get("purpose"),
        "permissions":structured("permissions")?, "resources":structured("resources")?,
        "allowBurst":opts.contains_key("allow-burst"), "priority":priority,
        "outcomeId":opts.get("outcome-id"), "newOutcome":structured("new-outcome")?,
        "afterSuccess":opts.get("after-success"), "finishesOutcome":opts.contains_key("finishes-outcome"),
        "prerequisites":prerequisites, "needsAttention":opts.contains_key("needs-attention"),
        "delivery":opts.get("delivery"), "bossAuthority":opts.contains_key("boss-authority")

    }))?;
    match boss_request(operation)? {
        waku_protocol::boss::BossResult::Summoned {
            session_id,
            state,
            admission,
        } => {
            use waku_protocol::boss::EmployeeLifecycle;
            let blocked = admission
                .as_ref()
                .and_then(|a| a.checks.last())
                .and_then(|check| check.blocked.as_deref())
                .filter(|_| state == EmployeeLifecycle::Expired);
            let decision = match state {
                EmployeeLifecycle::Queued => "queued",
                EmployeeLifecycle::Dispatching => "checking",
                EmployeeLifecycle::Working => "running",
                EmployeeLifecycle::Expired if blocked.is_some() => "blocked",
                EmployeeLifecycle::Finishing | EmployeeLifecycle::Expired => "stopped",
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "decision":decision,
                    "name":persona.as_ref().map(|persona| persona.1.as_str()),"id":session_id,"provider":admission.as_ref().map(|a|a.provider),
                    "model":admission.as_ref().map(|a|a.model.as_str()),"effort":admission.as_ref().and_then(|a|a.reasoning_effort.as_deref()),
                    "workGoal":work_goal,
                    "project":project,"workspace":admission.as_ref().and_then(|a| a.workspace),"state":state,"admission":admission
                }))?
            );
            if let Some(reason) = blocked {
                bail!("Employee blocked. {reason}");
            }
            Ok(())
        }
        other => print_boss(other),
    }
}

fn task_everyday(action: &str, args: Vec<String>) -> anyhow::Result<()> {
    let command = if action == "steer-supervisor" {
        let (_, opts) = flags(args, &["file", "text"], false)?;
        Command::AgentPrompt {
            task_id: None,
            thread_id: None,
            provider: None,
            prompt: raw_input(&opts)?,
            delivery: AgentPromptDelivery::Interrupt,
        }
    } else if action == "prompt" {
        let (pos, opts) = flags(args, &["file", "text", "delivery"], true)?;
        if pos.len() != 1 {
            bail!("usage: goddard-agent prompt TASK_ID (--text TEXT|--file PATH|-)");
        }
        let prompt = raw_input(&opts)?;
        if prompt.trim().is_empty() {
            bail!("prompt must not be empty");
        }
        let delivery = opts
            .get("delivery")
            .map(String::as_str)
            .unwrap_or("interrupt");
        let delivery = match delivery {
            "interrupt" => AgentPromptDelivery::Interrupt,
            "queue" => AgentPromptDelivery::Queue,
            "steer" => AgentPromptDelivery::Steer,
            _ => bail!("--delivery must be interrupt, queue, or steer"),
        };
        Command::AgentPrompt {
            task_id: Some(pos[0].parse().context("invalid task ID")?),
            thread_id: None,
            provider: None,
            prompt,
            delivery,
        }
    } else {
        let (pos, opts) = flags(args, &["turn"], true)?;
        if pos.len() > 1 {
            bail!("usage: goddard-agent read [TASK_ID] [--turn N]");
        }
        Command::AgentReadSession {
            task_id: pos
                .first()
                .map(|id| id.parse().context("invalid task ID"))
                .transpose()?,
            thread_id: None,
            provider: None,
            turn: opts
                .get("turn")
                .map(|v| v.parse().context("--turn must be a positive integer"))
                .transpose()?,
        }
    };
    let response = connect()?.request(request_session_id(), Uuid::nil(), command)?;
    match response {
        ResponsePayload::AgentSessionTranscript { transcript } => {
            println!("{}", serde_json::to_string_pretty(&transcript)?)
        }
        ResponsePayload::Ack => println!("{{\"ok\":true}}"),
        other => bail!("unexpected response: {other:?}"),
    }
    Ok(())
}

fn task_create(args: Vec<String>) -> anyhow::Result<()> {
    let (_, opts) = flags(
        args,
        &[
            "project",
            "workspace",
            "base-branch",
            "provider",
            "model",
            "title",
            "effort",
            "service-tier",
            "context-window",
            "text",
            "file",
        ],
        false,
    )?;
    let project = opts
        .get("project")
        .ok_or_else(|| anyhow!("create requires --project PATH"))?;
    let prompt = raw_input(&opts)?;
    if prompt.trim().is_empty() {
        bail!("prompt must not be empty");
    }
    let workspace = opts.get("workspace").map(String::as_str).unwrap_or("local");
    let workspace: AgentWorkspace = match workspace {
        "local" => AgentWorkspace::Local,
        "worktree" => AgentWorkspace::Worktree,
        _ => bail!("--workspace must be local or worktree"),
    };
    let base_branch = opts.get("base-branch").cloned();
    if workspace == AgentWorkspace::Worktree && base_branch.is_none() {
        bail!("--base-branch is required with --workspace worktree");
    }
    let command = Command::AgentCreateSession {
        provider: opts.get("provider").map(|p| provider_kind(p)).transpose()?,
        model: opts.get("model").cloned(),
        project: project.into(),
        workspace,
        base_branch,
        prompt,
        title: opts.get("title").cloned(),
        reasoning_effort: opts.get("effort").cloned(),
        service_tier: opts.get("service-tier").cloned(),
        context_window: opts.get("context-window").cloned(),
    };
    match connect()?.request(request_session_id(), Uuid::nil(), command)? {
        ResponsePayload::AgentSessionCreated { session_id } => {
            println!("{}", json!({"task_id":session_id}));
            Ok(())
        }
        other => bail!("unexpected response: {other:?}"),
    }
}

fn task_map(args: Vec<String>) -> anyhow::Result<()> {
    let (_, opts) = flags(
        args,
        &[
            "text",
            "file",
            "path",
            "intent",
            "max-tokens",
            "anchors",
            "known-paths",
        ],
        false,
    )?;
    let query = raw_input(&opts)?;
    let intent: ProjectMapIntent = opts
        .get("intent")
        .map(|v| {
            serde_json::from_value(json!(v))
                .context("--intent must be locate, understand, or change")
        })
        .transpose()?
        .unwrap_or_default();
    let anchors = opts
        .get("anchors")
        .map(|v| serde_json::from_str(v).context("--anchors must be a JSON string array"))
        .transpose()?
        .unwrap_or_default();
    let known_paths = opts
        .get("known-paths")
        .map(|v| serde_json::from_str(v).context("--known-paths must be a JSON path array"))
        .transpose()?
        .unwrap_or_default();
    let command = Command::AgentProjectMap {
        query,
        path: opts.get("path").map(PathBuf::from),
        max_tokens: opts
            .get("max-tokens")
            .map(|v| v.parse().context("--max-tokens must be an integer"))
            .transpose()?,
        intent,
        anchors,
        known_paths,
    };
    match connect()?.request(request_session_id(), Uuid::nil(), command)? {
        ResponsePayload::AgentProjectMap { result } => {
            if JSON_OUTPUT.load(Ordering::Relaxed) {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                let ranking = match result.ranking {
                    ProjectMapRanking::Jev => "Jev ranking",
                    ProjectMapRanking::LocalFallback => "local fallback",
                };
                // Context is already formatted text; bypass the generic JSON-to-text renderer.
                std::println!(
                    "{}\n\nMap: {} files, ~{} tokens; {ranking}{}.",
                    result.text.trim_end(),
                    result.mapped_files,
                    result.estimated_tokens,
                    if result.truncated { "; truncated" } else { "" },
                );
                if let Some(reason) = result.fallback_reason {
                    std::println!("Fallback: {reason}");
                }
            }
            Ok(())
        }
        other => bail!("unexpected response: {other:?}"),
    }
}

fn history_search(args: Vec<String>) -> anyhow::Result<()> {
    let (_, opts) = flags(
        args,
        &[
            "text", "file", "project", "person", "after", "before", "kind", "limit", "offset",
        ],
        false,
    )?;
    let query = optional_input(&opts)?;
    history_send(history_command_parts(&query, &opts)?)
}

fn history_command_parts(
    query: &str,
    opts: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<Command> {
    let has_filter = ["project", "person", "after", "before", "kind"]
        .iter()
        .any(|flag| opts.contains_key(*flag));
    if query.trim().is_empty() && !has_filter {
        bail!(
            "history search needs --text or at least one filter (--project, --person, --after, --before, --kind)"
        );
    }
    let kind = opts
        .get("kind")
        .map(|value| {
            serde_json::from_value::<HistorySourceKind>(json!(value))
                .context("--kind must be task, employee, boss, or plan")
        })
        .transpose()?;
    let limit = opts
        .get("limit")
        .map(|value| value.parse().context("--limit must be a positive integer"))
        .transpose()?;
    let offset = opts
        .get("offset")
        .map(|value| {
            value
                .parse()
                .context("--offset must be a non-negative integer")
        })
        .transpose()?
        .unwrap_or(0);
    Ok(Command::AgentHistorySearch {
        query: query.to_owned(),
        project: opts.get("project").cloned(),
        person: opts.get("person").cloned(),
        after: opts.get("after").cloned(),
        before: opts.get("before").cloned(),
        kind,
        limit,
        offset,
    })
}

fn history_send(command: Command) -> anyhow::Result<()> {
    match connect()?.request(request_session_id(), Uuid::nil(), command)? {
        ResponsePayload::AgentHistorySearch { result } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "query": result.query,
                    "coverage": result.coverage,
                    "results": result.hits,
                    "session_link_hint": session_link_hint(),
                }))?
            );
            Ok(())
        }
        other => bail!("unexpected response: {other:?}"),
    }
}

fn task_search(args: Vec<String>) -> anyhow::Result<()> {
    let command = search_arguments(args)?;
    match connect()?.request(request_session_id(), Uuid::nil(), command)? {
        ResponsePayload::AgentSessionSearch { scope, hits } => {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"results":hits,"scope":scope,"session_link_hint":session_link_hint()})
                )?
            );
            Ok(())
        }
        other => bail!("unexpected response: {other:?}"),
    }
}

fn search_arguments(args: Vec<String>) -> anyhow::Result<Command> {
    let (positionals, mut opts) = flags(
        args,
        &["text", "file", "last-turns", "project", "all-projects"],
        true,
    )?;
    if positionals.len() > 1 {
        bail!("search accepts at most one positional query");
    }
    if !positionals.is_empty() && (opts.contains_key("text") || opts.contains_key("file")) {
        bail!("provide a positional query or --text/--file, not both");
    }
    if let Some(query) = positionals.into_iter().next() {
        opts.insert("text".to_owned(), query);
    }
    let query = raw_input(&opts)?;
    if query.trim().is_empty() {
        bail!("search query must not be empty");
    }
    let last_turns = opts
        .get("last-turns")
        .map(|v| v.parse().context("--last-turns must be a positive integer"))
        .transpose()?;
    let project = opts.remove("project");
    let all_projects = opts.contains_key("all-projects");
    let parsed = waku_protocol::persistence::parse_session_message_search(&query);
    if usize::from(project.is_some()) + usize::from(all_projects) + parsed.projects.len() > 1 {
        bail!("choose one search scope using --project, --all-projects, or project:");
    }
    Ok(Command::AgentSearchSessions {
        query,
        last_turns,
        project,
        all_projects,
    })
}

/// `goddard-agent memory` — the session-scoped bucket surface for ordinary
/// task agents and employees. Unqualified operations land on the session's
/// own project bucket; `--project`/`BUCKET` address registered projects or
/// granted buckets. Bucket creation and legacy migration stay Boss-only and
/// are reached through `boss memory`.
fn task_memory(args: Vec<String>) -> anyhow::Result<()> {
    use waku_protocol::boss::BossOperation;
    let operation = args.first().cloned().unwrap_or_default();
    match operation.as_str() {
        "buckets" | "overview" | "record" | "confirm" | "summary" | "scan" | "zoom" | "retract" => {
            let memory = memory_leaf("memory", &operation, args[1..].to_vec())?;
            print_boss(boss_request(BossOperation::Memory { operation: memory })?)
        }
        "create" | "migrate" => bail!("`memory {operation}` is a Boss-only operation"),
        _ => bail!(
            "usage: goddard-agent memory buckets|overview|record|confirm|summary|scan|zoom|retract; each leaf documents its flags under --help"
        ),
    }
}

fn boss_request(
    operation: waku_protocol::boss::BossOperation,
) -> anyhow::Result<waku_protocol::boss::BossResult> {
    match connect()?.request(
        request_session_id(),
        Uuid::nil(),
        Command::Boss { operation },
    )? {
        ResponsePayload::Boss {
            result: waku_protocol::boss::BossResult::PlanRejected { error },
        } => Err(error.into()),
        ResponsePayload::Boss {
            result: waku_protocol::boss::BossResult::ProjectRejected { error },
        } => Err(error.into()),
        ResponsePayload::Boss { result } => Ok(result),
        other => bail!("unexpected Boss response: {other:?}"),
    }
}

/// Build the `projects resolve` selector: one bare positional, or exactly
/// one explicit kind flag — never both.
fn project_selector(
    positional: &[String],
    opts: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<waku_protocol::projects::ProjectSelector> {
    use waku_protocol::projects::{ProjectSelector, ProjectSelectorFields};
    let kinded = |key: &str| opts.get(key).cloned();
    let fields = ProjectSelectorFields {
        id: kinded("id"),
        name: kinded("name"),
        path: kinded("path"),
    };
    let kinded_count = [&fields.id, &fields.name, &fields.path]
        .into_iter()
        .filter(|field| field.is_some())
        .count();
    match (positional.len(), kinded_count) {
        (1, 0) => Ok(ProjectSelector::Bare(positional[0].clone())),
        (0, 1) => Ok(ProjectSelector::Kinded(fields)),
        (0, 0) => {
            bail!("usage: boss projects resolve SELECTOR | (--id UUID | --name NAME | --path PATH)")
        }
        _ => bail!(
            "a bare selector and explicit selector flags are mutually exclusive — pass exactly one"
        ),
    }
}

fn print_boss(result: waku_protocol::boss::BossResult) -> anyhow::Result<()> {
    if !JSON_OUTPUT.load(Ordering::Relaxed)
        && let waku_protocol::boss::BossResult::Memory {
            proposal: Some(proposal),
            bucket_name,
            ..
        } = &result
    {
        println!(
            "Proposed note for {}:\n\n{}\n\n{}\n\nTo confirm after reconsidering: {}\nExpires in {} seconds; proposing a different note replaces this proposal.",
            bucket_name.as_deref().unwrap_or("this bucket"),
            proposal["text"].as_str().unwrap_or_default(),
            proposal["review"].as_str().unwrap_or_default(),
            proposal["confirmCommand"].as_str().unwrap_or_default(),
            proposal["expiresInSeconds"],
        );
    } else {
        println!("{}", serde_json::to_string_pretty(&result)?);
    }
    Ok(())
}

/// Chain operations get a compact acknowledgement — the full BossState the
/// daemon returns is megabytes for established bosses. `show` prints only
/// the requested chain; mutations print the accepted marker plus ids and
/// status, mirroring the script `op` projection.
fn print_chain_result(
    action: &waku_protocol::chains::ChainOperation,
    result: waku_protocol::boss::BossResult,
) -> anyhow::Result<()> {
    use waku_protocol::chains::ChainOperation;
    let state = match result {
        waku_protocol::boss::BossResult::State { state } => state,
        other => return print_boss(other),
    };
    let chain = state.chains.iter().find(|chain| match &action {
        ChainOperation::Create { request_id, .. } => chain.request_id == *request_id,
        ChainOperation::Show { chain_id }
        | ChainOperation::Control { chain_id, .. }
        | ChainOperation::Revise { chain_id, .. }
        | ChainOperation::Approve { chain_id, .. }
        | ChainOperation::RecordResult { chain_id, .. } => chain.id == *chain_id,
    });
    let value = if matches!(action, ChainOperation::Show { .. }) {
        json!({"type": "chain", "chain": chain})
    } else {
        json!({
            "type": "accepted", "accepted": true,
            "chainId": chain.map(|chain| chain.id),
            "requestId": chain.map(|chain| chain.request_id),
            "revision": chain.map(|chain| chain.revision),
            "definitionVersion": chain.map(|chain| chain.definition_version),
            "status": chain.map(|chain| chain.status),
            "reason": chain.and_then(|chain| chain.reason.clone()),
        })
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

/// Selectable `boss view` slices — kebab-case positional names.
const VIEW_SECTIONS: &[&str] = &[
    "identity",
    "employees",
    "retired-employees",
    "personas",
    "planning",
    "outcomes",
    "deliverables",
    "chains",
    "waves",
    "instruction-pins",
    "outbox",
    "resource-policy",
];

fn print_view_digest(state: &waku_protocol::boss::BossState) -> anyhow::Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "type": "stateDigest",
            "digest": {
                "revision": state.revision,
                "sessionId": state.session_id,
                "counts": {
                    "chains": state.chains.len(),
                    "personas": state.personas.len(),
                    "employees": state.employees.len(),
                    "retiredEmployees": state.retired_employees.len(),
                    "outcomes": state.outcomes.len(),
                    "planning": state.planning.len(),
                    "deliverables": state.deliverables.len(),
                    "waves": state.waves.len(),
                    "instructionPins": state.instruction_pins.len(),
                    "outbox": state.outbox.len() + state.wave_outbox.len(),
                },
            },
            "sections": VIEW_SECTIONS,
            "notes": "boss view SECTION prints that slice; boss view --full prints the complete BossState",
        }))?
    );
    Ok(())
}

fn print_view_section(state: &waku_protocol::boss::BossState, section: &str) -> anyhow::Result<()> {
    let value = match section {
        "identity" => json!({
            "identity": state.identity,
            "personaId": state.persona_id,
            "employeePersonaId": state.employee_persona_id,
            "specialistPersonaIds": state.specialist_persona_ids,
            "sessionId": state.session_id,
            "personaDefaultNotice": state.persona_default_notice,
            "goalsViewedAt": state.goals_viewed_at,
            "nextSequence": state.next_sequence,
            "nextEventId": state.next_event_id,
            "revision": state.revision,
        }),
        "employees" => json!({"employees": state.employees}),
        "retired-employees" => json!({"retiredEmployees": state.retired_employees}),
        "personas" => json!({"personas": state.personas}),
        "planning" => json!({"planning": state.planning}),
        "outcomes" => json!({"outcomes": state.outcomes}),
        "deliverables" => json!({"deliverables": state.deliverables}),
        "chains" => json!({"chains": state.chains}),
        "waves" => json!({"waves": state.waves}),
        "instruction-pins" => json!({"instructionPins": state.instruction_pins}),
        "outbox" => json!({"outbox": state.outbox, "waveOutbox": state.wave_outbox}),
        "resource-policy" => json!({"resourcePolicy": state.resource_policy}),
        _ => bail!(
            "unknown section `{section}` — expected one of: {}",
            VIEW_SECTIONS.join(", ")
        ),
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

/// `scratch [NAME | --name NAME] | scratch list` — the daemon owns the
/// folder and its lifecycle; this only chooses which operation to ask for.
fn scratch_operation(
    args: Vec<String>,
) -> anyhow::Result<waku_protocol::scratch::ScratchOperation> {
    if args.first().is_some_and(|arg| arg == "list") {
        if args.len() > 1 {
            bail!("usage: goddard-agent scratch list");
        }
        return Ok(waku_protocol::scratch::ScratchOperation::List);
    }
    let (pos, opts) = flags(args, &["name"], true)?;
    if pos.len() > 1 {
        bail!("usage: goddard-agent scratch [NAME | --name NAME] | scratch list");
    }
    Ok(waku_protocol::scratch::ScratchOperation::Get {
        name: opts.get("name").cloned().or_else(|| pos.into_iter().next()),
    })
}

fn computer_command(arguments: &[String]) -> anyhow::Result<Command> {
    let (action, args) = arguments
        .split_first()
        .ok_or_else(|| anyhow!("run goddard-agent computer --help"))?;
    match action.as_str() {
        "reset" if args.is_empty() => Ok(Command::AgentComputerUseReset),
        "js" => {
            let (_, opts) = flags(
                args.to_vec(),
                &["text", "file", "timeout-ms", "title"],
                false,
            )?;
            let code = raw_input(&opts)?;
            if code.len() > 1024 * 1024 {
                bail!("JavaScript source exceeds 1048576 bytes");
            }
            Ok(Command::AgentComputerUse {
                code,
                timeout_ms: opts
                    .get("timeout-ms")
                    .map(|v| {
                        v.parse()
                            .context("--timeout-ms must be an unsigned integer")
                    })
                    .transpose()?,
                title: opts.get("title").cloned(),
            })
        }
        "run" => {
            let (_, opts) = flags(args.to_vec(), &["json", "json-file"], false)?;
            let payload = json_input(&opts)?;
            if payload.len() > 64 * 1024 {
                bail!("browser request exceeds 65536 bytes");
            }
            let request: ComputerUseRunRequest =
                serde_json::from_str(&payload).context("invalid computer run request")?;
            Ok(Command::AgentComputerUseRun { request })
        }
        _ => bail!(
            "use computer js --file SCRIPT.js, computer run --json-file REQUEST.json, or computer reset"
        ),
    }
}

fn computer(arguments: Vec<String>) -> anyhow::Result<()> {
    let command = computer_command(&arguments)?;
    // Bound the caller too: an unhealthy daemon must not strand the shell or
    // its resource supervisor. The service owns cancellation and action safety;
    // a lost wire response remains ambiguous and must never be replayed.
    let budget_ms = match &command {
        Command::AgentComputerUse { timeout_ms, .. } => timeout_ms.unwrap_or(300_000).min(300_000),
        // The bounded browser runner has a separate 10-second cleanup call.
        Command::AgentComputerUseRun { request } => {
            request.timeout_ms.unwrap_or(60_000).min(120_000) + 10_000
        }
        Command::AgentComputerUseReset => 10_000,
        _ => unreachable!(),
    };
    match connect()?.request_with_timeout(
        request_session_id(),
        Uuid::nil(),
        command,
        Some(std::time::Duration::from_millis(budget_ms + 2_000)),
    )? {
        ResponsePayload::AgentComputerUseResult { result } => {
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result["isError"] == true {
                bail!("computer-use JavaScript failed; see the result above");
            }
            Ok(())
        }
        other => bail!("daemon returned an unexpected response: {other:?}"),
    }
}

fn command(action: Option<&str>, payload: Option<String>) -> anyhow::Result<()> {
    let request = match action {
        Some("list") => Command::ListCustomCommands,
        Some("upsert") => Command::UpsertCustomCommand {
            command: upsert_payload(&payload)?,
        },
        Some("remove") => {
            let payload: CommandRemovePayload = serde_json::from_str(
                payload
                    .as_deref()
                    .ok_or_else(|| anyhow!("`command remove` takes one JSON object argument"))?,
            )
            .context(
                "`command remove` takes a JSON object; run `goddard-agent schema` for its shape",
            )?;
            Command::RemoveCustomCommand {
                id: payload.id,
                name: payload.name,
            }
        }
        _ => bail!("`command` takes one of `list`, `upsert`, or `remove`"),
    };
    match connect()?.request(request_session_id(), Uuid::nil(), request)? {
        ResponsePayload::CustomCommands { commands } => {
            println!("{}", serde_json::to_string_pretty(&commands)?);
            Ok(())
        }
        other => bail!("daemon returned an unexpected response: {other:?}"),
    }
}

fn upsert_payload(payload: &Option<String>) -> anyhow::Result<CustomCommand> {
    let payload: CommandUpsertPayload = serde_json::from_str(
        payload
            .as_deref()
            .ok_or_else(|| anyhow!("`command upsert` takes one JSON object argument"))?,
    )
    .context("`command upsert` takes a JSON object; run `goddard-agent schema` for its shape")?;
    if payload.script.trim().is_empty() {
        bail!("`command upsert` requires a non-empty `script`");
    }
    Ok(CustomCommand {
        id: payload.id.unwrap_or_else(Uuid::nil),
        name: payload.name,
        icon: payload.icon.unwrap_or_default(),
        shell: payload.shell,
        script: payload.script,
        close_on_success: payload.close_on_success,
        created_by_task: None,
    })
}

#[cfg(test)]
fn build_command(subcommand: &str, payload: &str) -> anyhow::Result<Command> {
    match subcommand {
        "boss" => Ok(Command::Boss {
            operation: parse_boss_operation(payload)?,
        }),
        "create" => {
            let payload: CreatePayload = serde_json::from_str(payload).context(
                "`create` takes a JSON object; run `goddard-agent schema` for its shape",
            )?;
            Ok(Command::AgentCreateSession {
                provider: payload.provider.as_deref().map(provider_kind).transpose()?,
                model: payload.model,
                project: payload.project,
                workspace: match payload.workspace {
                    AgentWorkspaceArg::Local => AgentWorkspace::Local,
                    AgentWorkspaceArg::Worktree => AgentWorkspace::Worktree,
                },
                base_branch: payload.base_branch,
                prompt: payload.prompt,
                title: payload.title,
                reasoning_effort: payload.reasoning_effort,
                service_tier: payload.service_tier,
                context_window: payload.context_window,
            })
        }
        "prompt" => {
            let payload: PromptPayload = serde_json::from_str(payload).context(
                "`prompt` takes a JSON object; run `goddard-agent schema` for its shape",
            )?;
            let provider = payload.provider.as_deref().map(provider_kind).transpose()?;
            Ok(Command::AgentPrompt {
                task_id: payload.task_id,
                thread_id: payload.thread_id,
                provider,
                prompt: payload.prompt,
                delivery: match payload.delivery {
                    DeliveryArg::Interrupt => AgentPromptDelivery::Interrupt,
                    DeliveryArg::Queue => AgentPromptDelivery::Queue,
                    DeliveryArg::Steer => AgentPromptDelivery::Steer,
                },
            })
        }
        "rename" => {
            let payload: RenamePayload = serde_json::from_str(payload)
                .context("`rename` takes a JSON object with a title")?;
            Ok(Command::AgentRenameSelf {
                title: payload.title,
            })
        }
        "archive" => {
            let payload: ArchivePayload = serde_json::from_str(payload)
                .context("`archive` takes a JSON object with task_ids")?;
            Ok(Command::AgentProposeArchive {
                task_ids: payload.task_ids,
                reason: payload.reason,
            })
        }
        "read" => {
            let payload: ReadPayload = serde_json::from_str(payload)
                .context("`read` takes a JSON object; run `goddard-agent schema` for its shape")?;
            let provider = payload.provider.as_deref().map(provider_kind).transpose()?;
            Ok(Command::AgentReadSession {
                task_id: payload.task_id,
                thread_id: payload.thread_id,
                provider,
                turn: payload.turn,
            })
        }
        "search" => {
            let payload: SearchPayload = serde_json::from_str(payload).context(
                "`search` takes a JSON object; run `goddard-agent schema` for its shape",
            )?;
            Ok(Command::AgentSearchSessions {
                query: payload.query,
                last_turns: payload.last_turns,
                project: None,
                all_projects: false,
            })
        }
        "map" => {
            let payload: ProjectMapPayload = serde_json::from_str(payload)
                .context("`map` takes a JSON object; run `goddard-agent schema` for its shape")?;
            Ok(Command::AgentProjectMap {
                query: payload.query,
                path: payload.path,
                max_tokens: payload.max_tokens,
                intent: payload.intent,
                anchors: payload.anchors,
                known_paths: payload.known_paths,
            })
        }
        "ask" => Ok(Command::AgentAsk {
            questions: ask_questions(payload)?,
        }),
        _ => unreachable!("checked by run()"),
    }
}

#[cfg(test)]
fn parse_boss_operation(payload: &str) -> anyhow::Result<waku_protocol::boss::BossOperation> {
    #[derive(Deserialize)]
    struct Header {
        #[serde(rename = "type")]
        operation: String,
    }
    let header: Header = serde_json::from_str(payload).context("invalid Boss operation JSON")?;
    let operation = header.operation.as_str();
    if matches!(
        operation,
        "markDeliverableViewed"
            | "markGoalsViewed"
            | "pinDeliverable"
            | "sweepDeliverable"
            | "archiveDeliverable"
    ) {
        bail!(
            "{operation} is client-owned sidebar state and is not available through the agent CLI"
        );
    }
    if matches!(operation, "view" | "roster" | "context") {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
        enum NoInputBossOperation {
            View,
            Roster,
            Context,
        }
        let _: NoInputBossOperation =
            serde_json::from_str(payload).context("no-input Boss operation accepts no fields")?;
    }
    serde_json::from_str(payload)
        .context("`boss` takes a typed JSON operation; run `goddard-agent schema`")
}

/// One line appended to `search` output so the agent knows how to turn a
/// hit into a transcript link — the app renders `[title](goddard://task/<id>)`
/// as a link that opens that task, and `?message=<message_id>` scrolls it to
/// the matched message.
fn session_link_hint() -> String {
    format!(
        "Reference a task in your reply as [title]({}<task_id>) and Goddard renders it as a link that opens the task. With a search hit's messageId, [title]({}<task_id>?message=<message_id>) lands on the matched message.",
        waku_protocol::TASK_LINK_PREFIX,
        waku_protocol::TASK_LINK_PREFIX
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
struct AskOption {
    label: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
struct AskQuestion {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    header: Option<String>,
    question: String,
    #[serde(default)]
    options: Vec<AskOption>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskPayload {
    questions: Vec<AskQuestion>,
}

/// Parse the `ask` payload into the wire question shape — ids and headers
/// default like the provider drivers' own translation layers.
fn ask_questions(payload: &str) -> anyhow::Result<Vec<UserInputQuestion>> {
    let payload: AskPayload = serde_json::from_str(payload)
        .context("`ask` takes a JSON object; run `goddard-agent schema` for its shape")?;
    if payload.questions.is_empty() {
        bail!("`ask` requires at least one question");
    }
    payload
        .questions
        .into_iter()
        .enumerate()
        .map(|(index, question)| {
            if question.question.trim().is_empty() {
                bail!("question {index} has no text");
            }
            Ok(UserInputQuestion {
                id: question
                    .id
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| format!("question-{index}")),
                header: question
                    .header
                    .filter(|header| !header.trim().is_empty())
                    .unwrap_or_else(|| "Question".to_owned()),
                question: question.question,
                options: question
                    .options
                    .into_iter()
                    .filter(|option| !option.label.trim().is_empty())
                    .map(|option| UserInputOption {
                        label: option.label,
                        description: option
                            .description
                            .filter(|description| !description.trim().is_empty()),
                    })
                    .collect(),
                multi_select: question.multi_select,
            })
        })
        .collect()
}

fn provider_kind(id: &str) -> anyhow::Result<ProviderKind> {
    let normalized = id.trim().to_ascii_lowercase();
    ProviderKind::ALL
        .iter()
        .copied()
        .find(|kind| kind.id() == normalized)
        .ok_or_else(|| {
            let known = ProviderKind::ALL
                .iter()
                .copied()
                .map(ProviderKind::id)
                .collect::<Vec<_>>()
                .join(", ");
            anyhow!("unknown provider `{id}`; expected one of: {known}")
        })
}

fn connect() -> anyhow::Result<transport::AgentClient> {
    transport::AgentClient::connect()
}

fn request_session_id() -> Uuid {
    std::env::var(AGENT_TASK_ENV)
        .ok()
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(Uuid::nil)
}

#[cfg(test)]
mod tests {
    #[test]
    fn project_resolve_args_enforce_exactly_one_selector_form() {
        use waku_protocol::projects::ProjectSelector;
        // One bare positional or exactly one kinded flag — never a mix.
        let bare =
            super::project_selector(&["alpha".to_owned()], &std::collections::BTreeMap::new())
                .unwrap();
        assert_eq!(bare, ProjectSelector::Bare("alpha".into()));
        let kinded = super::project_selector(
            &[],
            &std::collections::BTreeMap::from([("name".to_owned(), "alpha".to_owned())]),
        )
        .unwrap();
        assert_eq!(
            kinded,
            ProjectSelector::Kinded(waku_protocol::projects::ProjectSelectorFields {
                name: Some("alpha".into()),
                ..Default::default()
            })
        );
        for (pos, opts) in [
            (
                vec!["alpha".to_owned()],
                std::collections::BTreeMap::from([("name".to_owned(), "alpha".to_owned())]),
            ),
            (
                vec![],
                std::collections::BTreeMap::from([
                    (
                        "id".to_owned(),
                        "11111111-1111-4111-8111-111111111111".to_owned(),
                    ),
                    ("name".to_owned(), "alpha".to_owned()),
                ]),
            ),
            (vec![], std::collections::BTreeMap::new()),
            (
                vec!["a".to_owned(), "b".to_owned()],
                std::collections::BTreeMap::new(),
            ),
        ] {
            assert!(
                super::project_selector(&pos, &opts).is_err(),
                "{pos:?} + {opts:?} must reject"
            );
        }
    }

    #[test]
    fn computer_commands_accept_js_and_bounded_run_payloads_without_task_selectors() {
        let command = super::computer_command(&[
            "js".into(),
            "--text".into(),
            "var value = 42".into(),
            "--timeout-ms".into(),
            "1000".into(),
            "--title".into(),
            "Initialize".into(),
        ])
        .unwrap();
        assert!(matches!(
            command,
            Command::AgentComputerUse {
                timeout_ms: Some(1000),
                ..
            }
        ));
        assert!(matches!(
            super::computer_command(&["reset".into()]).unwrap(),
            Command::AgentComputerUseReset
        ));
        assert!(super::computer_command(&["reset".into(), "{}".into()]).is_err());
        assert!(
            super::computer_command(&["js".into(), r#"{"code":"1","task_id":"foreign"}"#.into()])
                .is_err()
        );
        let run = super::computer_command(&[
            "run".into(),
            "--json".into(),
            r#"{"url":"https://example.test/form","goal":"Fill the form","values":{"Email":"user@example.test"},"verify":{"textContains":["Saved"]}}"#.into(),
        ])
        .unwrap();
        assert!(matches!(
            run,
            Command::AgentComputerUseRun { request }
                if request.url == "https://example.test/form"
                    && request.values.get("Email").is_some_and(|value| value == "user@example.test")
        ));
        assert!(
            super::computer_command(&[
                "run".into(),
                r#"{"url":"https://example.test","goal":"x","task_id":"foreign"}"#.into()
            ])
            .is_err()
        );
    }

    use super::*;

    #[test]
    fn a_create_payload_becomes_an_agent_create_command() {
        let command = build_command(
            "create",
            r#"{"provider":"codex","model":"default","project":"/tmp/project","workspace":"worktree","base_branch":"main","prompt":"Summarize the diff","reasoning_effort":"high"}"#,
        )
        .expect("a valid create payload parses");

        match command {
            Command::AgentCreateSession {
                provider,
                model,
                project,
                workspace,
                base_branch,
                prompt,
                reasoning_effort,
                service_tier,
                context_window,
                ..
            } => {
                assert_eq!(provider, Some(ProviderKind::Codex));
                assert_eq!(model.as_deref(), Some("default"));
                assert_eq!(project, PathBuf::from("/tmp/project"));
                assert_eq!(workspace, AgentWorkspace::Worktree);
                assert_eq!(base_branch.as_deref(), Some("main"));
                assert_eq!(prompt, "Summarize the diff");
                assert_eq!(reasoning_effort.as_deref(), Some("high"));
                assert_eq!(service_tier, None);
                assert_eq!(context_window, None);
            }
            other => panic!("expected AgentCreateSession, got {other:?}"),
        }
    }

    #[test]
    fn a_create_payload_may_omit_provider_model_and_traits_to_inherit() {
        let command = build_command(
            "create",
            r#"{"project":"/tmp/project","workspace":"local","prompt":"Summarize the diff"}"#,
        )
        .expect("a create payload without provider or traits parses");

        match command {
            Command::AgentCreateSession {
                provider,
                model,
                reasoning_effort,
                service_tier,
                context_window,
                ..
            } => {
                assert_eq!(provider, None);
                assert_eq!(model, None);
                assert_eq!(reasoning_effort, None);
                assert_eq!(service_tier, None);
                assert_eq!(context_window, None);
            }
            other => panic!("expected AgentCreateSession, got {other:?}"),
        }
    }

    #[test]
    fn a_prompt_payload_defaults_to_interrupt_delivery() {
        let task_id = Uuid::new_v4();
        let payload = format!(r#"{{"task_id":"{task_id}","prompt":"status?"}}"#);
        let command = build_command("prompt", &payload).expect("a task-id prompt parses");

        match command {
            Command::AgentPrompt {
                task_id: target,
                thread_id,
                prompt,
                delivery,
                ..
            } => {
                assert_eq!(target, Some(task_id));
                assert_eq!(thread_id, None);
                assert_eq!(prompt, "status?");
                assert_eq!(delivery, AgentPromptDelivery::Interrupt);
            }
            other => panic!("expected AgentPrompt, got {other:?}"),
        }
    }

    #[test]
    fn a_read_payload_becomes_an_agent_read_command() {
        let task_id = Uuid::new_v4();
        let payload = format!(r#"{{"task_id":"{task_id}","turn":3}}"#);
        let command = build_command("read", &payload).expect("a task-id read parses");

        match command {
            Command::AgentReadSession {
                task_id: target,
                thread_id,
                provider,
                turn,
            } => {
                assert_eq!(target, Some(task_id));
                assert_eq!(thread_id, None);
                assert_eq!(provider, None);
                assert_eq!(turn, Some(3));
            }
            other => panic!("expected AgentReadSession, got {other:?}"),
        }

        // An empty payload reads the caller's own task — the daemon
        // resolves the scoped credential.
        let command = build_command("read", "{}").expect("a bare read parses");
        match command {
            Command::AgentReadSession {
                task_id,
                thread_id,
                provider,
                turn,
            } => {
                assert_eq!(
                    (task_id, thread_id, provider, turn),
                    (None, None, None, None)
                );
            }
            other => panic!("expected AgentReadSession, got {other:?}"),
        }
    }

    #[test]
    fn a_search_payload_becomes_an_agent_search_command() {
        let command = build_command("search", r#"{"query":"status:idle retry logic"}"#)
            .expect("a query payload parses");

        match command {
            Command::AgentSearchSessions {
                query, last_turns, ..
            } => {
                assert_eq!(query, "status:idle retry logic");
                assert_eq!(last_turns, None);
            }
            other => panic!("expected AgentSearchSessions, got {other:?}"),
        }
        assert!(build_command("search", "{}").is_err());
    }

    #[test]
    fn search_accepts_one_positional_query_and_rejects_ambiguous_queries() {
        for args in [
            vec!["jsxImportSource".into()],
            vec!["--text".into(), "jsxImportSource".into()],
        ] {
            assert!(
                matches!(search_arguments(args).unwrap(), Command::AgentSearchSessions { query, last_turns: None, project: None, all_projects: false } if query == "jsxImportSource")
            );
        }
        assert!(matches!(
            search_arguments(vec!["--project".into(), "/my repo".into(), "query".into()]).unwrap(),
            Command::AgentSearchSessions { project: Some(project), all_projects: false, .. }
                if project == "/my repo"
        ));
        assert!(
            search_arguments(vec!["--all-projects".into(), "project:repo query".into(),]).is_err()
        );
        assert!(
            search_arguments(vec!["one".into(), "two".into()])
                .unwrap_err()
                .to_string()
                .contains("at most one positional query")
        );
        assert!(
            search_arguments(vec!["one".into(), "--text".into(), "two".into()])
                .unwrap_err()
                .to_string()
                .contains("positional query or --text/--file")
        );
        assert!(
            search_arguments(vec!["one".into(), "--file".into(), "query.txt".into()])
                .unwrap_err()
                .to_string()
                .contains("positional query or --text/--file")
        );
    }

    #[test]
    fn a_map_payload_carries_the_agent_retrieval_hints() {
        let command = build_command(
            "map",
            r#"{"query":"What controls expiry?","path":"src/auth","intent":"change","anchors":["Session::refresh"],"known_paths":["src/auth/session.rs"],"max_tokens":1800}"#,
        )
        .expect("a valid map request parses");
        match command {
            Command::AgentProjectMap {
                query,
                path,
                max_tokens,
                intent,
                anchors,
                known_paths,
            } => {
                assert_eq!(query, "What controls expiry?");
                assert_eq!(path.as_deref(), Some(std::path::Path::new("src/auth")));
                assert_eq!(max_tokens, Some(1800));
                assert_eq!(intent, ProjectMapIntent::Change);
                assert_eq!(anchors, ["Session::refresh"]);
                assert_eq!(known_paths, [PathBuf::from("src/auth/session.rs")]);
            }
            other => panic!("expected AgentProjectMap, got {other:?}"),
        }
        assert!(build_command("map", "{}").is_err());
        assert!(build_command("map", r#"{"query":"x","intent":"scope"}"#).is_err());
    }

    #[test]
    fn a_search_payload_may_confine_the_scan_to_the_last_turns() {
        let command = build_command("search", r#"{"query":"retry logic","last_turns":2}"#)
            .expect("a last_turns payload parses");

        match command {
            Command::AgentSearchSessions {
                query, last_turns, ..
            } => {
                assert_eq!(query, "retry logic");
                assert_eq!(last_turns, Some(2));
            }
            other => panic!("expected AgentSearchSessions, got {other:?}"),
        }
    }

    #[test]
    fn rename_payload_only_carries_a_title() {
        let command = build_command("rename", r#"{"title":"My task"}"#).unwrap();
        assert!(matches!(command, Command::AgentRenameSelf { title } if title == "My task"));
        assert!(build_command("rename", "{}").is_err());
    }

    #[test]
    fn an_archive_payload_carries_task_ids_and_an_optional_reason() {
        let id = Uuid::new_v4();
        let command = build_command(
            "archive",
            &format!(r#"{{"task_ids":["{id}"],"reason":"work landed"}}"#),
        )
        .unwrap();
        assert!(matches!(
            command,
            Command::AgentProposeArchive { task_ids, reason }
                if task_ids == [id] && reason.as_deref() == Some("work landed")
        ));
        let command = build_command("archive", &format!(r#"{{"task_ids":["{id}"]}}"#)).unwrap();
        assert!(matches!(
            command,
            Command::AgentProposeArchive { task_ids, reason: None } if task_ids == [id]
        ));
        assert!(build_command("archive", "{}").is_err());
        assert!(build_command("archive", r#"{"task_ids":"not-a-list"}"#).is_err());
    }

    #[test]
    fn the_link_hint_names_the_task_link_format() {
        let hint = session_link_hint();
        assert!(hint.contains(waku_protocol::TASK_LINK_PREFIX));
        assert!(hint.contains("messageId"));
        assert!(hint.contains("?message="));
    }

    #[test]
    fn a_prompt_payload_accepts_a_thread_id_with_a_provider_and_steer() {
        let command = build_command(
            "prompt",
            r#"{"thread_id":"thread-9","provider":"claude","prompt":"keep going","delivery":"steer"}"#,
        )
        .expect("a thread-id prompt parses");

        match command {
            Command::AgentPrompt {
                task_id,
                thread_id,
                provider,
                delivery,
                ..
            } => {
                assert_eq!(task_id, None);
                assert_eq!(thread_id.as_deref(), Some("thread-9"));
                assert_eq!(provider, Some(ProviderKind::Claude));
                assert_eq!(delivery, AgentPromptDelivery::Steer);
            }
            other => panic!("expected AgentPrompt, got {other:?}"),
        }
    }

    #[test]
    fn an_ask_payload_becomes_an_agent_ask_command_with_defaults() {
        let command = build_command(
            "ask",
            r#"{"questions":[{"question":"Which environment?","options":[{"label":"Staging"},{"label":"Production","description":"Requires sign-off"}],"multiSelect":false},{"id":"confirm","header":"Deploy","question":"Ship it?"}]}"#,
        )
        .expect("a valid ask payload parses");

        match command {
            Command::AgentAsk { questions } => {
                assert_eq!(questions.len(), 2);
                assert_eq!(questions[0].id, "question-0");
                assert_eq!(questions[0].header, "Question");
                assert_eq!(questions[0].options.len(), 2);
                assert_eq!(
                    questions[0].options[1].description.as_deref(),
                    Some("Requires sign-off")
                );
                assert!(!questions[0].multi_select);
                assert_eq!(questions[1].id, "confirm");
                assert_eq!(questions[1].header, "Deploy");
                assert!(questions[1].options.is_empty());
            }
            other => panic!("expected AgentAsk, got {other:?}"),
        }
    }

    #[test]
    fn an_ask_payload_rejects_empty_and_blank_questions() {
        assert!(build_command("ask", r#"{"questions":[]}"#).is_err());
        assert!(build_command("ask", r#"{"questions":[{"question":"  "}]}"#).is_err());
    }

    #[test]
    fn malformed_json_and_unknown_providers_are_errors() {
        assert!(build_command("create", "not json").is_err());
        assert!(
            build_command(
                "create",
                r#"{"provider":"hal","model":"default","project":"/tmp","workspace":"local","prompt":"x"}"#,
            )
            .is_err()
        );
        assert!(build_command("prompt", r#"{"delivery":"sideways","prompt":"x"}"#).is_err());
    }

    #[test]
    fn an_upsert_payload_becomes_a_custom_command() {
        let id = Uuid::new_v4();
        let payload = format!(
            r#"{{"id":"{id}","name":"Deploy staging","icon":"zap","script":"./deploy","close_on_success":true}}"#
        );
        let command = upsert_payload(&Some(payload)).expect("a valid upsert parses");
        assert_eq!(command.id, id);
        assert_eq!(command.name.as_deref(), Some("Deploy staging"));
        assert_eq!(command.icon, CustomCommandIcon::Zap);
        assert_eq!(command.script, "./deploy");
        assert!(command.close_on_success);
        assert_eq!(command.created_by_task, None);
    }

    #[test]
    fn an_upsert_without_an_id_or_defaults_still_parses() {
        let command = upsert_payload(&Some(r#"{"script":"echo hi"}"#.to_owned()))
            .expect("only the script is required");
        assert!(command.id.is_nil());
        assert_eq!(command.name, None);
        assert_eq!(command.icon, CustomCommandIcon::Terminal);
        assert!(!command.close_on_success);
    }

    #[test]
    fn an_upsert_rejects_blank_scripts_and_bad_icons() {
        assert!(upsert_payload(&Some(r#"{"script":"  "}"#.to_owned())).is_err());
        assert!(upsert_payload(&Some(r#"{"script":"x","icon":"banana"}"#.to_owned())).is_err());
        assert!(upsert_payload(&None).is_err());
    }

    #[test]
    fn help_and_schema_state_the_explicit_request_contract() {
        let schema = serde_json::to_string(&schema()).unwrap();
        for text in [USAGE, &schema] {
            assert!(
                text.contains("explicitly asked"),
                "the agent contract must appear in every surface"
            );
            assert!(
                text.contains("no per-call approval"),
                "the absence of an approval gate must be documented"
            );
        }
        assert!(USAGE.contains("goddard-agent map"));
        assert!(schema.contains("\"--anchors\""));
        let blocker = leaf_schema("boss report-blocker");
        let description = blocker["inputs"]["description"].as_str().unwrap();
        assert!(!description.is_empty());
        assert!(blocker["help"].as_str().unwrap().contains(description));
        // The schema stays machine-readable.
        let _: serde_json::Value = serde_json::from_str(&schema).unwrap();
    }

    #[test]
    fn everyday_flags_enforce_exact_inputs_and_preserve_text() {
        let (_, attention) = flags(
            vec!["--needs-attention".into()],
            &["needs-attention"],
            false,
        )
        .unwrap();
        assert!(attention.contains_key("needs-attention"));
        let (_, authority) =
            flags(vec!["--boss-authority".into()], &["boss-authority"], false).unwrap();
        assert!(authority.contains_key("boss-authority"));
        assert!(flags(vec!["--boss-authority".into()], &["text"], false).is_err());

        let (_, options) = flags(
            vec!["--text".into(), "line one\n$literal `tick`\n".into()],
            &["text", "file"],
            false,
        )
        .unwrap();
        assert_eq!(raw_input(&options).unwrap(), "line one\n$literal `tick`\n");
        assert!(raw_input(&std::collections::BTreeMap::new()).is_err());
        let (_, both) = flags(
            vec!["--text".into(), "a".into(), "--file".into(), "b".into()],
            &["text", "file"],
            false,
        )
        .unwrap();
        assert!(raw_input(&both).is_err());
        assert!(flags(vec!["--misspelled".into()], &["text"], false).is_err());
        assert!(
            flags(
                vec!["--text".into(), "a".into(), "--text".into(), "b".into()],
                &["text"],
                false
            )
            .is_err()
        );
        assert!(
            build_command(
                "create",
                r#"{"project":"/tmp","workspace":"local","prompt":"x","misspelled":true}"#
            )
            .is_err()
        );
        assert!(
            build_command(
                "create",
                r#"{"project":"/tmp","workspace":"local","prompt":"x","prompt":"y"}"#
            )
            .is_err()
        );
        assert!(build_command("boss", r#"{"type":"pinDeliverable","id":"00000000-0000-0000-0000-000000000001","pinned":true}"#).is_err());
        let exported = schema();
        assert!(exported["commands"]["boss summon"].is_null());
        assert!(exported["commands"]["boss assist"]["inputs"]["--outcome-id"].is_null());
        assert!(exported["commands"]["boss act"]["inputs"]["--work-goal"].is_null());
        let summon_help = help::guide(&exported, "boss act");
        let summon_syntax = summon_help["cards"][0]["syntax"].as_str().unwrap();
        assert!(summon_syntax.contains("--needs-attention"));
        assert!(!summon_syntax.contains("--needs-attention VALUE"));
        assert!(summon_syntax.contains("--boss-authority"));
        assert!(!summon_syntax.contains("--boss-authority VALUE"));
        assert!(exported["commands"]["map"]["inputs"]["--anchors"].is_object());
        assert!(
            exported.get("boss").is_none(),
            "the old Boss union is not in discovery"
        );
    }

    #[test]
    fn every_advertised_leaf_has_specific_inputs_and_outputs() {
        let commands = schema()["commands"].as_object().unwrap().clone();
        assert!(!commands.contains_key("boss file"));
        assert!(!commands.contains_key("boss employee stop"));
        for (path, leaf) in &commands {
            assert_eq!(
                leaf["command"].as_str(),
                Some(path.as_str()),
                "schema command path mismatch"
            );
            assert!(
                leaf["inputs"].is_object(),
                "{path} must describe its inputs"
            );
            assert!(
                leaf["outputs"].is_object(),
                "{path} must describe its output"
            );
            assert!(leaf["example"].is_string(), "{path} must have an example");
            assert!(
                leaf["inputs"].get("input").is_none(),
                "{path} must not use the old generic input placeholder"
            );
        }
    }

    fn args(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn wireframe_help_example_validates_with_the_document_parser() {
        let contracts = schema();
        let guide = help::guide(&contracts, "wireframe");
        let reference = guide["formatGuide"].as_str().unwrap();
        assert_eq!(contracts["commands"]["wireframe"]["formatGuide"], reference);
        assert!(help::render(&guide).contains(reference));
        let lf = reference.replace("\r\n", "\n");
        for reference in [lf.clone(), lf.replace('\n', "\r\n")] {
            let example = reference
                .split_once("```json")
                .unwrap()
                .1
                .split_once("```")
                .unwrap()
                .0;
            let document = waku_protocol::wireframe::Wireframe::parse(example).unwrap();
            assert!(!document.screens.is_empty());
            let html = reference
                .split_once("```html")
                .unwrap()
                .1
                .split_once("```")
                .unwrap()
                .0;
            let document = waku_protocol::wireframe_html::HtmlWireframe::parse(html).unwrap();
            assert!(document.anchor("tasks", "sidebar").is_some());
        }
    }

    #[test]
    fn memory_confirmation_requires_only_the_returned_proposal_id() {
        let id = Uuid::new_v4();
        for command in ["memory", "boss memory"] {
            assert!(
                matches!(memory_leaf(command, "confirm", vec![id.to_string()]).unwrap(),
                waku_protocol::boss::MemoryOperation::Confirm { proposal_id } if proposal_id == id)
            );
            for args in [
                vec![id.to_string(), "--yes".into()],
                vec![id.to_string(), "--project".into(), "other".into()],
                vec!["invented".into()],
            ] {
                assert!(memory_leaf(command, "confirm", args).is_err());
            }
            assert!(!leaf_schema(&format!("{command} confirm")).is_null());
        }
        assert!(
            serde_json::from_value::<waku_protocol::boss::MemoryOperation>(
                json!({"type":"confirm","proposalId":id,"text":"replacement"})
            )
            .is_err()
        );
    }

    #[test]
    fn discovery_serves_local_read_only_documentation() {
        // Root orientation — the audited --help/-h/help and bare-command
        // failures all resolve locally, before any daemon contact.
        for invocation in [
            vec![],
            vec!["--help"],
            vec!["-h"],
            vec!["help"],
            vec!["schema"],
            vec!["schema", "--all"],
        ] {
            assert!(
                discovery(&args(&invocation)).unwrap(),
                "{invocation:?} must produce documentation"
            );
        }
        // The comprehensive Boss guide: bare family, explicit help, and the
        // machine contract.
        for invocation in [
            vec!["boss"],
            vec!["boss", "--help"],
            vec!["boss", "--schema"],
        ] {
            assert!(
                discovery(&args(&invocation)).unwrap(),
                "{invocation:?} must produce the Boss guide"
            );
        }
        // Focused family and leaf help, including the previously unregistered
        // `boss resume` and `computer run` surfaces.
        for invocation in [
            vec!["boss", "employee", "--help"],
            vec!["boss", "employee", "--schema"],
            vec!["boss", "persona", "--help"],
            vec!["boss", "memory", "--help"],
            vec!["boss", "resume", "--help"],
            vec!["boss", "resume", "--schema"],
            vec!["computer", "--help"],
            vec!["computer", "run", "--help"],
            vec!["computer", "run", "--schema"],
            vec!["prompt", "--help"],
            vec!["prompt", "--schema"],
            vec!["read", "--help"],
            vec!["memory", "record", "--help"],
            vec!["merge", "submit", "--help"],
        ] {
            assert!(
                discovery(&args(&invocation)).unwrap(),
                "{invocation:?} must produce focused documentation"
            );
        }
    }

    #[test]
    fn every_advertised_boss_leaf_dispatches_through_a_guarded_action() {
        // Regression: `boss resume` was implemented and advertised yet absent
        // from the dispatch guard. Every schema leaf's boss action must be
        // routable; an advertised leaf with no action can never execute.
        let commands = schema()["commands"].as_object().unwrap().clone();
        for path in commands.keys().filter(|path| path.starts_with("boss ")) {
            let action = path.split_whitespace().nth(1).unwrap();
            assert!(
                BOSS_ACTIONS.contains(&action),
                "{path} is advertised but `boss {action}` has no dispatch"
            );
        }
        // The guard stays honest: every listed action still names a real
        // family — a renamed leaf must not leave a dead action behind.
        for action in BOSS_ACTIONS {
            assert!(
                commands
                    .keys()
                    .any(|path| path.starts_with(&format!("boss {action} "))
                        || *path == format!("boss {action}")),
                "dispatch action `{action}` has no advertised leaf"
            );
        }
    }

    #[test]
    fn retired_whole_operation_payloads_fail_before_side_effects() {
        for invocation in [
            vec!["boss", r#"{"type":"view"}"#],
            vec!["prompt", r#"{"task_id":"x","prompt":"y"}"#],
            vec!["read", r#"{"turn":3}"#],
            vec![
                "create",
                r#"{"project":"/tmp","prompt":"secret-marker-payload"}"#,
            ],
            vec!["boss", "summon", r#"{"jobTitle":"secret-marker-payload"}"#],
            vec!["ask", r#"[{"question":"x"}]"#],
            vec!["computer", "js", "--stdin"],
            vec!["computer", "run", r#"{"url":"https://x","goal":"g"}"#],
        ] {
            let arguments = args(&invocation);
            let error = reject_retired_payloads(&arguments).unwrap_err();
            let message = format!("{error:#}");
            assert!(
                message.contains("whole-operation JSON invocation is retired"),
                "{invocation:?} must name the retired route: {message}"
            );
            assert!(
                message.contains("--help"),
                "{invocation:?} must name a recovery path: {message}"
            );
            assert!(
                !message.contains("secret-marker-payload"),
                "{invocation:?} error must not echo the payload: {message}"
            );
        }
        // Documented structured data inputs and script sources are not the
        // retired route — they must keep working.
        for invocation in [
            vec![
                "boss",
                "memory",
                "record",
                "--json",
                r#"{"kind":"fact","text":"t","retryKey":"k"}"#,
            ],
            vec![
                "resource",
                "run",
                "--json",
                r#"{"resources":{},"purpose":"p"}"#,
                "--",
                "make",
            ],
            vec!["boss", "script", "--text", r#"op(#{type:"view"})"#],
            vec!["boss", "summon", "--text", r#"{"literal":"content"}"#],
            vec![
                "boss",
                "plan",
                "items",
                "plans/x.md",
                "--items",
                r#"["a","b"]"#,
            ],
        ] {
            assert!(
                reject_retired_payloads(&args(&invocation)).is_ok(),
                "{invocation:?} is documented structured input, not a payload route"
            );
        }
    }

    #[test]
    fn unknown_command_errors_point_at_the_nearest_family() {
        let error = discovery(&args(&["boss", "bogus", "--help"])).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("boss --help"), "{message}");
        let error = discovery(&args(&["boss", "employee", "bogus", "--help"])).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("boss employee --help"), "{message}");
        assert!(discovery(&args(&["schema", "bogus"])).is_err());
    }

    #[test]
    fn the_machine_schema_registers_every_audited_leaf() {
        let schema = schema();
        let commands = schema["commands"].as_object().unwrap();
        for path in [
            "boss resume",
            "computer run",
            "computer js",
            "computer reset",
        ] {
            assert!(commands.contains_key(path), "{path} must be registered");
        }
        // The retired routes stay retired in the machine contract as well.
        for path in ["prompt", "read", "create", "map"] {
            let leaf = &commands[path];
            assert_eq!(
                leaf["inputConventions"]["wholeOperationJson"],
                serde_json::json!(false),
                "{path} must not advertise whole-operation JSON"
            );
            assert!(
                leaf["inputs"].get("payload").is_none(),
                "{path} must not keep a payload input"
            );
        }
        // The aggregate Boss contract stays versioned and machine-readable.
        let aggregate = boss_contract::aggregate();
        assert_eq!(aggregate["contractFormat"], boss_contract::FORMAT);
        let _: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&aggregate).unwrap()).unwrap();
    }

    #[test]
    fn scratch_args_map_to_get_or_list() {
        use waku_protocol::scratch::ScratchOperation;
        assert!(matches!(
            super::scratch_operation(vec![]).unwrap(),
            ScratchOperation::Get { name: None }
        ));
        assert!(matches!(
            super::scratch_operation(vec!["fixtures".into()]).unwrap(),
            ScratchOperation::Get { name: Some(ref name) } if name == "fixtures"
        ));
        assert!(matches!(
            super::scratch_operation(vec!["--name".into(), "cache".into()]).unwrap(),
            ScratchOperation::Get { name: Some(ref name) } if name == "cache"
        ));
        assert!(matches!(
            super::scratch_operation(vec!["list".into()]).unwrap(),
            ScratchOperation::List
        ));
        // The daemon validates the name itself — the CLI only rejects
        // malformed invocations.
        for args in [
            vec!["list".into(), "extra".into()],
            vec!["a".into(), "b".into()],
        ] {
            assert!(super::scratch_operation(args).is_err());
        }
    }
}
