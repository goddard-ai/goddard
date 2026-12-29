//! Local readable discovery, derived from the same leaf contracts as schemas.
use serde_json::{Value, json};

pub(super) const WIREFRAME_GUIDE: &str = include_str!("../../../.agents/docs/wireframes.md");

const ORIENTATION: &str = r#"Use command paths, positionals, and flags. JSON is only for documented structured input data
and output. This guide is local and read-only; listing a capability never grants authorization.
Full contracts: goddard-agent boss --schema. Focus a family with boss employee --help, or a
command with boss act --help. Help stays complete when piped; --output json explicitly
selects the structured readable guide. UUID, PATH, NAME and other uppercase examples are
templates: substitute your values. Examples are never executed. Text inputs use exactly one of
--text TEXT or --file PATH; --file - reads stdin where documented. Operation output defaults to
readable text everywhere, including pipes; --output json selects structured output.
--output text explicitly selects readable text."#;

const WORKFLOW: &str = r#"Use boss search to resolve references, boss roster to find handles and boss inspect to check one employee.
Address employees by UUID, number or Name#number. Names can repeat. Use boss spawn assistant for answers,
boss spawn actor with an outcome for implementation, and boss chain for dependent phases.
Use boss steer, stop or resume to direct work. The last directing Boss receives actionable reports automatically.
Use boss employee model for model and effort, access for runtime permissions and workspace for checkout and base branch.
Active work resumes after reconfiguration. A new worktree leaves uncommitted files in the previous checkout.
Summon starts a new job; accepted/queued is not finished and is not a failure. Do not summon
duplicates while waiting. Boss prompts deliver immediately: default interrupt and explicit queue both steer a live
turn, or cancel and deliver after settlement when steering is unsupported. Idle employees
resume through admission; queued assignments still respect capacity. Human and non-Boss
queue delivery waits behind current work; explicit steer requires a live turn. Boss policy requires an explicit
employee icon even though the CLI permits omission. Respect assigned model routing, resource
caps and human preferences. Boss must delegate to employees even when the human seems to
want a normal task. Use boss assist for read-only answers and boss act for outcome work. Employees own the
execution, watching, commits and merge submit for those assignments. Assistant answers appear in
Boss Chat. Direct Actor assignments publish results and request private follow-up by default.
Use boss act --delivery reportOnly when reporting is the only next step or --delivery internal
for private intermediate work. Employees cannot prompt or steer supervisors. Results arrive at turn end. Persona names resolve exactly;
use UUIDs if ambiguous. Project selection does not grant private memory access. Plan
finalization freezes the human-approved document, never replaces human review. Required-plan
delivery uses adapter-confirmed acceptance of the complete approved text and assignment.
phase=delivered with delivered=true satisfies that delivery gate; acknowledged=false is
historical evidence, not missing human approval. No employee acknowledgement command or
PLAN-ACK line is required or supported. Preparing/blocked attempts remain unconfirmed;
an artifact digest alone cannot establish delivery. Assignment restrictions still apply.
Restored or adopted work revalidates the approved binding and current workspace through
a fresh delivery attempt; it does not authorize changing the plan or fabricating evidence. Commit project
documentation; publish Boss-facing reports as deliverables. On errors, correct the named input,
consult that command's --help or --schema, and retry only when safe; do not automatically
replay a mutation after losing its response."#;

const SCRIPTING: &str = r#"Boss-only composition: goddard-agent boss script (--text SOURCE | --file PATH|-). Rhai scopes are fresh per call; variables are not durable. Direct commands are preferred when available. In Rhai, #{...} is a map, () is null, and UUIDs are strings. Each binding performs the corresponding authorized operation. State mutations return compact acknowledgements (accepted, revision, entity ids); Saved returns (). view() returns a digest with revision, sessionId and counts for chains, personas, employees, retiredEmployees, outcomes, planning, deliverables and waves. Direct boss view prints a comparable digest; a section selector prints one slice and --full retains the complete state. Chain create returns chainId/requestId; chain show returns only the requested chain.

Host replies exceeding 64 KiB aggregate string bytes, 32768 JSON nodes or 32 nesting levels return a successful resultOmitted marker with dispatched:true and the limits; inspect via direct commands rather than replaying a mutation. Scripts run sequentially without rollback: an error stops later ops, while earlier accepted ops remain committed. Print acknowledgements as you go and inspect their ids/revisions after an error before retrying. Identical chain create retries must reuse the same requestId, definition and supervisor.

