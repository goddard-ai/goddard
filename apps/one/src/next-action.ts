import { dismissStatus } from './status-store'
import { actionJournal } from './action-journal'
import {
  activitiesForBlock,
  isContextCompaction,
  type AgentSession,
  type EvalAnswer,
  type EvalQuestion,
  type WakuClient,
} from '@waku/client'
import { checkoutSignals } from './git-suggestions'
import { hasOpenPullRequest } from './sidebar-pull-request'
import { routingReady } from './auto-route'
import { turnEvaluation } from './turn-evaluation'
import { automaticAllowed, suggestions } from './suggestion-settings'
import { type PromptId, promptText, suggestedPrompts } from './suggested-prompts'
import { proxy } from 'onyxia/valtio'

const candidates = [
  'do-that',
  'whats-next',
  'implement-plan',
  'run-tests',
  'commit-changes',
  'add-tests',
  'review-changes',
  'open-pr',
  'fix-errors',
  'commit',
  'push',
  'land',
  'address-review',
  'fix-ci',
] as const
type PickId = (typeof candidates)[number]
const momentum = new Set<PickId>([
  'do-that',
  'implement-plan',
  'run-tests',
  'commit-changes',
  'open-pr',
  'fix-errors',
  'commit',
  'push',
  'land',
  'address-review',
  'fix-ci',
])
export function nextPrompt(
  answer: EvalAnswer | undefined,
  criteria: Record<string, unknown>,
  fast: boolean,
  disabled: readonly string[],
) {
  if (answer?.type !== 'choice') return
  const id = candidates.find((id) => id === answer.choice)
  if (!id || !Object.hasOwn(criteria, id) || disabled.includes(id)) return
  const top = answer.probabilities[id] ?? 0
  const second = Math.max(
    0,
    ...Object.entries(answer.probabilities)
      .filter(([key]) => key !== id)
      .map(([, probability]) => probability),
  )
  const relaxed = fast && momentum.has(id)
  if (top <= 1 && top >= (relaxed ? 0.35 : 0.5) && top - second >= (relaxed ? 0.05 : 0.15))
    return id
}
function eligible(task: AgentSession) {
  const turn = task.turns.at(-1)
  return !task.planning &&
    !task.incognito &&
    !task.archived_at &&
    !task.boss_managed &&
    task.status === 'idle' &&
    !task.queued_messages?.length &&
    turn?.status === 'completed'
    ? turn.id
    : undefined
}
export function nextQuestions(
  task: AgentSession,
  turnId: string,
  fast: boolean,
  ahead?: number,
  openPR = true,
) {
  const criteria: Record<string, string | null> = {
    archive: 'Archive this session',
    'new-task': 'Start a new task',
    'new-worktree': 'Start a task in a new worktree',
    'new-prompt': 'Write and send a prompt of their own — something not listed',
    other: null,
  }
  function add(id: Exclude<PickId, 'commit' | 'push' | 'land'>) {
    criteria[id] = promptText('en', id, suggestedPrompts.state.overrides).condition
  }
  add('do-that')
  add('whats-next')
  if (task.phase === 'planning') add('implement-plan')
  if (task.turns.at(-1)?.checkpoint?.files.length) {
    add('run-tests')
    add('commit-changes')
    add('add-tests')
    add('review-changes')
    if (openPR) add('open-pr')
    criteria.commit = 'Commit the changes through the Git UI'
    criteria.push = 'Push the work to its remote'
    criteria.revert = 'Rewind the workspace to before this turn'
  }
  if (
    task.transcript_blocks.some(
      (b) =>
        b.turn_id === turnId &&
        activitiesForBlock(b).some((a) => a.failed && !isContextCompaction(a)),
    )
  )
    add('fix-errors')
  if (task.workspace?.kind === 'worktree' && ahead !== 0)
    criteria.land =
      "Land the worktree's current commits onto its base. A positive unlandedCommits count means there is new work to land, even if the user landed the worktree before."
  const instructions =
    "The assistant's turn just settled. Which of these is the user most likely to do before their next prompt in this session? Judge from the turn's outcome and the user's recent actions." +
    (fast
      ? ' The user runs a move-fast, break-things posture: prefer picks that push the work forward — land, push, commit, fix, keep going — over review or tidy-up.'
      : '')
  return {
    nextAction: { type: 'choice', instructions, criteria },
    taskType: {
      type: 'choice',
      instructions: 'Classify what the user asked this turn to do.',
      criteria: {
        fix: 'Repair a bug, failure, or regression',
        feature: 'Build new behavior or UI',
        refactor: 'Restructure without changing behavior',
        question: 'Answer or explain — no code change expected',
        chore: 'Maintenance: deps, config, cleanup',
        other: null,
      },
    },
  } satisfies Record<string, EvalQuestion>
}
export function canSuggestPR(client: WakuClient, id: string) {
  const snapshot = checkoutSignals(client)[id]
  return (
    !snapshot?.branch ||
    (snapshot.branch !== snapshot.remoteDefault &&
      !hasOpenPullRequest(client, snapshot.cwd, snapshot.branch))
  )
}
export async function predictPrompt(
  client: WakuClient,
  taskId: string,
  turnId: string,
  current: () => boolean,
) {
  const valid = () => current() && client.connected && suggestions.state.enabled
  if (!valid()) return
  const config = await client.request({ type: 'getSettings' })
  if (!valid() || config.type !== 'settings' || !routingReady(config.settings)) return
  const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
  if (
    !valid() ||
    response.type !== 'session' ||
    response.session?.id !== taskId ||
    eligible(response.session) !== turnId
  )
    return
  const task = response.session
  const owner = taskOwner(task)
  const tree = task.workspace?.kind === 'worktree' ? task.workspace : null
  let ahead: number | undefined
  if (tree) {
    const result = await client
      .request({
        type: 'workspace',
        operation: { type: 'inspectGitPanel', cwd: tree.path, base: tree.baseBranch ?? null },
      })
      .catch(() => null)
    if (!valid()) return
    if (result?.type === 'workspace' && result.result.type === 'gitPanel' && result.result.snapshot)
      ahead = result.result.snapshot.land_target?.ahead ?? 0
  }
  const questions = nextQuestions(
    task,
    turnId,
    suggestions.state.fast,
    ahead,
    canSuggestPR(client, taskId),
  )
  const state = {
    ...turnEvaluation(task, turnId),
    contextUsage: task.context_usage ?? null,
    worktree: !!tree,
    recentActions: recentActions(client),
    ...(ahead === undefined ? {} : { unlandedCommits: ahead }),
  }
  const result = await client.request(
    { type: 'evaluate', questions, state, feature: 'next-action', timeoutSecs: null },
    taskId,
  )
  if (!valid() || result.type !== 'evaluation') return
  const answer = result.evaluation.answers.nextAction
  const type = result.evaluation.answers.taskType
  const predictionId = actionJournal(client).predict(taskId, answer, {
    turn: turnId,
    taskType: type?.type === 'choice' ? type.choice : null,
  })
  const pick = nextPrompt(
    answer,
    questions.nextAction.criteria,
    suggestions.state.fast,
    suggestions.state.disabled,
  )
  if (pick && answer?.type === 'choice')
    return {
      pick,
      predictionId,
      completedAt: task.turns.at(-1)?.completed_at,
      probability: answer.probabilities[pick] ?? 0,
      owner,
    }
}

