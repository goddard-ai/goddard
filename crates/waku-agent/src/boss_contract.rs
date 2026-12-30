//! Local, versioned Boss contracts. Operation input definitions mirror the
//! protocol's serde surface; CLI leaves retain their positional/flag grammar.
use serde_json::{Value, json};

pub(super) const FORMAT: &str = "goddard-agent.boss-contract";
pub(super) const VERSION: u32 = 1;

pub(super) fn inputs() -> Value {
    serde_json::from_str(include_str!("boss-inputs.json"))
        .expect("the checked-in Boss input definitions are valid JSON")
}

pub(super) fn availability(path: &str) -> Value {
    match path {
        "boss script" => {
            json!({"roles":["boss","planning","duo","human"],"conditions":["Duo scripts may only invoke duo.delegate; all other Boss operations are rejected for Duo"]})
        }
        "boss counsel handoff" => {
            json!({"roles":["counsel"],"scopedAgentCallable":true,"conditions":["Boss experiment enabled","The active Counsel turn must answer a human message containing an explicit instruction to relay"]})
        }
        path if path.starts_with("boss counsel ") => {
            json!({"roles":["counsel","human"],"conditions":["Boss experiment enabled","Counsel drafts, delivers human-approved instructions, and records reported completion; only the human client can approve, defer, or dismiss recommendations","send is Counsel-only and carries the record's stored instruction at the approved revision — never a freshly worded message"]})
        }
        path if path.starts_with("boss instructions ") => {
            json!({"roles":["boss","human"],"conditions":["Only active Boss request coordinators can use scoped credentials for pins","Employee and planning credentials cannot read or modify user obligations","Boss-created pins must cite a visible original human message"]})
        }
        "boss open" | "boss plan finalize" | "boss persona keep" | "boss persona adopt" => {
            json!({"roles":["human"],"scopedAgentCallable":false,"humanRoute":if path == "boss plan finalize" {"Approve control in the app"} else if path == "boss open" {"Open Boss in the app"} else {"Settings > Boss > Personas"},"notes":"Every scoped agent credential is rejected; listing this contract grants no authority."})
        }
        "boss report-blocker" | "merge submit" => {
            json!({"roles":["employee"],"scopedAgentCallable":true})
        }
        "steer-supervisor" => {
            json!({"roles":[],"scopedAgentCallable":false,"notes":"Unavailable; employees report actionable blockers with boss report-blocker and results at turn end."})
        }
        "prompt" => {
            json!({"roles":["task","boss","planning","human"],"conditions":["Employees cannot use task prompts; boss prompt retains control of supervised employees"]})
        }
        "boss chain" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Boss experiment enabled","Employees may only record their bound attempt result; response is Saved","Controls and inspection require Boss or human authority","Accepted steps admit and hand off automatically; exceptions pause the chain","Create/revise: exactly one of projectId, project.name or project.path; selectors resolve before acceptance and bind canonical IDs","Discovery: goddard-agent boss projects list or boss projects resolve; duplicate matches require an explicit ID or root","Accepted create replay preserves original selector and bindings; changed-definition reuse conflicts","Step baseRevision: a full commit id, a ref resolved when the step admits (a moving branch such as \"main\"), or {\"type\":\"previousStepLanded\"} for the previous step's accepted landing; a landed or committed predecessor supplies the base","Retry sourceRevision accepts the same grammar and resolves at control time"]})
        }
        "boss assist" => {
            json!({"roles":["boss"],"conditions":["Boss experiment enabled","Requires an active user prompt in Boss chat","Runs in a read-only Codex workspace"]})
        }
        path if path.starts_with("workspace ") => {
            json!({"roles":["employee","planning","task"],"scopedAgentCallable":true,"conditions":["Requires a local assigned checkout","Ordinary tasks require agent tools enabled","Paths are relative to the calling session's workspace"]})
        }
        "boss act" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Boss experiment enabled","Employee requires summonEmployees grant and active supervisor","Employee permissions are clamped to its grants","--boss-authority grants Boss-level operation authority for the admission — boss or human callers only, fixed at summon, ends with the assignment"]})
        }
        "boss steer" | "boss prompt" | "boss stop" | "boss resume" => {
            json!({"roles":["boss","planning","human","employee-supervisor"],"conditions":["Target is an owned employee; scoped caller is active","resume requires an expired record"]})
        }
        "boss transcript" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Employee may read itself and supervised descendants only"]})
        }
        "boss inspect" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Limited to visible employees and authorized transcript details"]})
        }
        "boss view" | "boss persona list" | "boss persona show"
        | "boss roster" => {
            json!({"roles":if path == "boss roster" {json!(["boss","planning","human"])} else {json!(["boss","planning","human","employee"])},"notes":"Employee views are filtered to its visible roles and employees; roster --all uses that filtered view."})
        }
        "boss projects list" | "boss projects resolve" => {
            json!({"roles":["boss","planning","human"],"conditions":["Boss experiment enabled","Employee credentials are rejected — employees gain no catalog-discovery authority; employees holding a summon-time boss-authority grant keep it","Read-only: discovery registers nothing and grants no project or memory access","Advisory: the resolved record is not a reservation — chain acceptance revalidates against the live catalog"]})
        }
        "boss file read" | "boss file list" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Employee reads plans, pinned non-memory files, its persona, and discoverable ancestor directories; memory contents use memory operations","Paths are relative to Boss files root; traversal and symlinks rejected"]})
        }
        "boss deliverable publish" => {
            json!({"roles":["boss","planning","human","employee"],"conditions":["Employee publishes only an allowed assignment artifact path"]})
        }
        path if path.starts_with("computer ") => {
            json!({"roles":["task","employee"],"conditions":["Computer Use experiment and session enablement","Employee computerUse grant","Read bundled Computer Use skill before calling","Boss and planning principals cannot use Computer Use"]})
        }
        path if path.starts_with("boss memory ") || path.starts_with("memory ") => {
            json!({"roles":["boss","planning","human","employee","task"],"conditions":["Named bucket and operation must be granted","Project access does not grant personal bucket access","Bucket creation and migration require owner authority"]})
        }
        "boss employee access" => {
            json!({"roles":["boss","human"],"conditions":["Verified employees require Auto"]})
        }
        path if path.starts_with("boss employee ") => {
            json!({"roles":["boss","planning","human","employee-supervisor"],"conditions":["Target employee is controlled by caller","Grant increases cannot exceed employee supervisor's grants","Identity rename/icon require owner authority"]})
        }
        path if path.starts_with("boss ") => {
            json!({"roles":["boss","planning","human"],"conditions":["Boss experiment enabled","Daemon enforces operation-specific authority"]})
        }
        "create" => {
            json!({"roles":["task","human"],"conditions":["Explicit human request","Boss delegates to employees even for normal task requests"]})
        }
        "resource acquire" | "resource run" => {
            json!({"roles":["task","employee","human"],"conditions":["Boss delegates resource execution to employees"]})
        }
        _ => {
            json!({"roles":["task","employee","boss","planning","human"],"conditions":["Scoped credential reach and operation policy apply"]})
        }
    }
}

