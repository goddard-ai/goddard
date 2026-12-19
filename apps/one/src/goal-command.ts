import { activateGoalDraft } from './goal-draft'
import {
  sameSessionRuntimeOptions,
  type AgentSession,
  type GoalOperation,
  type SlashCommand,
  type ThreadGoal,
} from '@waku/client'
import { discoverTaskCommands } from './command-submission'
import type { CompactTarget } from './compact-context'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'

export type GoalEditor = {
  target: CompactTarget
  goal: ThreadGoal | null
  objective: string
  replace: boolean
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
    goal?.managedId ||
    goal?.objective !== expected?.objective ||
    goal?.status !== expected?.status
  )
    throw new Error('The goal changed. Reopen it before continuing.')
}

export async function dispatchGoal(
  { target, goal }: Pick<GoalEditor, 'target' | 'goal'>,
  operation: GoalOperation,
) {
  if (target.draft) {
    if (operation.kind !== 'set' || !operation.objective) throw new Error('Set a goal first.')
    target = await activateGoalDraft(target, operation.objective)
  }
  const { client, task, cwd } = target
  await withWorkspaceUse(task.id, async () => {
    const live = await loadTask(target)
    verifyGoal(goal, live)
    const attached = await client.request({ type: 'attachSession' }, task.id)
    check(target)
    if (attached.type !== 'sessionRuntime') throw new Error('Could not attach to the task.')
    const runtime =
      attached.runtimeId ?? (await startTaskRuntime(client, live, cwd, () => check(target)))
    check(target)
    await target.observe(live)
    verifyGoal(goal, await loadTask(target))
    const result = await client.request({ type: 'goal', operation }, task.id, runtime)
    if (result.type !== 'ack') throw new Error('Could not confirm the goal request.')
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
  if (target.task.provider !== 'codex' || entry?.scope !== 'Builtin')
    throw new Error('Goddard-managed goals are not available in One yet.')
  const session = target.draft ? target.task : await loadTask(target)
  if (!current()) return true
  const goal = session.thread_goal ?? null
  if (goal?.managedId) throw new Error('Goddard-managed goals are not available in One yet.')
  const action = goalAction(text.trim().slice('/goal'.length).trim(), goal)
  if ('kind' in action) await dispatchGoal({ target, goal }, action)
  else open({ target, goal, ...action })
  return true
}

function tokens(value: number) {
  if (value >= 999500) return (value / 1000000).toFixed(1) + 'M'
  if (value >= 1000) return (value / 1000).toFixed(1) + 'k'
  return String(Math.max(0, value))
}

export function goalUsage(goal: ThreadGoal) {
  const seconds = goal.timeUsedSeconds
  const minutes = Math.floor(seconds / 60)
  const hours = Math.floor(minutes / 60)
  const parts: string[] = []
  if (hours >= 24)
    parts.push(Math.floor(hours / 24) + 'd ' + (hours % 24) + 'h ' + (minutes % 60) + 'm')
  else if (hours) parts.push(hours + 'h' + (minutes % 60 ? ' ' + (minutes % 60) + 'm' : ''))
  else if (minutes) parts.push(minutes + 'm')
  else if (seconds > 0) parts.push(seconds + 's')
  if (goal.tokenBudget != null)
    parts.push(tokens(goal.tokensUsed) + ' / ' + tokens(goal.tokenBudget) + ' tokens')
  else if (goal.tokensUsed > 0) parts.push(tokens(goal.tokensUsed) + ' tokens')
  return parts.join(' · ')
}