function taskOwner(task: AgentSession) {
  return JSON.stringify([
    task.project_id,
    task.workspace,
    task.history_generation ?? 0,
    task.turns.at(-1)?.completed_at,
  ])
}
export type AutomaticPick = Exclude<PickId, 'commit'>
export type DispatchAutomatic = (action: AutomaticPick, turn: string) => boolean

// Hold only turn IDs for background tasks. A selected composer claims a
// witnessed completion once, even across remounts and rapid selection changes.
type Ticket = {
  turn: string
  started: boolean
  pick?: PickId
  cwd?: string
  branch?: string | null
  predictionId?: string
  notification?: string
}
const owners = new WeakMap<WakuClient, typeof empty>()
const empty = proxy<Record<string, Ticket | undefined>>({})
export function predictionQueue(client: WakuClient | null) {
  if (!client) return empty
  let queue = owners.get(client)
  if (!queue) {
    queue = proxy<Record<string, Ticket | undefined>>({})
    owners.set(client, queue)
  }
  return queue
}
export function recentActions(client: WakuClient) {
  return actionJournal(client).recent()
}
export function recordPrompt(client: WakuClient, taskId: string, id?: PromptId) {
  dismissStatus(client, taskId)
  delete predictionQueue(client)[taskId]
  actionJournal(client).record(taskId, id ?? 'new-prompt')
}
export function forgetPredictions(client: WakuClient | null) {
  if (!client) return
  const queue = predictionQueue(client)
  for (const id of Object.keys(queue)) delete queue[id]
}
export function witnessTurn(client: WakuClient, task: AgentSession, settled: boolean) {
  const queue = predictionQueue(client)
  const turn = eligible(task)
  if (!turn || !suggestions.state.enabled) {
    delete queue[task.id]
    return
  }
  if (settled && queue[task.id]?.turn !== turn) queue[task.id] = { turn, started: false }
  else if (queue[task.id]?.turn !== turn) delete queue[task.id]
}
export async function claimPrediction(
  client: WakuClient,
  id: string,
  dispatch?: DispatchAutomatic,
) {
  const queue = predictionQueue(client)
  const ticket = queue[id]
  if (!ticket || ticket.started) return
  ticket.started = true
  const checkout = checkoutSignals(client)[id]
  const thresholds = { ...suggestions.state.automatic }
  const templates = { ...suggestedPrompts.state.overrides }
  const journal = actionJournal(client)
  const last = journal.latest(id)
  const current = () => queue[id] === ticket && last === journal.latest(id)
  try {
    const prediction = await predictPrompt(client, id, ticket.turn, current)
    if (!prediction || !current()) return
    const { pick, probability, owner } = prediction
    if (pick === 'open-pr' && !canSuggestPR(client, id)) return
    if (pick === 'commit' || pick === 'push' || pick === 'land' || pick === 'open-pr') {
      const latest = checkoutSignals(client)[id]
      if (checkout && (checkout.cwd !== latest?.cwd || checkout.branch !== latest.branch)) return
      if (latest) {
        ticket.cwd = latest.cwd
        ticket.branch = latest.branch
      }
    }
    ticket.pick = pick
    ticket.predictionId = prediction.predictionId
    journal.attach(prediction.predictionId, ticket)
    // Only this evaluation can trigger an automatic dispatch. Never replay it
    // on remount, when editing a threshold, or after another action intervenes.
    if (
      !dispatch ||
      (last && prediction.completedAt != null && last.at > prediction.completedAt) ||
      pick === 'commit' ||
      thresholds[pick] !== suggestions.state.automatic[pick] ||
      !automaticAllowed(suggestions.state, pick, probability)
    )
      return
    const fresh = await client.request({ type: 'hydrateSession', sessionId: id })
    if (!current() || !client.connected || fresh.type !== 'session') return
    if (
      fresh.session?.id !== id ||
      eligible(fresh.session) !== ticket.turn ||
      taskOwner(fresh.session) !== owner
    ) {
      delete queue[id]
      return
    }
    if (
      (pick !== 'land' &&
        pick !== 'push' &&
        templates[pick] !== suggestedPrompts.state.overrides[pick]) ||
      !automaticAllowed(suggestions.state, pick, probability) ||
      thresholds[pick] !== suggestions.state.automatic[pick]
    )
      return
    if (pick === 'open-pr' && !canSuggestPR(client, id)) return
    if (
      (pick === 'push' || pick === 'land') &&
      (!checkout || checkoutSignals(client)[id] !== checkout)
    )
      return
    if (ticket.pick === pick && dispatch(pick, ticket.turn)) {
      journal.adopt(ticket.predictionId)
      if (current()) delete queue[id]
    }
  } catch {
    // Prediction failure never blocks manual input.
  }
}