pub(super) fn enrich_leaf(path: &str, mut leaf: Value) -> Value {
    leaf["contractFormat"] = json!("goddard-agent.command-contract");
    leaf["contractVersion"] = json!(VERSION);
    leaf["availability"] = availability(path);
    leaf["errors"] = json!({"exitStatus":2,"jsonTo":"stderr only when --output json","shape":{"error":{"code":"invalid_input","command":"goddard-agent","message":"string; includes daemon rejection as well as parse errors","hint":"Run the command with --help or --schema."}},"conditions":["Missing required input","Unknown or duplicate option","Malformed typed input or unsupported enum","Cross-field constraint violation","Unauthorized role or inaccessible target","Daemon unavailable or operation rejected"]});
    leaf["inputConventions"] = json!({"wholeOperationJson":false,"content":"Exactly one --text or --file; --file - reads UTF-8 stdin","structuredData":"Only explicitly documented JSON data arguments; no generic operation passthrough","helpAndSchema":"Local, read-only; no daemon or credential required"});
    if path == "search" {
        leaf["inputConventions"]["content"] =
            json!("Supply one positional query, --text, or --file; --file - reads UTF-8 stdin");
    }
    if path.starts_with("workspace ") {
        leaf["inputConventions"]["content"] = json!(
            "Use the documented positionals and flags. Put -- before a positional beginning with --."
        );
    }
    if path == "boss chain" {
        leaf["definitions"] = inputs()["definitions"].clone();
        leaf["constraints"] = json!([
            "Each create/revise step requires exactly one of projectId, project.name, or project.path",
            "projectId is UUID-only; project.name and project.path cannot be combined",
            "Accepted execution uses canonical projectId; original submitted selectors remain the create replay key"
        ]);
        leaf["errors"]["projectSelection"] = json!({
            "codes": ["project_unknown", "project_ambiguous", "project_selector_invalid", "project_temporary"],
            "details": "error.projectFailure carries code, selector, 1-based step, message, nextAction, candidates and truncated",
            "dispatch": "project_unavailable appears in the paused chain reason and attempt history"
        });
    }
    if path == "boss act" {
        let object = leaf["inputs"]
            .as_object_mut()
            .expect("leaf inputs are an object");
        object["--project"] =
            json!({"type":"absolute project path","default":"CLI current working directory"});
        for (name, definition) in [
            ("permissions", "PermissionOverrides"),
            ("resources", "ResourceSet"),
            ("new-outcome", "NewOutcome"),
        ] {
            object.insert(format!("--{name}-json|--{name}-json-file"), json!({"optional":true,"atMostOne":true,"type":"JSON object","nullable":true,"schema":{"$ref":format!("#/definitions/{definition}")},"file":"UTF-8 path; - reads stdin"}));
        }
        object.insert("--prerequisites-json|--prerequisites-json-file".into(), json!({"optional":true,"atMostOne":true,"type":"JSON UUID array","default":[],"requires":"--outcome-id","file":"UTF-8 path; - reads stdin"}));
        object.insert("--allow-burst".into(), json!({"type":"boolean flag","default":false,"notes":"May exceed liveLimit, never hardCap"}));
        object.insert("--finishes-outcome".into(), json!({"type":"boolean flag","default":false,"requires":"outcomeId or newOutcome with explicit success criteria; no other live finisher","conflictsWith":"--after-success"}));
        object.insert("--priority".into(), json!({"type":"integer","minimum":i64::MIN,"maximum":i64::MAX,"optional":true,"notes":"Higher priority attempts admission first; sequence breaks ties; human start-now takes precedence"}));
        object.insert(
            "--outcome-id".into(),
            json!({"type":"UUID","optional":true,"conflictsWith":"--new-outcome-json[-file]"}),
        );
        object.insert("--after-success".into(), json!({"type":"string","optional":true,"default":waku_protocol::boss::DEFAULT_AFTER_SUCCESS}));
        object.insert("--delivery".into(), json!({"enum":["reportOnly","internal"],"optional":true,"notes":"Direct Boss Chat assignments publish the result and request follow-up by default. Use reportOnly when publication is the only next step, or internal for private intermediate work."}));
        object.insert("--boss-authority".into(), json!({"type":"boolean flag","default":false,"notes":"Boss or human callers only; Boss-authorized operations accept the employee's credential for this admission. Ends at expiry, cleared by re-admission, cannot be passed to a new summon or added through permissions editing"}));
        leaf["constraints"] = json!([
            "--item requires --plan; plan and item must be open",
            "Exactly one of --outcome-id or --new-outcome-json[-file] is required",
            "Nonempty prerequisites require --outcome-id and accepted sibling success",
            "--finishes-outcome requires outcome success criteria, a single live finisher, and no --after-success",
            "--delivery requires an active Boss Chat coordinator and conflicts with --finishes-outcome. reportOnly excludes --after-success. internal excludes --needs-attention.",
            "--request-id retries return the original employee; different input with the same key fails",
            "Actors require verified Auto and a managed Git worktree or human approval outside Git. Adopt requires --adopt-worktree owned by a finished employee",
            "--boss-authority is rejected for employee callers, including employees already holding it",
            "Resources must fit total host capacity; contention queues",
            "Effort must be supported by the resolved provider/model"
        ]);
        leaf["definitions"] = inputs()["definitions"].clone();
    }
    if matches!(path, "boss assist" | "boss act") {
        let role = if path == "boss assist" {
            "assistant"
        } else {
            "actor"
        };
        leaf["outputs"] = json!({"json":{"name":"persona name or null; not the assigned employee identity","id":"accepted employee UUID","provider":"resolved provider or null","model":"resolved model or null","effort":"resolved effort or null","workGoal":role,"project":"resolved project path","workspace":"worktree|adopt|existing (Assistant only)|local","state":"queued|dispatching|working|finishing|expired","decision":"queued|checking|running|blocked|stopped","admission":"{workspace,provider,model,reasoningEffort,queuePosition,blockedBy,checks} or null"},"notes":"Inspect admission.checks for verified Auto, read/write limits, managed checkout and blocked attempts. Queued work has not started. A blocked launch prints the evidence and exits unsuccessfully."});
    }
    if path == "boss plan finalize" {
        leaf["inputs"]["PLAN_FILE"] = json!({"positional":true,"required":true,"type":"relative plan path","notes":"Unscoped human calls must name the file; scoped agents are rejected"});
    }
    if path == "computer run" {
        leaf["constraints"] = json!([
            "url is HTTP(S), has a host, has no embedded credentials, and is at most 4096 bytes",
            "goal is nonempty and at most 4000 characters",
            "values has at most 32 distinct normalized labels, at most 32768 total bytes, labels at most 256 characters and values at most 8192 characters",
            "verify requires at least one condition; at most 16 text checks and 32 field checks; URL/text conditions are nonempty and at most 512 bytes",
            "verify field names are nonempty and at most 256 bytes; expected field values at most 8192 bytes"
        ]);
    }
    if path == "computer js" {
        leaf["inputs"]["JSON"]["maxBytes"] = json!(1048576);
    }
    leaf
}

