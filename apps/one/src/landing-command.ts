import type { LandingResolution } from './auto-resolve-landing'
import { landingCheckout, verifyLandingCheckout } from './git-landing-recovery'
import {
  landingStore,
  LandingCanceledError,
  type WakuClient,
  type AgentSession,
  type LandOutcome,
  type Message,
} from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { landingReceipts, type LandingCatalog } from './landing-receipt'

type Progress = { message: Message | null; cancel: (() => void) | null }
const empty = proxy<Progress>({ message: null, cancel: null })
const sessions = new WeakMap<WakuClient, Map<string, typeof empty>>()
export function landingProgress(client: WakuClient | null, task: AgentSession) {
  const worktree = task.workspace
  if (!client || worktree?.kind !== 'worktree') return empty
  let tasks = sessions.get(client)
  if (!tasks) sessions.set(client, (tasks = new Map()))
  const key = JSON.stringify([task.id, worktree.path, task.history_generation ?? 0])
  let progress = tasks.get(key)
  if (!progress) tasks.set(key, (progress = proxy<Progress>({ message: null, cancel: null })))
  return progress
}

type Owner = Parameters<typeof landingReceipts>[0]
export function submitQueuedLanding(
  client: WakuClient,
  owner: Owner,
  base: string | null,
  strategy: 'merge' | 'rebase',
  storage: Storage | null,
  changed: () => void,
  warn: (detail: string) => void,
  admitted?: (id: string) => void,
  catalog?: LandingCatalog,
) {
  const store = landingStore(client)
  const journal = landingReceipts(owner, storage)
  return store.land(
    owner.taskId,
    owner.cwd,
    base,
    strategy,
    client.landingReceiptsAvailable
      ? (id, landed) => {
          void journal
            .save(client, id, landed)
            .then(changed)
            .catch((cause) =>
              warn(cause instanceof Error ? cause.message : 'Could not save landing notice.'),
            )
        }
      : undefined,
    (id) => {
      admitted?.(id)
      if (client.landingReceiptsAvailable) {
        try {
          journal.remember(id, catalog)
        } catch {
          warn('Could not save landing recovery state. Keep the app open until landing finishes.')
        }
      }
    },
  )
}

async function legacyLand(
  client: WakuClient,
  owner: Owner,
  base: string | null,
  storage: Storage,
  stopped?: (attempt: LandingResolution['attempt']) => void,
) {
  const { taskId, cwd, daemon } = owner
  const key = 'goddard.one.legacy-landing:' + JSON.stringify([daemon, cwd])
  if (storage.getItem(key) !== null) throw new Error('Check the pending landing in Git.')
  const marker = 'pending:' + crypto.randomUUID()
  storage.setItem(key, marker)
  const reply = await client.request(
    { type: 'workspace', operation: { type: 'land', cwd, base, strategy: 'rebase' } },
    taskId,
  )
  if (reply.type !== 'workspace' || reply.result.type !== 'land' || storage.getItem(key) !== marker)
    throw new Error('Could not confirm the landing. Check Git before retrying.')
  const outcome = reply.result.outcome
  if ('conflict' in outcome) {
    const record = JSON.stringify({ taskId, marker, conflict: outcome.conflict })
    storage.setItem(key, record)
    stopped?.({ record })
  } else storage.removeItem(key)
  return outcome
}

