import { withWorkspaceUse } from './workspace-use'
import {
  managedGoalDecision,
  managedGoalPrompt,
  queuedMessageIsManagedGoal,
  MANAGED_GOAL_QUESTION,
  sameSessionRuntimeOptions,
  promptConfigurationForSession,
  activitiesForBlock,
  type AgentSession,
  type DaemonSettings,
  type EvalAnswer,
  type ThreadGoalStatus,
  type WakuClient,
} from '@waku/client'

export { managedGoalPrompt }

export function goalDecision(answer?: EvalAnswer): ThreadGoalStatus {
  const decision = managedGoalDecision(answer)
  return decision === 'continue' ? 'active' : decision
}

function evalReady(settings: DaemonSettings) {
  const provider = settings.eval?.provider
  if (!provider || provider === 'openRouter') return false
  const entry = settings.inference?.[provider]
  return (
    entry?.credentialConfigured && (provider !== 'cloudflare' || !!entry.config?.account_id?.trim())
  )
}

export function settledGoal(task: AgentSession) {
  const goal = task.thread_goal
  const turn = task.turns.at(-1)
  if (
    !turn ||
    turn.status === 'running' ||
    !goal?.managedId ||
    goal.status !== 'active' ||
    goal.managedLastTurn === turn.id ||
    goal.managedSinceMessage == null ||
    !Number.isSafeInteger(goal.managedSinceMessage) ||
    goal.managedSinceMessage < 0 ||
    task.queued_messages?.length ||
    task.archived_at != null ||
    task.boss_managed ||
    task.incognito ||
    task.workspace?.kind === 'newWorktree' ||
    (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy) ||
    ['working', 'connecting', 'waiting', 'background'].includes(task.status)
  )
    return null
  const messages = task.messages.slice(goal.managedSinceMessage)
  if (!messages.some((m) => m.turn_id === turn.id)) return null
  const first = messages.find((m) => m.turn_id)?.turn_id
  const index = task.turns.findIndex((t) => t.id === first)
  return {
    goalId: goal.managedId,
    turnId: turn.id,
    objective: goal.objective,
    messages,
    canEvaluate:
      task.status === 'idle' &&
      turn.status === 'completed' &&
      index >= 0 &&
      task.turns.length - index <= 20,
  }
}

type Settlement = NonNullable<ReturnType<typeof settledGoal>>

export function evaluationState(task: AgentSession, settlement: Settlement) {
  const { messages, objective } = settlement
  const conversation = messages
    .filter((m) => m.role === 'assistant' || m.role === 'user')
    .slice(-40)
    .map((m) => ({ role: m.role, text: Array.from(m.content).slice(0, 4000).join('') }))
  const ids = new Set(messages.map((m) => m.turn_id))
  const activities = task.transcript_blocks
    .filter((block) => block.turn_id && ids.has(block.turn_id))
    .flatMap(activitiesForBlock)
    .slice(-60)
    .map((a) => ({
      title: a.title,
      tool: a.tool_name ?? null,
      failed: a.failed,
      detail: Array.from(a.detail ?? '')
        .slice(0, 250)
        .join(''),
      output: Array.from(a.output ?? '')
        .slice(-500)
        .join(''),
    }))
  return { goal: objective, conversation, activities }
}

export async function evaluateGoal(
  client: WakuClient,
  task: AgentSession,
  settlement: Settlement,
  current: () => boolean,
): Promise<ThreadGoalStatus | null> {
  if (!settlement.canEvaluate) return 'paused'
  try {
    const settings = await client.request({ type: 'getSettings' })
    if (!current()) return null
    if (settings.type !== 'settings' || !evalReady(settings.settings)) return 'paused'
    const { goalId, turnId } = settlement
    const claim = await client.request({ type: 'claimManagedGoalTurn', goalId, turnId }, task.id)
    if (!current()) return null
    if (claim.type !== 'managedGoalTurnClaimed') return 'paused'
    if (!claim.claimed) return null
    const response = await client.request(
      {
        type: 'evaluate',
        feature: 'managed-goal',
        timeoutSecs: null,
        state: evaluationState(task, settlement),
        questions: MANAGED_GOAL_QUESTION,
      },
      task.id,
    )
    if (!current()) return null
    return goalDecision(
      response.type === 'evaluation' ? response.evaluation.answers.next : undefined,
    )
  } catch {
    return current() ? 'paused' : null
  }
}