/// Complete Boss surface, including operations deliberately owned by the client.
pub(super) fn aggregate() -> Value {
    let contract = inputs();
    let mut operations = serde_json::Map::new();
    for input in contract["definitions"]["BossOperation"]["anyOf"]
        .as_array()
        .expect("BossOperation is a tagged union")
    {
        let name = input["properties"]["type"]["const"]
            .as_str()
            .expect("operation type tag");
        let paths: &[&str] = match name {
            "counsel" => &[
                "boss counsel view",
                "boss counsel propose",
                "boss counsel send",
                "boss counsel handoff",
                "boss counsel complete",
            ],
            "instructionPin" => &[
                "boss instructions list",
                "boss instructions show",
                "boss instructions pin",
                "boss instructions edit",
                "boss instructions activate",
                "boss instructions retire",
            ],
            "view" => &[
                "boss view",
                "boss persona list",
                "boss persona show",
                "boss resource-policy show",
            ],
            "inspectEmployee" => &["boss inspect"],
            "createOutcome" => &["boss outcome"],
            "roster" => &["boss roster"],
            "context" => &["boss context"],
            "open" => &["boss open"],
            "createPlan" => &["boss plan create"],
            "browse" => &["boss browse"],
            "terminal" => &["boss terminal"],
            "finalizePlan" => &["boss plan finalize"],
            "summon" => &[
                "boss assist",
                "boss act",
                "boss spawn assistant",
                "boss spawn actor",
            ],
            "automation" => &[
                "boss automation list",
                "boss automation create",
                "boss automation update",
                "boss automation delete",
                "boss automation pause",
                "boss automation resume",
            ],
            "setResourcePolicy" => &["boss resource-policy set"],
            "updatePlanItems" => &["boss plan items"],
            "setPlanItemState" => &["boss plan item"],
            "setPlanOutcome" => &["boss plan outcome"],
            "control" => &[
                "boss prompt",
                "boss steer",
                "boss stop",
                "boss employee access",
                "boss employee model",
                "boss employee permissions",
                "boss employee workspace",
                "boss employee resources",
                "boss employee plan",
                "boss employee persona",
            ],
            "resume" => &["boss resume"],
            "reportBlocker" => &["boss report-blocker"],
            "transcript" => &["boss transcript"],
            "historySearch" => &["history search", "boss search"],
            "rename" => &["boss rename"],
            "renameEmployee" => &["boss employee rename"],
            "regenerateAvatar" => &["boss avatar regenerate"],
            "upsertPersona" => &["boss persona upsert"],
            "deletePersona" => &["boss persona delete"],
            "personaDefault" => &[
                "boss persona defaults",
                "boss persona reset",
                "boss persona undo",
                "boss persona keep",
                "boss persona propose",
                "boss persona adopt",
                "boss persona dismiss-proposal",
            ],
            "setEmployeeIcon" => &["boss employee icon"],
            "listFiles" => &["boss file list"],
            "readFile" => &["boss file read"],
            "writeFile" => &["boss file write"],
            "createFolder" => &["boss file mkdir"],
            "speak" => &["boss speak"],
            "publishDeliverable" => &["boss deliverable publish"],
            "dismissDeliverable" => &["boss deliverable dismiss"],
            "memory" => &[
                "boss memory buckets",
                "boss memory create",
                "boss memory overview",
                "boss memory record",
                "boss memory confirm",
                "boss memory summary",
                "boss memory scan",
                "boss memory zoom",
                "boss memory migrate",
            ],
            "eval" => &["boss script"],
            _ => &[],
        };
        let client_owned = matches!(
            name,
            "setAvatarStyle"
                | "pinDeliverable"
                | "sweepDeliverable"
                | "archiveDeliverable"
                | "markDeliverableViewed"
                | "markGoalsViewed"
        );
        let human_only = matches!(name, "open" | "finalizePlan" | "setAvatarStyle");
        let output = match name {
            "counsel" => "counsel",
            "view" | "rename" | "renameEmployee" | "regenerateAvatar" | "setAvatarStyle"
            | "upsertPersona" | "deletePersona" | "setEmployeeIcon" | "updatePlanItems"
            | "setPlanItemState" | "setPlanOutcome" | "createOutcome" | "setOutcomeState"
            | "resolveHandoff" | "setOutcomeWaiting" | "attachPlan" => "state",
            "open" | "createPlan" => "session",
            "inspectEmployee" => "employeeInspection",
            "roster" => "roster",
            "context" => "context",
            "browse" => "browse",
            "terminal" => "terminalRequested",
            "finalizePlan" => "planFinalized",
            "automation" => "automations",
            "summon" => "summoned",
            "setResourcePolicy" => "resourcePolicySet",
            "transcript" => "transcript",
            "historySearch" => "historySearch",
            "personaDefault" => "personaDefaults",
            "listFiles" => "files",
            "readFile" => "file",
            "speak" => "speak",
            "memory" => "memory",
            "eval" => "eval",
            "publishDeliverable" => "deliverablePublished",
            _ => "saved",
        };
        let script = if human_only {
            Value::Null
        } else {
            json!({"command":"boss script","signature":"op(operation: map) -> tagged script result map","operationType":name,"input":"Rhai map matching inputContract; use () for null","authorization":"Identical daemon checks as direct commands; script does not elevate authority"})
        };
        let result_definitions = contract["definitions"]["BossResult"]["anyOf"]
            .as_array()
            .expect("BossResult is tagged");
        let output_contract = if name == "duo" {
            json!({"anyOf": result_definitions.iter().filter(|result| matches!(result["properties"]["type"]["const"].as_str(), Some("session" | "duoDelegated" | "saved"))).collect::<Vec<_>>()})
        } else {
            result_definitions
                .iter()
                .find(|result| result["properties"]["type"]["const"] == output)
                .cloned()
                .expect("operation result tag exists")
        };
        operations.insert(name.into(), json!({"commandPaths":paths,"inputContract":input,"actionAvailability":if name == "duo" { json!({"open":{"roles":["human"],"scopedAgentCallable":false},"delegate":{"roles":["duo"],"scopedAgentCallable":true},"report":{"roles":["boss"],"scopedAgentCallable":true}}) } else if name == "personaDefault" { json!({"keep":{"roles":["human"],"scopedAgentCallable":false},"adopt":{"roles":["human"],"scopedAgentCallable":false},"chooseEmployeeBase":{"roles":["human"],"scopedAgentCallable":false,"humanRoute":"Settings > Boss > Personas","cli":false}}) } else { Value::Null },"outputContract":output_contract,"access":{"clientOwned":client_owned,"humanOnly":human_only,"cli":!paths.is_empty(),"scripting":script},"availability":if name == "duo" { json!({"roles":["duo","boss","human"],"conditions":["Action-specific principal checks apply; Duo delegates to Boss, and only the active Boss reports back"]}) } else { paths.first().map(|path| availability(path)).unwrap_or_else(|| if human_only {json!({"roles":["human"],"scopedAgentCallable":false,"humanRoute":"Avatar style selector in the app"})} else if client_owned {json!({"roles":["boss","planning","human"],"preferredRoute":"Client app","notes":"Client-owned protocol state; generic script op retains owner checks; no CLI leaf is invented"})} else {json!({"roles":["boss","planning","human"],"conditions":["Owner authority"]})}) }}));
    }
    let mut commands = super::schema()["commands"].clone();
    // All currently advertised companions are useful in the comprehensive guide;
    // their individual role gates distinguish them from Boss-owned operations.
    for (_, leaf) in commands.as_object_mut().expect("commands are a map") {
        if let Some(object) = leaf.as_object_mut() {
            object.remove("definitions");
        }
    }
    json!({"contractFormat":FORMAT,"contractVersion":VERSION,"commands":commands,"operations":operations,"definitions":contract["definitions"],"outputTypeSource":"Nested protocolType records are named protocol records in packages/waku-client/src/generated; the contract defines exact result envelopes","scripting":script_contract(),"constraints":constraint_contract(),"invocation":{"ordinary":"command paths, positionals, flags","wholeOperationJson":false,"structuredData":"Documented named JSON inputs remain valid","script":"boss script --text SOURCE or --file PATH; op maps compose operations within Rhai, not a CLI payload route"},"authorization":"Local discovery needs no daemon. Listed operations grant no authority; scoped CLI credentials cannot perform human-only reviews or impersonate a human."})
}

