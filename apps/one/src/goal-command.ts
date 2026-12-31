import { activateGoalDraft, recordGoalNotice } from './goal-draft'
import {
  managedGoalOperation,
  promptConfigurationForSession,
  sameSessionRuntimeOptions,
  type AgentSession,
  type GoalOperation,
  type SlashCommand,
  type ThreadGoal,
  type WakuClient,
} from '@waku/client'
import { discoverTaskCommands } from './command-submission'
import type { CompactTarget } from './compact-context'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'

export type GoalEditor = {
  target: CompactTarget
  goal: ThreadGoal | null
  managed: boolean
  objective: string
  replace: boolean
}

export function composerGoal(
  task: AgentSession,
  hydrated: AgentSession['thread_goal'],
  live?: AgentSession,
) {
  if (hydrated?.managedId) return hydrated
  if (live?.id === task.id && live.thread_goal !== undefined && !live.thread_goal?.managedId)
    return live.thread_goal
  return hydrated === undefined ? task.thread_goal : hydrated
}

export function terminalGoal(goal: ThreadGoal) {
  return goal.status === 'complete' || goal.status === 'budgetLimited'
}

export function goalStatus(status: 'active' | 'paused'): GoalOperation {
  return { kind: 'set', objective: null, status, replace: false }
}

export function saveObjective(
  goal: ThreadGoal | null,
  text: string,
  replace: boolean,
): GoalOperation {
  const objective = text.trim()
  if (!objective) throw new Error('Enter a goal first.')
  return {
    kind: 'set',
    objective,
    status: goal && !replace && !terminalGoal(goal) ? goal.status : 'active',
    replace: !!goal && replace,
  }
}

export function goalAction(
  args: string,
  goal: ThreadGoal | null,
): GoalOperation | Pick<GoalEditor, 'objective' | 'replace'> {
  switch (args) {
    case '':
    case 'edit':
      return { objective: goal?.objective ?? '', replace: false }
    case 'pause':
      return goalStatus('paused')
    case 'resume':
      return goalStatus('active')
    case 'clear':
      return { kind: 'clear' }
    default:
      if (goal && !terminalGoal(goal)) return { objective: args, replace: true }
      return saveObjective(goal, args, !!goal)
  }
}

function check(target: CompactTarget) {
  if (!target.client.connected || !target.current()) throw new Error('The selected task changed.')
}

async function loadTask(target: CompactTarget) {
  check(target)
  const { task, client, cwd } = target
  const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
  check(target)
  const live = result.type === 'session' && result.session
  if (
    !live ||
    live.id !== task.id ||
    live.project_id !== task.project_id ||
    (live.side_chat_of ?? null) !== (task.side_chat_of ?? null) ||
    !!live.incognito !== !!task.incognito ||
    live.archived_at != null ||
    !sameSessionRuntimeOptions(live, task) ||
    (live.history_generation ?? 0) !== (task.history_generation ?? 0) ||
    live.workspace?.kind === 'newWorktree' ||
    (live.workspace?.kind === 'worktree'
      ? live.workspace.adoptedBy || live.workspace.path !== cwd
      : task.workspace?.kind === 'worktree')
  )
    throw new Error('Task settings or workspace changed. Reopen the task.')
  return live
}

function verifyGoal(expected: ThreadGoal | null, live: AgentSession) {
  const goal = live.thread_goal
  if (
    goal?.managedId !== expected?.managedId ||
    goal?.objective !== expected?.objective ||
    goal?.status !== expected?.status
  )
    throw new Error('The goal changed. Reopen it before continuing.')
}