function parkedGoal(task: AgentSession) {
  const goal = task.thread_goal
  const turn = task.turns.at(-1)
  const queue = task.queued_messages ?? []
  const entry = queue[0]
  if (
    !entry ||
    queue.length !== 1 ||
    !queuedMessageIsManagedGoal(entry) ||
    entry.durable ||
    !goal?.managedId ||
    goal.status !== 'active' ||
    task.status !== 'idle' ||
    turn?.status !== 'completed' ||
    goal.managedLastTurn === turn.id ||
    task.archived_at != null ||
    task.incognito ||
    task.boss_managed ||
    task.workspace?.kind === 'newWorktree' ||
    (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy) ||
    (entry.content !== managedGoalPrompt(goal.objective, true) &&
      entry.content !== managedGoalPrompt(goal.objective, false))
  )
    return null
  return { goalId: goal.managedId, turnId: turn.id, objective: goal.objective, entry }
}

export async function settleManagedGoal(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
  beforeDispatch: () => Promise<void>,
  observe: () => Promise<void>,
  needsDecision = false,
) {
  const parked = parkedGoal(task)
  const settled = parked ?? settledGoal(task)
  if (!settled || !current()) return false
  const { goalId, turnId, objective } = settled
  let status: ThreadGoalStatus | null
  // A confirmed user decision supersedes the ordinary continuation check.
  // Claim the turn even when pausing so another client cannot send a reminder.
  const pause = needsDecision && !parked && task.turns.at(-1)?.status === 'completed'
  if ('entry' in settled || pause) {
    const claim = await client.request({ type: 'claimManagedGoalTurn', goalId, turnId }, task.id)
    if (claim.type !== 'managedGoalTurnClaimed' || !claim.claimed) return false
    status = pause ? 'paused' : 'active'
  } else status = await evaluateGoal(client, task, settled, current)
  if (!status || !current()) return false
  async function reload(expectParked = false) {
    if (!current()) return null
    const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
    if (!current() || response.type !== 'session' || !response.session) return null
    const fresh = response.session
    if (
      fresh.id !== task.id ||
      fresh.project_id !== task.project_id ||
      fresh.thread_goal?.managedId !== goalId ||
      fresh.thread_goal.status !== 'active' ||
      fresh.thread_goal.objective !== objective ||
      fresh.turns.at(-1)?.id !== turnId ||
      fresh.turns.at(-1)?.status !== task.turns.at(-1)?.status ||
      (expectParked
        ? parkedGoal(fresh)?.entry.id !== parked?.entry.id
        : fresh.queued_messages?.length) ||
      fresh.archived_at != null ||
      fresh.incognito ||
      fresh.boss_managed ||
      fresh.history_generation !== task.history_generation ||
      fresh.status !== task.status ||
      JSON.stringify(fresh.workspace) !== JSON.stringify(task.workspace) ||
      !sameSessionRuntimeOptions(fresh, task)
    )
      return null
    return fresh
  }
  const fresh = await reload(!!parked)
  if (!fresh || fresh.thread_goal?.managedLastTurn === turnId || !fresh.thread_goal) return false
  const next = {
    ...fresh,
    queued_messages: parked ? [] : fresh.queued_messages,
    updated_at: Math.floor(Date.now() / 1000),
    thread_goal: { ...fresh.thread_goal, status, managedLastTurn: turnId },
  }
  const result = await client.request({
    type: 'saveTaskState',
    projects: [],
    sessions: [next],
    sessionTails: [],
    liveSessionIds: [task.id],
  })
  if (!current()) return false
  if (result.type !== 'taskStateSaved' || !result.sessions.some((s) => s.id === task.id))
    throw new Error('Could not save the goal decision.')
  if (status !== 'active') return true
  await withWorkspaceUse(task.id, async () => {
    if (!current()) return
    await beforeDispatch()
    if (!current()) return
    const attached = await client.request({ type: 'attachSession' }, task.id)
    if (!current()) return
    if (attached.type !== 'sessionRuntime' || !attached.runtimeId)
      throw new Error('The goal runtime disconnected. Resume the goal to continue.')
    await observe()
    const live = await reload()
    if (!live || live.thread_goal?.managedLastTurn !== turnId || live.status !== 'idle') return
    const response = await client.request(
      {
        type: 'promptWithConfiguration',
        configuration: promptConfigurationForSession(live),
        prompt: parked?.entry.content ?? managedGoalPrompt(objective, true),
        turnId: crypto.randomUUID(),
        messageId: parked?.entry.id ?? crypto.randomUUID(),
        hidden: true,
        attachments: [],
        presentation: null,
      },
      task.id,
      attached.runtimeId,
    )
    if (response.type !== 'ack') throw new Error('Could not confirm the goal reminder.')
  })
  return true
}