fn script_contract() -> Value {
    json!({"entryPoint":"boss script","scope":"fresh per invocation","examplesByOperation":script_examples(),"maxBytes":262144,"wallClockSeconds":30,"maxOperations":1000000,"imports":false,"hostReplyLimits":{"aggregateStringBytes":65536,"jsonNodes":32768,"nestingLevels":32,"overflow":"successful resultOmitted marker with dispatched:true; use direct commands for full data"},"execution":"Sequential, no rollback: a failure stops later ops; earlier accepted ops remain committed. Print acknowledgements and verify ids/revisions before retrying. Identical chain create retries reuse requestId, definition and supervisor.","stateResults":"Script state mutations return accepted/revision/entity ids; chain create returns chainId/requestId, chain show returns only that chain; direct commands retain their wire results.","result":"{type: eval, value: any JSON value (null for unit), output: captured print/debug text}","functions":["op(operation: map) -> tagged script result map","view() -> state digest (revision, sessionId, counts)","roster() -> string","context() -> string","automation(action: map) -> bounded list or compact acknowledgement","assist(fields: map) -> Assistant admission with sessionId","act(fields: map) -> Actor admission with sessionId","setResourcePolicy(policy: map) -> BossResourcePolicy map","control(sessionId: UUID string, action: map|string) -> unit","resume(sessionId: UUID string) -> unit","transcript(sessionId: UUID string[, turn: integer]) -> transcript map","readFile(path: string) -> {path, content}","writeFile(path: string, content: string) -> unit","listFiles([path: string]) -> file array","createFolder(path: string) -> unit","publishDeliverable(path: string[, name: string]) -> {deliverable, reference}","dismissDeliverable(id: UUID string) -> unit","speak(parts: string|array) -> integer","browse(url: string[, title: string]) -> browse result map","terminal(title: string, cwd: string[, command: string]) -> terminal result map","upsertPersona(persona: map) -> compact acknowledgement","setEmployeeIcon(sessionId: UUID string, icon: string|unit) -> compact acknowledgement","rename(name: string) -> compact acknowledgement","renameEmployee(sessionId: UUID string, name: string) -> compact acknowledgement","regenerateAvatar([sessionId: UUID string]) -> compact acknowledgement","memory(operation: map) -> memory result map","help() -> string"],"examples":["op(#{type: \"createOutcome\", outcome: \"Ship CLI guide\", successCriteria: \"Complete offline help\"})","control(\"EMPLOYEE_UUID\", #{type: \"steer\", prompt: \"Use revised scope\", jobTitle: \"Review schema\"})"],"examplePlaceholders":"Replace EMPLOYEE_UUID with an actual employee UUID; examples are never executed by discovery."})
}