export async function landTask(
  client: WakuClient,
  task: AgentSession,
  daemon: string,
  storage: Storage,
  current: () => boolean,
  changed: () => void,
  warn: (detail: string) => void,
  stopped?: (attempt: LandingResolution['attempt']) => void,
  alreadyLanded?: () => void,
) {
  const workspace = task.workspace
  if (workspace?.kind !== 'worktree' || workspace.adoptedBy)
    throw new Error('This task has no worktree to land.')
  const cwd = workspace.path
  const base = workspace.baseBranch ?? null
  const owner = {
    cwd,
    daemon,
    taskId: task.id,
    historyGeneration: task.history_generation ?? 0,
    incognito: !!task.incognito,
  }
  const catalog = await client.request({ type: 'loadTaskState' })
  const latest =
    catalog.type === 'taskState' ? catalog.sessions.find((row) => row.id === task.id) : null
  const live = latest?.workspace
  if (
    !latest ||
    latest.archived_at != null ||
    live?.kind !== 'worktree' ||
    live.adoptedBy ||
    live.path !== cwd ||
    (live.baseBranch ?? null) !== base ||
    live.branch !== workspace.branch ||
    (latest.history_generation ?? 0) !== owner.historyGeneration ||
    !!latest.incognito !== owner.incognito ||
    !current() ||
    !client.connected
  )
    throw new Error('The worktree task changed. Review it before landing.')
  const progress = landingProgress(client, task)
  let id: string = crypto.randomUUID()
  const created_at = Math.floor(Date.now() / 1000)
  const label = base ? 'Landing onto ' + base + '…' : 'Landing…'
  function show(content: string, notice?: Message['notice'], cancel: (() => void) | null = null) {
    progress.message = {
      id,
      turn_id: null,
      role: 'system',
      content,
      created_at,
      streaming: false,
      notice,
    }
    progress.cancel = cancel
  }
  let unsubscribe: (() => void) | undefined
  try {
    let outcome: LandOutcome
    if (client.landingQueueAvailable) {
      const store = landingStore(client)
      // An admission can join an existing job. Only follow a job owned by this task.
      const update = () => {
        const view = store.get(task.id, cwd)
        const job = view.job
        if (!job || job.kind !== 'land' || job.taskId !== task.id || !landingCheckout(client, cwd, job)) return
        id = job.id
        if (view.phase === 'canceling') show('Canceling queued landing…')
        else if (job.state === 'queued')
          show(
            job.position === 1 ? 'Queued · next' : 'Queued · #' + (job.position ?? 1),
            undefined,
            () => {
              if (store.get(task.id, cwd).job?.id === job.id) void store.cancel(task.id, cwd)
            },
          )
        else if (job.state === 'running') show(label)
      }
      unsubscribe = store.subscribe(task.id, cwd, update)
      show('Requesting landing…')
      const existing = store.get(task.id, cwd)
      if (existing.phase === 'unavailable')
        throw new Error('Landing status unavailable. Check Git before retrying.')
      if (existing.job?.state === 'queued' || existing.job?.state === 'running') update()
      let submitted: string | undefined
      outcome = await submitQueuedLanding(
        client,
        owner,
        base,
        'rebase',
        storage,
        changed,
        warn,
        (job) => {
          submitted = job
          id = job
          show('Requesting landing…')
        },
        catalog.type === 'taskState' ? catalog : undefined,
      )
      const admitted = store.get(task.id, cwd).job
      if (admitted?.taskId !== task.id || admitted.kind !== 'land' ||
          !await verifyLandingCheckout(client, cwd, admitted)) {
        progress.message = null
        progress.cancel = null
        warn('Another task owns this landing. Check Git for its result.')
        return true
      }
      id = admitted.id
      if (submitted === id && 'alreadyLanded' in outcome && current()) alreadyLanded?.()
      if (submitted === id && 'conflict' in outcome) stopped?.({ jobId: id })
    } else {
      show(label)
      outcome = await legacyLand(client, owner, base, storage, stopped)
      if ('alreadyLanded' in outcome && current()) alreadyLanded?.()
    }
    if ('landed' in outcome)
      show('Landed on ' + outcome.landed.base, { type: 'landed', ...outcome.landed })
    else if ('alreadyLanded' in outcome)
      show(outcome.alreadyLanded.base + ' already contains every commit here')
    else
      show(
        'Landing onto ' +
          outcome.conflict.base +
          ' stopped midway — the conflicts are still in the working tree.',
      )
    return 'conflict' in outcome
  } catch (cause) {
    if (cause instanceof LandingCanceledError) {
      show('Landing canceled')
      return false
    }
    show(cause instanceof Error ? cause.message : 'Landing status unavailable')
    throw cause
  } finally {
    unsubscribe?.()
  }
}