Bindings with direct-command counterparts:
  view(), roster(), context(), resume(sessionId), transcript(sessionId[, turn])
  assist(#{jobTitle,prompt,project,purpose?,personaId?,model?,reasoningEffort?,workspace?,adoptWorktree?,delivery?,requestId?})
  act(#{jobTitle,prompt,project,purpose?,personaId?,icon?,provider?,model?,reasoningEffort?,workspace?,baseBranch?,adoptWorktree?,permissions?,resources?,allowBurst?,priority?,outcomeId?,newOutcome?,afterSuccess?,delivery?,finishesOutcome?,prerequisites?,plan?,item?,requestId?})
    For direct Boss Chat assignments use delivery "reportOnly" if no follow-up is needed or "internal" for private intermediate work. Omit delivery with finishesOutcome and omit afterSuccess with reportOnly.
    Employees require verified Auto on local Codex. Assistants read the project directly or borrow a linked checkout with --workspace existing --existing-worktree PATH. Actors use managed Git worktrees. Outside Git, omit workspace and wait for human approval in the employee chat. Omit baseBranch for the repository default. Actors can adopt a finished employee’s managed worktree with adoptWorktree. Actors require exactly one of outcomeId or newOutcome. finishesOutcome requires success criteria. prerequisites are sibling employee UUIDs. permissions overrides per-field inherited grants (bucketIds, integrationIds, summonEmployees, computerUse); supervisor grants clamp delegation. resources declares host needs, allowBurst requests capacity within hard caps; priority is recorded; FIFO admission does not reorder on it. afterSuccess is durable follow-up intent.
  setResourcePolicy(#{expectedRevision,modelLimits,host?}) — update against the current revision; modelLimits contains provider/model/liveLimit/hardCap, and host contains capacity counts.
  control(sessionId, "stop" | #{type:ACTION,...})
    ACTION: prompt (prompt, delivery?=interrupt; Boss queue also delivers immediately), steer (prompt, jobTitle?), stop, setModel (provider, model, reasoningEffort?), setPermissions (permissions), setPersona (personaId or ()), setWorkspace (workspace: worktree, baseBranch), setResources (resources), setPlan (plan?, item?; omitted keeps, () clears), setPurpose (purpose: building|helping).
  readFile(path), writeFile(path, content), listFiles([path]), createFolder(path)
  publishDeliverable(path[, name]), dismissDeliverable(id)
  speak(parts | "utterance"), browse(url[, title]), terminal(title,cwd[,command])
  upsertPersona(#{name,markdown,id?,pinnedFiles?,permissions?,icon?,defaultPurpose?})
  setEmployeeIcon(sessionId, icon | ()), rename(name), renameEmployee(sessionId,name), regenerateAvatar([sessionId])
  memory(#{type:TYPE,bucket,...}) — listBuckets/createBucket/overview/record (propose)/confirm/submitSummary/scan/zoomBucket; content operations name the bucket.
  automation(#{type:TYPE,...}) — list/create/update/delete/pause/resume
  help() — runtime binding help

Host reservations (Boss principal): op(#{type:"resourceStatus"}) lists host reservations.
op(#{type:"clearResourceLock",reservationId:"UUID"}) cancels a granted host reservation.
An attached runner stops its workload. Confirm any unsupervised work has stopped before
clearing an unattached reservation. Live attached workloads and claimed resident devices
retain capacity. Shut down owned resident devices through their owner to release device capacity.

Operations without a direct CLI leaf appear in the operation cards below. Invoke an agent-callable operation through op(#{type:"OPERATION",...}) within boss script --text SOURCE or --file PATH. Human-review-only calls are performed in the client, and client-owned sidebar state prefers the client controls; scripting never elevates authority.

Example (creates an outcome): goddard-agent boss script --text 'op(#{type:"createOutcome", outcome:"CLI discovery", successCriteria:"Complete local guide"})'
Example (read-only): goddard-agent boss script --text 'let s = view(); print(roster()); s'"#;

fn group(path: &str) -> &str {
    if !path.starts_with("boss ") {
        return "Companion operations";
    }
    match path.split_whitespace().nth(1).unwrap_or("") {
        "search" | "inspect" | "context" | "view" | "roster" | "transcript" | "projects"
        | "report-blocker" => "Understand current work",
        "spawn" | "steer" | "assist" | "act" | "prompt" | "stop" | "resume" | "employee" => {
            "Delegate and manage employees"
        }
        "persona" => "Maintain roles",
        "file" | "memory" => "Maintain persistent knowledge",
        "outcome" | "plan" => "Plan and track outcomes",
        "deliverable" | "speak" | "browse" | "open" | "terminal" => "Publish and communicate",
        "automation" | "resource-policy" => "Schedule and allocate capacity",
        _ => "Customize and compose",
    }
}

fn authority(path: &str) -> &str {
    match path {
        "boss counsel handoff" => {
            "Counsel-only, during a human turn with an explicit handoff instruction"
        }
        p if p.starts_with("boss counsel ") => {
            "Counsel chat or the human only; approving, deferring, and dismissing require the client’s human controls, and delivering an approval is Counsel’s alone"
        }
        p if p.starts_with("boss instructions ") => {
            "Only active Boss request coordinators and humans can manage instruction pins"
        }
        "steer-supervisor" | "merge submit" | "boss report-blocker" => {
            "Employee-only; assigned scope and grants apply"
        }
        "boss persona keep" | "boss persona adopt" => {
            "Human-review-only; agents are rejected. Review in Settings → Boss → Personas"
        }
        "boss open" => {
            "Human-only; agent credentials are rejected. Enable the Boss experiment and open Boss chat in the client"
        }
        "boss file read"
        | "boss file list"
        | "boss persona list"
        | "boss persona show"
        | "boss persona defaults"
        | "boss deliverable publish" => {
            "Context-dependent; employees need granted knowledge or their own artifact access"
        }
        p if p.starts_with("boss memory ") || p.starts_with("memory ") => {
            "Only granted buckets; creation and migration preview are Boss-only; direct import is human-only"
        }
        p if p.starts_with("computer ") => {
            "Context-dependent; Computer Use must be enabled and granted; read the bundled Computer Use skill first; existing approval prompts apply"
        }
        "terminal open" => "Ordinary task credential and a connected desktop client",
        p if p == "wireframe" || p.starts_with("wireframe comment ") => {
            "Any scoped task, including planning sessions; Wireframes experiment must be enabled"
        }
        "create" => "Ordinary tasks and human clients; explicit human request",
        p if p.starts_with("workspace ") => {
            "Scoped agent with a local assigned checkout; Boss and Counsel delegate codebase research"
        }
        "rename" => {
            "Ordinary-task-only; Boss credentials are rejected; rename may wait for human approval"
        }
        "command list" | "command upsert" | "command remove" => {
            "Settings-write capability required; Boss/planning sessions are rejected"
        }
        "resource acquire" | "resource run" => {
            "Ordinary tasks and employees only; Boss credentials cannot acquire host resources"
        }
        "prompt" => {
            "Context-dependent; only on the human's explicit request; employees message only their supervisor"
        }
        "archive" | "ask" => {
            "Context-dependent; waits for the human decision where required; cannot bypass approval"
        }
        p if p.starts_with("boss ") => {
            "Boss-only unless the daemon grants supervised employee access; persona policy still controls"
        }
        _ => "Context-dependent; session credential, project scope and workflow policy apply",
    }
}

fn purpose(path: &str) -> &str {
    match path {
        "boss counsel view" => {
            "Inspect Counsel recommendations, decisions, and linked Boss handoffs."
        }
        "boss counsel propose" => {
            "Draft a source-backed next action for the human to review and send to Boss."
        }
        "boss counsel send" => {
            "Deliver a human-approved recommendation to Boss; Counsel-only, bound to the approved revision."
        }
        "boss counsel handoff" => {
            "Relay a direct instruction from the human to Boss, including during an active turn."
        }
        "boss counsel complete" => {
            "Record concrete reported evidence that an approved instruction is complete."
        }
        "boss instructions list" => {
            "Inspect active instructions, review candidates, sources and retirement evidence."
        }
        "boss instructions show" => {
            "Read one instruction and its saved original user excerpt without loading other pins."
        }
        "boss instructions pin" => {
            "Preserve a user obligation until its release condition has evidence; complements memory and personas."
        }
        "boss instructions edit" => {
            "Edit a pin at its current revision. Suggestions stay in review."
        }
        "boss instructions activate" => {
            "Activate a reviewed suggestion with explicit scope. Requires human authority."
        }
        "boss instructions retire" => {
            "Retire or supersede a user obligation with recorded evidence."
        }
        "terminal open" => "Request an interactive shell in this task’s desktop right panel.",
        "wireframe" => {
            "Validate a workspace wireframe and request its preview in the owning task’s right panel."
        }
        "wireframe comment add" => {
            "Attach a persistent agent comment to a named screen or element."
        }
        "wireframe comment list" => "List a bounded page of this task's wireframe comment threads.",
        "wireframe comment read" => "Read one thread, including user replies and removed anchors.",
        "wireframe comment reply" => "Append an agent reply with a stable retry identity.",
        "boss spawn assistant" | "boss assist" => "Delegate an answer to an Assistant. It inherits Full Access from a Boss-authorized caller.",
        "boss spawn actor" | "boss act" => "Assign work to an Actor under an outcome.",
        "boss outcome" => "Create an outcome with explicit success criteria.",
        "boss employee access" => {
            "Set access and resume interrupted work. Verified employees require Auto."
        }
        "boss inspect" => {
            "Read an employee by handle, number or UUID. Use --full for the saved record or --turn N for evidence."
        }
        "boss steer" | "boss prompt" => {
            "Send an employee instruction. Use --decision-summary SUMMARY to publish a consequential choice resolving the current Actor blocker."
        }
        "prompt" => {
            "Send work or a correction with explicit delivery semantics."
        }
        "boss transcript" | "read" => "Read retained transcript turns without starting work.",
        "boss roster" => "Inspect employee status; --all includes finished employees.",
        "boss view" => {
            "Inspect Boss state: a digest by default, one slice with SECTION, the complete state with --full."
        }
        "boss context" => "Read a bounded digest of current projects, tasks and schedules.",
        "boss stop" => "Stop an employee's active work.",
        "boss resume" => "Revive an expired employee in place, retaining transcript and workspace.",
        "boss script" => "Compose authorized Boss operations in a fresh Rhai scope.",
        "boss report-blocker" => "Interrupt your supervisor only when external action is needed.",
        "boss plan finalize" => "Freeze the human-approved plan and create its tracked work items.",
        "boss deliverable publish" => {
            "Store a durable Boss-facing artifact or reference for review; prints the stored record and its deliverable:<id> artifact reference."
        }
        "boss open" => "Human-only: open or configure the Boss session.",
        "create" => "Create a separate task only when the human requests it.",
        "search" => "Search readable task transcripts in the current project or an explicitly selected scope.",
        "boss search" | "history search" => {
            "Search retained tasks, employees and Boss chats, including archives."
        }
        "map" => "Retrieve ranked code context; read returned source before editing.",
        "workspace files" => "List files in the assigned workspace, optionally filtered by a glob.",
        "workspace grep" => {
            "Search workspace text and return matching file paths and line numbers."
        }
        "workspace read" => "Read numbered lines from a workspace file.",
        "workspace status" => "List staged, unstaged, untracked, and conflicted paths.",
        "workspace diff" => "Show staged and unstaged patches in the assigned checkout.",
        "models" => "Discover supported provider/model combinations and efforts.",
        "land" => "Land this task’s worktree onto its base branch.",
        "merge submit" => "Submit committed work and staged checks to the project QA branch. For batch QA, run goddard-agent qa --help to manage checks before submission.",
        "steer-supervisor" => {
            "Unavailable: employees report actionable blockers or results at turn end."
        }
        "rename" => "Request a new title for this task after a substantial change in purpose.",
        "archive" => "Propose archiving named tasks; waits for human approval.",
        "ask" => "Ask structured questions and wait for the human's answer.",
        "boss employee rename" => {
            "Change an employee's display name without replacing its assignment."
        }
        "boss employee icon" => "Set or clear an employee's work icon.",
        "boss employee model" => {
            "Atomically switch model and resume the assignment; provider/model changes re-enter admission."
        }
        "boss employee permissions" => {
            "Replace individual grants; memory/delegation apply now, integration/Computer Use on next launch."
        }
        "boss employee persona" => {
            "Select an employee role or clear it to the canonical Employee base."
        }
        "boss employee purpose" => {
            "Classify an assignment as Building or Helping without changing access or lifecycle"
        }
        "boss employee plan" => {
            "Retag plan/item links; omitted fields keep, null clears, changing plan alone drops item."
        }
        "boss employee workspace" => {
            "Interrupt, rebind the workspace and resume; failure preserves the previous workspace."
        }
        "boss employee resources" => {
            "Re-admit queued work or wait to swap running capacity without stopping it."
        }
        "boss persona list" => "List the roles visible to this credential.",
        "boss persona show" => {
            "Read one exact role name or UUID; use UUID when names are ambiguous."
        }
        "boss persona delete" => {
            "Delete an unreferenced custom persona by UUID; shipped defaults and current/retired assignments are protected."
        }
        "boss persona upsert" => {
            "Create or replace role instructions with explicit new/id selection; names must be unique after trimming, ignoring case. Edit shipped roles by their existing ID."
        }
        "boss persona defaults" => {
            "Inspect shipped revisions, saved defaults and pending proposals."
        }
        "boss persona reset" => {
            "Reset a role to the latest shipped instructions, retaining an undo record."
        }
        "boss persona undo" => {
            "Restore a reset/adoption only while the saved instructions still match its result."
        }
        "boss persona keep" => {
            "Human-only: acknowledge a shipped update while keeping customized instructions."
        }
        "boss persona propose" => {
            "Save proposed role instructions for human review; does not adopt them."
        }
        "boss persona adopt" => "Human-only: adopt reviewed role instructions.",
        "boss persona dismiss-proposal" => "Discard the pending instruction proposal.",
        "boss projects list" => {
            "List the daemon's registered project catalog — canonical id, name, path, and temporary status for each row."
        }
        "boss projects resolve" => {
            "Resolve one project selector to its canonical record; unknown, ambiguous, malformed, and temporary selections fail with a stable code and a concrete next action."
        }
        "boss file list" => "List a Boss knowledge directory; omitted path selects the root.",
        "boss file read" => "Read a granted Boss knowledge file by relative path.",
        "boss file write" => "Replace Boss knowledge text; frozen approved plans reject writes.",
        "boss file mkdir" => "Create a relative directory in Boss knowledge.",
        "boss plan create" => {
            "Open a dedicated planning session; omitted model selection uses planning defaults."
        }
        "boss plan items" => {
            "Replace the live ordered work-item list without rewriting the frozen plan."
        }
        "boss plan item" => "Mark a tracked item toDo, done or dropped.",
        "boss plan outcome" => {
            "Record a plan's approved, completed or abandoned state, separately from outcome completion."
        }
        "boss automation list" => "Inspect schedules and run history.",
        "boss automation create" => "Create a scheduled/webhook job; enabled defaults false.",
        "boss automation update" => "Replace an identified scheduled job's definition.",
        "boss automation delete" => "Delete a scheduled job by UUID.",
        "boss automation pause" => "Disable future scheduled runs for a job.",
        "boss automation resume" => "Enable future scheduled runs for a job.",
        "boss resource-policy show" => {
            "Inspect capacity limits and the revision needed to update them."
        }
        "boss resource-policy set" => {
            "Replace capacity policy against its expected revision; hard caps remain controlling."
        }
        "resource acquire" => {
            "Reserve host capacity until the turn ends. Outside a turn, the owning shell holds it."
        }
        "resource run" => {
            "Supervise a command under a reservation. Later commands in the same turn can reuse it."
        }
        "resource release" => {
            "Release your reservation; live workloads/devices retain capacity until stopped."
        }
        "resource cancel" => "Cancel your queued request or stop your supervised workload.",
        "resource status" => "Inspect shared owners, queues, capacity and observation failures.",
        "computer js" => "Execute raw JavaScript in this task's persistent kernel.",
        "computer run" => {
            "Run a bounded browser workflow with explicit URL, goal and supplied completion checks."
        }
        "computer reset" => "Reset this task's Computer Use kernel and its retained bindings.",
        "command list" => "List the user's saved commands.",
        "command upsert" => "Save a structured shell-command definition; script must be nonempty.",
        "command remove" => "Remove one saved command by UUID or exact name.",
        p if p.starts_with("boss employee ") => {
            "Update the employee's named setting; active work may be reconfigured."
        }
        p if p.starts_with("boss persona ") => {
            "Inspect or maintain role instructions and shipped-default state."
        }
        "memory confirm" | "boss memory confirm" => {
            "Save the exact proposal after reconsidering the returned memory rules; only its original caller can confirm it."
        }
        "memory record" | "boss memory record" => waku_protocol::boss::MEMORY_RECORDING_GUIDANCE,
        p if p.contains(" memory ") || p.starts_with("memory ") => {
            "Read or maintain durable notes in an explicitly accessible bucket."
        }
        p if p.starts_with("boss file ") => "Read or maintain persistent Boss knowledge files.",
        p if p.starts_with("boss plan ") => {
            "Create a planning session or update tracked plan progress."
        }
        p if p.starts_with("boss automation ") => {
            "Inspect or maintain scheduled/webhook work and its run history."
        }
        p if p.starts_with("boss resource-policy ") => {
            "Inspect or revise model and host capacity limits."
        }
        p if p.starts_with("resource ") => {
            "Inspect or reserve shared host capacity for supervised work."
        }
        p if p.starts_with("computer ") => "Operate this task's enabled Computer Use runtime.",
        p if p.starts_with("command ") => "Manage the user's saved shell commands.",
        "boss deliverable dismiss" => "Dismiss an artifact from active review.",
        "boss speak" => "Speak an utterance to connected clients.",
        "boss browse" => "Open an HTTP(S) page in the Boss chat panel.",
        "boss terminal" => "Request a pinned standalone terminal with an optional startup script.",
        "boss rename" => "Change the Boss display name.",
        "boss avatar regenerate" => "Regenerate the Boss or named employee avatar.",
        _ => "Use this command's documented inputs and observe its returned result.",
    }
}

// Render contract fields as prose, with full nested coverage but no JSON dump.
fn describe(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) if items.is_empty() => "[]".to_owned(),
        Value::Array(items) if items.len() > 12 => {
            format!("{} values; complete enum in --schema", items.len())
        }
        Value::Array(items) => items.iter().map(describe).collect::<Vec<_>>().join(" | "),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| match (key.as_str(), value) {
                ("required", Value::Bool(true)) => "required".to_owned(),
                ("optional", Value::Bool(true)) | ("required", Value::Bool(false)) => {
                    "optional".to_owned()
                }
                ("exactlyOne", Value::Bool(true)) => "choose exactly one".to_owned(),
                ("positional", Value::Bool(true)) => "positional".to_owned(),
                ("requiredWhen", value) => format!("required when {}", describe(value)),
                ("requiredUnless", value) => format!("required unless {}", describe(value)),
                ("enum", value) => format!("one of {}", describe(value)),
                _ => format!("{key}: {}", describe(value)),
            })
            .collect::<Vec<_>>()
            .join("; "),
        other => other.to_string(),
    }
}

fn schema_summary(schema: &Value, definitions: &Value, depth: usize) -> String {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.rsplit('/').next().unwrap_or(reference);
        return if depth < 4 {
            format!(
                "{name}: {}",
                schema_summary(&definitions[name], definitions, depth + 1)
            )
        } else {
            name.to_owned()
        };
    }
    if let Some(variants) = schema["anyOf"].as_array() {
        return variants
            .iter()
            .map(|variant| schema_summary(variant, definitions, depth + 1))
            .collect::<Vec<_>>()
            .join(" or ");
    }
    if let Some(value) = schema.get("const") {
        return describe(value);
    }
    if let Some(values) = schema.get("enum") {
        return describe(values);
    }
    let mut summary = match schema["type"].as_str() {
        Some("object") => {
            let required = schema["required"].as_array();
            let fields = schema["properties"]
                .as_object()
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(name, field)| {
                            format!(
                                "{name} {} ({})",
                                schema_summary(field, definitions, depth + 1),
                                if required
                                    .is_some_and(|items| items.iter().any(|item| item == name))
                                {
                                    "required"
                                } else {
                                    "optional"
                                }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            format!("object {{{fields}}}")
        }
        Some("array") => format!(
            "array of {}",
            schema_summary(&schema["items"], definitions, depth + 1)
        ),
        Some(kind) => kind.to_owned(),
        None => "structured data".to_owned(),
    };
    for key in [
        "default",
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "additionalProperties",
    ] {
        if let Some(value) = schema.get(key) {
            summary.push_str(&format!("; {key}: {}", describe(value)));
        }
    }
    summary
}

fn input_description(contract: &Value, definitions: &Value) -> String {
    let mut contract = contract.clone();
    if let Some(schema) = contract.get("schema").cloned() {
        contract["schema"] = json!(schema_summary(&schema, definitions, 0));
    }
    describe(&contract)
}

fn operation_purpose(name: &str) -> &str {
    match name {
        "createOutcome" => {
            "Create a desired result with success criteria; starts without assignments."
        }
        "setOutcomeState" => {
            "Complete with evidence, cancel live assignments, or reopen an outcome."
        }
        "resolveHandoff" => {
            "Decide whether an assignment result needs follow-up, dismissal or outcome completion."
        }
        "setOutcomeWaiting" => "Record a deliberate wait or reminder snooze; null clears it.",
        "attachPlan" => "Attach an approved approach without starting or completing work.",
        "setProjectSubmissions" => {
            "Enable or disable employee worktree submissions for a registered project."
        }
        "setProjectQaBranch" => {
            "Override the checked-out QA branch for submissions and review; null restores the global default."
        }
        "setAvatarStyle" => "Human-only: choose one avatar generator for Boss and all employees.",
        "pinDeliverable" => "Pin or unpin a deliverable in the sidebar.",
        "sweepDeliverable" => "Move a deliverable into or out of the dormant sidebar fold.",
        "archiveDeliverable" => "Archive or restore a deliverable without deleting its record.",
        "markDeliverableViewed" => {
            "Record that a deliverable was opened and retire its unread marker."
        }
        "markGoalsViewed" => "Record opening Goals and clear earlier completion unread markers.",
        _ => "Use the typed operation through its declared access route.",
    }
}

fn operation_cards(aggregate: &Value, family: &str) -> Vec<Value> {
    if !matches!(family, "boss" | "boss script") {
        return Vec::new();
    }
    aggregate["operations"].as_object().into_iter().flatten().filter(|(_, operation)| operation["commandPaths"].as_array().is_some_and(Vec::is_empty)).map(|(name, operation)| {
        let contract = &operation["inputContract"];
        let required = contract["required"].as_array();
        let inputs: Vec<_> = contract["properties"].as_object().into_iter().flatten().filter(|(field, _)| *field != "type").map(|(field, value)| json!({"name":field,"description":format!("{}; {}", if required.is_some_and(|fields| fields.iter().any(|item| item == field)) { "required" } else { "optional" }, schema_summary(value, &aggregate["definitions"], 0))})).collect();
        json!({"operation":name,"purpose":operation_purpose(name),"route":if operation["access"]["humanOnly"] == true {"Human client only; scoped CLI/script calls are rejected"} else if operation["access"]["clientOwned"] == true {"Client-owned sidebar state; prefer the app. No direct CLI leaf; authorized Boss script op retains owner checks"} else {"Scripting-only: boss script --text SOURCE or --file PATH; op(#{type:\"OPERATION\",...})"},"availability":describe(&operation["availability"]),"inputs":inputs,"constraints":aggregate["constraints"][name],"outcome":schema_summary(&operation["outputContract"], &aggregate["definitions"], 0),"example":aggregate["scripting"]["examplesByOperation"][name]})
    }).collect()
}

fn syntax(path: &str, inputs: &Value) -> String {
    let mut usage = format!("goddard-agent {path}");
    if let Some(fields) = inputs.as_object() {
        for (name, contract) in fields {
            if !name.starts_with("--") && contract.get("positional") != Some(&Value::Bool(true)) {
                continue;
            }
            let required = contract.get("required") == Some(&Value::Bool(true));
            let item = if name == "--" {
                "-- COMMAND [ARGS]".to_owned()
            } else if name.starts_with("--") {
                if contract == "include finished employees"
                    || matches!(
                        contract.get("type").and_then(Value::as_str),
                        Some("boolean" | "boolean flag")
                    )
                    || matches!(name.as_str(), "--all" | "--new" | "--clear" | "--reference")
                {
                    name.clone()
                } else {
                    name.split('|')
                        .map(|flag| format!("{flag} VALUE"))
                        .collect::<Vec<_>>()
                        .join(" | ")
                }
            } else {
                name.clone()
            };
            usage.push_str(&format!(
                " {}",
                if required {
                    if item.contains(" | ") {
                        format!("({item})")
                    } else {
                        item
                    }
                } else {
                    format!("[{item}]")
                }
            ));
        }
    }
    usage
}

pub(super) fn guide(schema: &Value, family: &str) -> Value {
    let aggregate = super::boss_contract::aggregate();
    let commands = schema["commands"]
        .as_object()
        .expect("local command contracts");
    let cards: Vec<_> = commands.iter().filter(|(path, _)| family == "boss" || *path == family || path.starts_with(&format!("{family} "))).map(|(path, leaf)| {
        let inputs: Vec<_> = leaf["inputs"].as_object().into_iter().flatten().map(|(name, contract)| json!({"name":name,"description":input_description(contract, &aggregate["definitions"])})).collect();
        let availability = if path.starts_with("boss ") || path.starts_with("computer ") || matches!(path.as_str(), "prompt" | "steer-supervisor") { describe(&leaf["availability"]) } else { authority(path).to_owned() };
        json!({"command":path,"group":group(path),"purpose":purpose(path),"syntax":syntax(path, &leaf["inputs"]),"availability":availability,"inputs":inputs,"constraints":leaf["constraints"],"outcome":describe(&leaf["outputs"]),"example":leaf["example"].clone(),"schema":format!("goddard-agent {path} --schema")})
    }).collect();
    json!({"title":format!("goddard-agent {family} — capability and usage guide"),"orientation":ORIENTATION,"cards":cards,"operationCards":operation_cards(&aggregate, family),"humanReviewActions":aggregate["operations"]["personaDefault"]["actionAvailability"],"scripting":if family == "boss" || family == "boss script" { SCRIPTING } else { "" },"workflow":WORKFLOW,"formatGuide":if family == "wireframe" { WIREFRAME_GUIDE } else { "" }})
}

pub(super) fn render(guide: &Value) -> String {
    let mut text = format!(
        "{}\n\n{}\n\nCOMMAND INDEX\n",
        guide["title"].as_str().unwrap_or(""),
        guide["orientation"].as_str().unwrap_or("")
    );
    let cards = guide["cards"].as_array().expect("guide cards");
    let groups = [
        "Understand current work",
        "Delegate and manage employees",
        "Maintain roles",
        "Maintain persistent knowledge",
        "Plan and track outcomes",
        "Publish and communicate",
        "Schedule and allocate capacity",
        "Customize and compose",
        "Companion operations",
    ];
    for group in groups {
        let selected: Vec<_> = cards.iter().filter(|card| card["group"] == group).collect();
        if selected.is_empty() {
            continue;
        }
        text.push_str(&format!("\n{group}\n"));
        for card in &selected {
            text.push_str(&format!(
                "  {} — {}\n",
                card["command"].as_str().unwrap_or(""),
                card["purpose"].as_str().unwrap_or("")
            ));
        }
    }
    if let Some(cards) = guide["operationCards"]
        .as_array()
        .filter(|cards| !cards.is_empty())
    {
        text.push_str("\nScripting and client operations (no direct CLI leaf)\n");
        for card in cards {
            text.push_str(&format!(
                "  {} — {}\n",
                card["operation"].as_str().unwrap(),
                card["purpose"].as_str().unwrap()
            ));
        }
    }
    text.push_str("\nUSAGE CARDS\n");
    for group in groups {
        for card in cards.iter().filter(|card| card["group"] == group) {
            text.push_str(&format!(
                "\n{} — {}\n  Usage: {}\n  Authority: {}\n",
                card["command"].as_str().unwrap_or(""),
                card["purpose"].as_str().unwrap_or(""),
                card["syntax"].as_str().unwrap_or(""),
                card["availability"].as_str().unwrap_or("")
            ));
            for input in card["inputs"].as_array().unwrap() {
                text.push_str(&format!(
                    "  {}: {}\n",
                    input["name"].as_str().unwrap(),
                    input["description"].as_str().unwrap()
                ));
            }
            if let Some(constraints) = card["constraints"].as_array() {
                for constraint in constraints {
                    text.push_str(&format!("  Constraint: {}\n", describe(constraint)));
                }
            }
            text.push_str(&format!(
                "  Outcome: {}\n  Example: {}\n  Schema: {}\n",
                card["outcome"].as_str().unwrap_or(""),
                card["example"].as_str().unwrap_or(""),
                card["schema"].as_str().unwrap_or("")
            ));
        }
    }
    if let Some(reference) = guide["formatGuide"].as_str().filter(|s| !s.is_empty()) {
        text.push_str(&format!("\n{reference}\n"));
    }
    if let Some(scripting) = guide["scripting"].as_str().filter(|s| !s.is_empty()) {
        text.push_str(&format!("\nSCRIPTING ROUTES\n{scripting}\n"));
    }
    if let Some(cards) = guide["operationCards"]
        .as_array()
        .filter(|cards| !cards.is_empty())
    {
        text.push_str("\nOPERATIONS WITHOUT DIRECT CLI LEAVES\n");
        for card in cards {
            text.push_str(&format!(
                "\n{} — {}\n  Route: {}\n  Authority: {}\n",
                card["operation"].as_str().unwrap(),
                card["purpose"].as_str().unwrap(),
                card["route"].as_str().unwrap(),
                card["availability"].as_str().unwrap()
            ));
            for input in card["inputs"].as_array().unwrap() {
                text.push_str(&format!(
                    "  {}: {}\n",
                    input["name"].as_str().unwrap(),
                    input["description"].as_str().unwrap()
                ));
            }
            if let Some(constraints) = card["constraints"].as_array() {
                for constraint in constraints {
                    text.push_str(&format!("  Constraint: {}\n", describe(constraint)));
                }
            }
            text.push_str(&format!(
                "  Outcome: {}\n",
                card["outcome"].as_str().unwrap()
            ));
            if let Some(example) = card["example"].as_str() {
                text.push_str(&format!(
                    "  Example source (mutates when invoked): {example}\n"
                ));
            }
            text.push_str("  Schema: goddard-agent boss --schema\n");
        }
    }
    if let Some(actions) = guide["humanReviewActions"].as_object() {
        text.push_str("\nHUMAN PERSONA REVIEW\n");
        for (name, availability) in actions {
            text.push_str(&format!(
                "  personaDefault {name}: {}. Review in Settings → Boss → Personas.\n",
                describe(availability)
            ));
        }
        text.push_str("  chooseEmployeeBase selects a saved non-Boss, non-specialist persona by personaId UUID; it has no CLI leaf. Agent scripts cannot adopt, keep or choose a base.\n");
    }
    text.push_str(&format!(
        "\nWORKFLOW AND RECOVERY\n{}\n",
        guide["workflow"].as_str().unwrap_or("")
    ));
    text
}