fn script_examples() -> Value {
    json!({
        "duo":"op(#{type: \"duo\", action: #{type: \"delegate\", prompt: \"The requested work\"}})",
        "createOutcome":"op(#{type: \"createOutcome\", outcome: \"Ship CLI guide\", successCriteria: \"Complete offline guide\"})",
        "setOutcomeState":"op(#{type: \"setOutcomeState\", outcome: \"OUTCOME_UUID\", state: \"completed\", evidence: \"Guide delivered and checked\"})",
        "resolveHandoff":"op(#{type: \"resolveHandoff\", outcome: \"OUTCOME_UUID\", handoff: \"HANDOFF_UUID\", decision: #{type: \"dismiss\"}})",
        "setOutcomeWaiting":"op(#{type: \"setOutcomeWaiting\", outcome: \"OUTCOME_UUID\", waiting: #{type: \"dependency\", note: \"Awaiting review\"}, snoozedUntil: ()})",
        "attachPlan":"op(#{type: \"attachPlan\", outcome: \"OUTCOME_UUID\", plan: \"plans/cli.md\"})",
        "setProjectSubmissions":"op(#{type: \"setProjectSubmissions\", project: \"PROJECT_NAME\", enabled: true})",
        "setProjectQaBranch":"op(#{type: \"setProjectQaBranch\", project: \"PROJECT_NAME\", branch: \"dev\"})",
        "placeholders":"Replace UUID/project/plan placeholders with actual accessible records before execution. Examples mutate only when explicitly invoked."
    })
}

