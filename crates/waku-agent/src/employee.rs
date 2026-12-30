//! Resolve handles against the caller's filtered roster. The daemon still
//! authorizes each action against the canonical UUID.
use super::{boss_request, flags};
use anyhow::{Context, bail, ensure};
use serde_json::json;
use uuid::Uuid;
use waku_protocol::boss::{BossEmployee, BossOperation, BossResult, EmployeeRuntimeSnapshot};

fn lookup(
    selector: &str,
    runtime: bool,
) -> anyhow::Result<(Box<BossEmployee>, Option<Box<EmployeeRuntimeSnapshot>>)> {
    let BossResult::EmployeeInspection { employee, runtime } =
        boss_request(BossOperation::InspectEmployee {
            selector: selector.into(),
            runtime,
        })?
    else {
        bail!("unexpected employee inspection result")
    };
    Ok((employee, runtime))
}

pub(super) fn id(selector: &str) -> anyhow::Result<Uuid> {
    if let Ok(id) = Uuid::parse_str(selector) {
        return Ok(id);
    }
    Ok(lookup(selector, false)?.0.session_id)
}

pub(super) fn inspect(args: Vec<String>) -> anyhow::Result<()> {
    let (pos, opts) = flags(args, &["full", "turn"], true)?;
    ensure!(
        pos.len() == 1,
        "usage: boss inspect EMPLOYEE_ID [--full | --turn N]"
    );
    let (e, runtime) = lookup(&pos[0], true)?;
    let ticket = e.ticket.as_ref();
    let mut result = json!({
        "handle": e.handle(), "taskId": e.session_id, "title": e.job_title,
        "supervisor": e.supervisor_id, "controller": e.controller_id.unwrap_or(e.supervisor_id),
        "status": e.lifecycle(), "cancelled": e.cancelled, "expiry": e.expiry,
        "assignment": e.assignment, "goal": e.work_goal, "blocker": e.blocker,
        "planBlockers": e.plan_blockers, "needsAttention": e.needs_attention,
        "project": ticket.map(|t| &t.project), "model": ticket.map(|t| &t.model),
        "runtime": runtime, "provider": ticket.map(|t| t.provider),
        "reasoningEffort": ticket.and_then(|t| t.reasoning_effort.as_ref()),
        "baseBranch": ticket.and_then(|t| t.base_branch.as_ref()),
        "requestedWorkspace": ticket.and_then(|t| t.workspace.as_ref()),
        "checks": ticket.map(|t| &t.checks), "resources": ticket.map(|t| &t.resources),
        "blockedBy": ticket.map(|t| &t.blocked_by),
        "interruptions": ticket.map(|t| &t.interruptions),
    });
    if opts.contains_key("full") {
        result["employee"] = json!(e);
    }
    if let Some(raw) = opts.get("turn") {
        let turn = raw.parse::<usize>().context("invalid turn")?;
        ensure!(
            turn > 0 && !opts.contains_key("full"),
            "use --turn N with a positive turn and without --full"
        );
        let BossResult::Transcript { transcript } = boss_request(BossOperation::Transcript {
            session_id: e.session_id,
            turn: Some(turn),
        })?
        else {
            bail!("unexpected transcript result")
        };
        result["transcript"] = json!(transcript);
    }
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