async function saveManagedOperation(
  target: CompactTarget,
  live: AgentSession,
  operation: GoalOperation,
  first: boolean,
) {
  const base =
    !first && operation.kind === 'set' && operation.objective
      ? recordGoalNotice(live, operation.objective)
      : live
  const { session, prompt } = managedGoalOperation(base, operation)
  // Filtered daemon views may omit a client-added system notice. Start at the
  // previous end either way. Turn-less notices never enter evaluation.
  if (base !== live && session.thread_goal?.managedId)
    session.thread_goal.managedSinceMessage = live.messages.length
  const now = Math.floor(Date.now() / 1000)
  const next = { ...session, updated_at: now }
  const park =
    prompt &&
    (live.status !== 'idle' ||
      live.turns.at(-1)?.status === 'running' ||
      !!session.queued_messages?.length)
  if (park && prompt)
    next.queued_messages = [
      ...(session.queued_messages ?? []),
      {
        id: crypto.randomUUID(),
        content: prompt,
        hidden: true,
        created_at: now,
        source: 'user',
        durable: false,
      },
    ]
  check(target)
  const saved = await target.client.request({
    type: 'saveTaskState',
    projects: [],
    sessions: [next],
    liveSessionIds: [live.id],
    sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved' || !saved.sessions.some((row) => row.id === live.id))
    throw new Error('The daemon did not save the managed goal.')
  const confirmed = await loadTask(target)
  if (operation.kind === 'clear' && confirmed.thread_goal)
    throw new Error('The daemon kept the current goal. It was not cleared.')
  verifyGoal(next.thread_goal ?? null, confirmed)
  if (
    park &&
    !confirmed.queued_messages?.some((row) => row.id === next.queued_messages?.at(-1)?.id)
  )
    throw new Error(
      'The goal was saved but its reminder was not queued. Resume it after this turn.',
    )
  target.goalChanged?.(confirmed)
  if (!prompt || park) return null
  return { prompt, session: confirmed }
}

export async function dispatchGoal(
  { target, goal, managed }: Pick<GoalEditor, 'target' | 'goal' | 'managed'>,
  operation: GoalOperation,
) {
  const first = target.draft
  if (target.draft) {
    if (operation.kind !== 'set' || !operation.objective) throw new Error('Set a goal first.')
    target = await activateGoalDraft(target, operation.objective)
  }
  const { client, task, cwd } = target
  await withWorkspaceUse(task.id, async () => {
    let live = await loadTask(target)
    verifyGoal(goal, live)
    let reminder: string | null = null
    if (managed) {
      const result = await saveManagedOperation(target, live, operation, first)
      if (!result) return
      reminder = result.prompt
      live = result.session
      goal = live.thread_goal ?? null
    }
    const attached = await client.request({ type: 'attachSession' }, task.id)
    check(target)
    if (attached.type !== 'sessionRuntime') throw new Error('Could not attach to the task.')
    const runtime =
      attached.runtimeId ?? (await startTaskRuntime(client, live, cwd, () => check(target)))
    check(target)
    await target.observe(live)
    const latest = await loadTask(target)
    verifyGoal(goal, latest)
    if (reminder) {
      if (
        latest.status !== 'idle' ||
        latest.queued_messages?.length ||
        latest.turns.at(-1)?.id !== live.turns.at(-1)?.id
      )
        throw new Error('The task changed after saving the goal. Check it before resuming.')
      const response = await client.request(
        {
          type: 'promptWithConfiguration',
          configuration: promptConfigurationForSession(latest),
          prompt: reminder,
          hidden: true,
          attachments: [],
          presentation: null,
          messageId: crypto.randomUUID(),
          turnId: crypto.randomUUID(),
        },
        task.id,
        runtime,
      )
      if (response.type !== 'ack') throw new Error('Could not confirm the goal reminder.')
      return
    }
    const result = await client.request({ type: 'goal', operation }, task.id, runtime)
    if (result.type !== 'ack') throw new Error('Could not confirm the goal request.')
  })
}

// A turn-status answer can arrive well after the user has resumed work.
// Recheck the turn, queue and goal after attaching, just before dispatch.
export async function pauseNativeGoalForDecision(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
  observe: () => Promise<void>,
) {
  const goal = task.thread_goal
  const turn = task.turns.at(-1)
  const active = () => current() && client.connected
  if (
    !active() ||
    task.provider !== 'codex' ||
    goal?.status !== 'active' ||
    goal.managedId ||
    turn?.status !== 'completed' ||
    task.queued_messages?.length ||
    task.incognito ||
    task.boss_managed ||
    task.planning ||
    task.status !== 'idle' ||
    task.archived_at != null ||
    task.workspace?.kind === 'newWorktree' ||
    (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy)
  )
    return false
  const objective = goal.objective
  const turnId = turn.id
  async function latest() {
    if (!active()) return false
    const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
    const fresh = response.type === 'session' && response.session
    return (
      active() &&
      !!fresh &&
      fresh.id === task.id &&
      fresh.project_id === task.project_id &&
      fresh.status === 'idle' &&
      !fresh.queued_messages?.length &&
      !fresh.incognito &&
      !fresh.boss_managed &&
      !fresh.planning &&
      fresh.archived_at == null &&
      fresh.thread_goal?.status === 'active' &&
      !fresh.thread_goal.managedId &&
      fresh.thread_goal.objective === objective &&
      fresh.turns.at(-1)?.id === turnId &&
      fresh.turns.at(-1)?.status === 'completed' &&
      (fresh.history_generation ?? 0) === (task.history_generation ?? 0) &&
      JSON.stringify(fresh.workspace) === JSON.stringify(task.workspace) &&
      sameSessionRuntimeOptions(fresh, task)
    )
  }
  return withWorkspaceUse(task.id, async () => {
    if (!(await latest())) return false
    const attached = await client.request({ type: 'attachSession' }, task.id)
    if (!active() || attached.type !== 'sessionRuntime') return false
    let runtime = attached.runtimeId
    if (!runtime) {
      const catalog = await client.request({ type: 'loadTaskState' })
      const project =
        catalog.type === 'taskState' && catalog.projects.find((row) => row.id === task.project_id)
      if (!project || !(await latest())) return false
      const cwd = task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
      runtime = await startTaskRuntime(
        client,
        task,
        cwd,
        () => {
          if (!active()) throw new Error('The task changed before the goal could pause.')
        },
        'ifAbsent',
      )
    }
    if (!active()) return false
    await observe()
    if (!(await latest())) return false
    const result = await client.request(
      { type: 'goal', operation: goalStatus('paused') },
      task.id,
      runtime,
    )
    if (result.type !== 'ack') throw new Error('Could not confirm the goal pause.')
    return true
  })
}

export async function submitGoal(
  target: CompactTarget,
  text: string,
  current: () => boolean,
  open: (editor: GoalEditor) => void,
  picked?: SlashCommand,
) {
  check(target)
  const commands = picked
    ? [picked]
    : await discoverTaskCommands(target.client, target.task, target.cwd)
  check(target)
  if (!current()) return true
  const entry = commands.find((command) => command.name === 'goal')
  if (entry?.scope === 'Project' || entry?.scope === 'User') return false
  const session = target.draft ? target.task : await loadTask(target)
  if (!current()) return true
  const goal = session.thread_goal ?? null
  const managed = !!goal?.managedId || session.provider !== 'codex' || entry?.scope !== 'Builtin'
  const action = goalAction(text.trim().slice('/goal'.length).trim(), goal)
  if ('kind' in action) await dispatchGoal({ target, goal, managed }, action)
  else open({ target, goal, managed, ...action })
  return true
}

function tokens(value: number) {
  if (value >= 999500) return (value / 1000000).toFixed(1) + 'M'
  if (value >= 1000) return (value / 1000).toFixed(1) + 'k'
  return String(Math.max(0, value))
}

function elapsed(seconds: number) {
  const minutes = Math.floor(seconds / 60)
  const hours = Math.floor(minutes / 60)
  const parts: string[] = []
  if (hours >= 24)
    parts.push(Math.floor(hours / 24) + 'd ' + (hours % 24) + 'h ' + (minutes % 60) + 'm')
  else if (hours) parts.push(hours + 'h' + (minutes % 60 ? ' ' + (minutes % 60) + 'm' : ''))
  else if (minutes) parts.push(minutes + 'm')
  else if (seconds > 0) parts.push(seconds + 's')
  return parts[0] ?? ''
}

const goalLabels = {
  active: 'Pursuing goal',
  paused: 'Goal paused',
  blocked: 'Goal stalled',
  usageLimited: 'Goal hit usage limits',
  budgetLimited: 'Goal unmet',
  complete: 'Goal achieved',
}

export function goalChipLabel(goal: ThreadGoal, liveSeconds: number) {
  const label = goalLabels[goal.status]
  if (goal.status !== 'active' && !terminalGoal(goal)) return label
  if (goal.tokenBudget != null)
    return label + ' (' + tokens(goal.tokensUsed) + ' / ' + tokens(goal.tokenBudget) + ')'
  if (goal.status === 'budgetLimited') return label
  const time = elapsed(goal.timeUsedSeconds + (goal.status === 'active' ? liveSeconds : 0))
  return time ? label + ' (' + time + ')' : label
}

export function goalUsage(goal: ThreadGoal) {
  const parts = []
  if (goal.timeUsedSeconds > 0) parts.push(elapsed(goal.timeUsedSeconds))
  if (goal.tokenBudget != null)
    parts.push(tokens(goal.tokensUsed) + ' / ' + tokens(goal.tokenBudget) + ' tokens')
  else if (goal.tokensUsed > 0) parts.push(tokens(goal.tokensUsed) + ' tokens')
  return parts.join(' · ')
}