fn constraint_contract() -> Value {
    json!({"summon":["workGoal must be assistant or actor; use assist or act","Actor requires exactly one of outcomeId or newOutcome; Assistant accepts neither","finishesOutcome requires an outcome with explicit success criteria and no other live finisher. It excludes afterSuccess and delivery","Direct Boss Chat Actors accept delivery reportOnly without afterSuccess or internal without needsAttention. Assistants accept answer or internal.","prerequisites require existing outcomeId and sibling assignment UUIDs","item requires plan; unknown/closed outcome or plan and done/dropped items reject","requestId retries must carry identical fields","worktree defaults to repository base; adopt requires finished-owner adoptWorktree; existing requires an Assistant and an absolute linked checkout path in adoptWorktree","PermissionOverrides inherit per field and clamp employee supervisor grants","resources must fit host capacity; contested resources queue","priority is stored but FIFO is unchanged"],"setOutcomeState":["completed requires nonempty evidence and no pending handoffs","cancelled stops live assignments; open reopens"],"resolveHandoff":["Handoff must be pending on outcome","assign references an existing follow-up assignment","completeOutcome requires evidence; other pending handoffs block completion"],"attachPlan":["Plan must be approved; attaching does not start work or change outcome state"],"setOutcomeWaiting":["waiting=null clears wait; snoozedUntil=null clears snooze","until.at and snoozedUntil are Unix timestamps; dependency waits persist until resolved/cleared"],"control":["setPlan fields are tri-state: omitted keeps, null clears; changing plan without item drops allocation","setWorkspace requires worktree; worktree requires baseBranch","setModel provider/model must exist in catalog; omitted effort resolves target default","setPermissions updates per field; cannot exceed supervisor grants","steer supports optional jobTitle; CLI boss prompt --delivery steer cannot retitle, use script control"],"personaDefault":["keep, adopt and chooseEmployeeBase require human client; scoped agents are rejected","Choose base in Settings > Boss > Personas; no CLI command is invented"],"finalizePlan":["Human client only; all scoped agent calls rejected without creating an approval request","Unscoped human call requires planFile; approval freezes document"],"setResourcePolicy":["expectedRevision must match; liveLimit >= 0; hardCap >= liveLimit","Lowering caps does not stop active work"],"files":["Relative paths only; traversal and symlinks rejected","Finalized plan documents are frozen; persona Markdown uses persona upsert"],"automation":["update requires existing id; create ignores supplied id","Workspace worktree requires baseBranch; existing requires sessionId","Schedule fields must be in range; scheduled/webhook configuration is validated by daemon"]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_counsel_handoff_advertises_only_the_counsel_role() {
        let schema = crate::leaf_schema("boss counsel handoff");
        assert_eq!(schema["availability"]["roles"], json!(["counsel"]));
        assert_eq!(schema["availability"]["scopedAgentCallable"], true);
        assert_eq!(schema["outputs"]["json"]["type"], "saved");
    }
}
