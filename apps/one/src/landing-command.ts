import { desktopText, type DesktopLocale } from './desktop-language'
import { recordOperation } from './action-journal'
import { invalidateCheckout } from './workspace-invalidation'
import { offerLandedPush } from './landing-follow-up'
import { landingJobMessage, landingMessage, landingOutcomeMessage } from './landing-message'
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
// Landing reports the resolved base name, not the path of its worktree.
// A local base need not have an upstream. Keep discovery off the receipt path.
export async function refreshLandedBase(client: WakuClient, cwd: string, base: string) {
  if (!client.connected) return
  try {
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'listRepoBranches', cwd },
    })
    if (!client.connected || reply.type !== 'workspace' || reply.result.type !== 'repoBranches') return
    const checkout = reply.result.entries?.find(
      (row) => row.remote == null && row.name === base && row.checkedOutIn,
    )?.checkedOutIn
    if (checkout && checkout !== cwd) invalidateCheckout(client, checkout)
  } catch {
    // A failed status read cannot undo a confirmed landing.
  }
}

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
  locale: DesktopLocale = 'en',
) {
  const store = landingStore(client)
  const journal = landingReceipts(owner, storage, locale)
  return store.land(
    owner.taskId,
    owner.cwd,
    base,
    strategy,
    (id, landed) => {
      void refreshLandedBase(client, owner.cwd, landed.base)
      if (!client.landingReceiptsAvailable) return
      void journal
        .save(client, id, landed)
        .then(changed)
        .catch((cause) =>
          warn(cause instanceof Error ? cause.message : 'Could not save landing notice.'),
        )
    },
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
  if ('landed' in outcome) void refreshLandedBase(client, cwd, outcome.landed.base)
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
  locale: DesktopLocale = 'en',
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
  const label = base ? desktopText(locale, 'git_panel.landing_onto', { base }) : desktopText(locale, 'git_panel.landing')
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
      const journal = landingReceipts(owner, storage, locale)
      let submitted: string | undefined
      let started = false
      let checkingRoot = false
      // An admission can join an existing job. Only follow a job owned by this task.
      const update = () => {
        const view = store.get(task.id, cwd)
        const job = view.job
        if (!job || job.kind !== 'land' || job.taskId !== task.id) return
        if (!landingCheckout(client, cwd, job)) {
          if (!checkingRoot && (job.state === 'queued' || job.state === 'running')) {
            checkingRoot = true
            void verifyLandingCheckout(client, cwd, job)
              .then((matches) => {
                if (matches && unsubscribe && store.get(task.id, cwd).job?.id === job.id) update()
              })
              .catch(() => {})
              .finally(() => {
                checkingRoot = false
              })
          }
          return
        }
        id = job.id
        const message = landingJobMessage(job, locale)
        if (!message) return
        if (view.phase === 'unavailable')
          show(desktopText(locale, 'git_panel.land_status_unavailable'))
        else if (view.phase === 'canceling') show(desktopText(locale, 'git_panel.land_canceling'))
        else if (job.state === 'queued' || job.state === 'running') {
          show(
            message.content,
            undefined,
            job.state === 'queued'
              ? () => {
                  if (client.connected && current() && store.get(task.id, cwd).job?.id === job.id)
                    void store.cancel(task.id, cwd)
                }
              : null,
          )
          if (
            !started &&
            submitted === job.id &&
            client.landingReceiptsAvailable &&
            !owner.incognito
          ) {
            started = true
            try {
              void journal.startProgress(client, message)?.then((saved) => {
                if (!saved)
                  warn('Could not save landing progress. Keep the app open until landing finishes.')
              })
            } catch {
              warn('Could not save landing progress. Keep the app open until landing finishes.')
            }
          }
        } else if (started && submitted === job.id && message.notice?.type !== 'landed') {
          void journal
            .finishProgress(client, job)
            .then((saved) => {
              if (saved) changed()
            })
            .catch(() => warn('Could not save the landing result. Reopen Git to check again.'))
        }
      }
      unsubscribe = store.subscribe(task.id, cwd, update)
      show(desktopText(locale, 'git_panel.land_requesting'))
      const existing = store.get(task.id, cwd)
      if (existing.phase === 'unavailable')
        throw new Error(desktopText(locale, 'git_panel.land_status_unavailable'))
      if (existing.job?.state === 'queued' || existing.job?.state === 'running') update()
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
          show(desktopText(locale, 'git_panel.land_requesting'))
        },
        catalog.type === 'taskState' ? catalog : undefined,
        locale,
      )
      const admitted = store.get(task.id, cwd).job
      if (
        admitted?.taskId !== task.id ||
        admitted.kind !== 'land' ||
        !(await verifyLandingCheckout(client, cwd, admitted))
      ) {
        progress.message = null
        progress.cancel = null
        warn('Another task owns this landing. Check Git for its result.')
        return true
      }
      id = admitted.id
      if (submitted === id) recordOperation(client, task, 'land')
      if (submitted === id && 'landed' in outcome) offerLandedPush(client, owner, outcome.landed.base)
      if (submitted === id && 'alreadyLanded' in outcome && current()) alreadyLanded?.()
      if (submitted === id && 'conflict' in outcome) stopped?.({ jobId: id })
    } else {
      show(label)
      outcome = await legacyLand(client, owner, base, storage, stopped)
      recordOperation(client, task, 'land')
      if ('landed' in outcome) offerLandedPush(client, owner, outcome.landed.base)
      if ('alreadyLanded' in outcome && current()) alreadyLanded?.()
    }
    const result = landingOutcomeMessage(id, outcome, locale)
    show(result.content, result.notice)
    return 'conflict' in outcome
  } catch (cause) {
    if (cause instanceof LandingCanceledError) {
      show(desktopText(locale, 'git_panel.land_canceled'))
      return false
    }
    show(cause instanceof Error ? cause.message : desktopText(locale, 'git_panel.land_status_unavailable'))
    throw cause
  } finally {
    unsubscribe?.()
    unsubscribe = undefined
  }
}

// Reattach only to an admitted transcript operation. A Git panel submission
// can use the same checkout without having a progress row or a Cancel action here.
export function resumeLandingProgress(
  client: WakuClient,
  task: AgentSession,
  daemon: string,
  storage: Storage,
  current: () => boolean,
  existingId?: string,
  locale: DesktopLocale = 'en',
) {
  if (
    !client.landingQueueAvailable ||
    !client.landingReceiptsAvailable ||
    task.incognito ||
    task.workspace?.kind !== 'worktree' ||
    task.workspace.adoptedBy
  )
    return
  const cwd = task.workspace.path
  const taskId = task.id
  const journal = landingReceipts(
    {
      daemon,
      cwd,
      taskId,
      historyGeneration: task.history_generation ?? 0,
      incognito: false,
    },
    storage,
    locale,
  )
  const ids = new Set(journal.pendingProgress())
  const refreshed = new Set<string>()
  if (existingId) ids.add(existingId)
  if (!ids.size) return
  const progress = landingProgress(client, task)
  const store = landingStore(client)
  let active = true
  let revision = 0
  let cancel: (() => void) | null = null
  async function update() {
    const version = ++revision
    const view = store.get(taskId, cwd)
    const job = view.job
    const valid = () => active && current() && version === revision
    if (progress.cancel === cancel) progress.cancel = null
    if (!job || !valid() || !ids.has(job.id) || job.taskId !== taskId || job.kind !== 'land') return
    if (view.phase === 'unavailable' || !client.connected) {
      progress.message = landingMessage(
        job.id,
        desktopText(locale, 'git_panel.land_status_unavailable'),
      )
      return
    }
    if (!(await verifyLandingCheckout(client, cwd, job)) || !valid()) return
    const message = landingJobMessage(job, locale)
    if (!message) return
    progress.message =
      view.phase === 'canceling' ? landingMessage(job.id, desktopText(locale, 'git_panel.land_canceling')) : message
    if (job.state === 'queued' && view.phase === 'known') {
      cancel = () => {
        if (valid() && client.connected && store.get(taskId, cwd).job?.id === job.id)
          void store.cancel(taskId, cwd)
      }
      progress.cancel = cancel
    }
    if (job.state === 'finished' || job.state === 'canceled') {
      if (job.state === 'finished' && !refreshed.has(job.id)) {
        refreshed.add(job.id)
        invalidateCheckout(client, cwd, taskId)
        if (job.result?.type === 'land' && 'landed' in job.result.outcome)
          void refreshLandedBase(client, cwd, job.result.outcome.landed.base)
      }
      if (job.id === existingId && !journal.pendingProgress().includes(job.id)) {
        // A GPUI progress receipt predates the One journal. Settle only an
        // existing system row, without adding notices to any other task.
        const result = await client.request(
          {
            type: 'saveLandingReceipt',
            historyGeneration: task.history_generation ?? 0,
            receipt: message,
            settled: true,
          },
          taskId,
        )
        if (result.type === 'ack') ids.delete(job.id)
      } else if (await journal.finishProgress(client, job, () => active && current()))
        ids.delete(job.id)
    }
  }
  function refresh() {
    void update().catch(() => {
      // Keep the receipt journal for a later reconnect or explicit Git recovery.
    })
  }
  const unsubscribe = store.subscribe(taskId, cwd, refresh)
  refresh()
  // A completed or expired job can have fallen out of the latest queue snapshot.
  void journal
    .recover(
      client,
      () => active && current(),
      (message) => {
        if (!ids.delete(message.id)) return
        if (!progress.message || progress.message.id === message.id) {
          progress.message = message
          progress.cancel = null
        }
      },
    )
    .catch(() => {
      // The next connection or Git panel visit can retry the original receipt.
    })
  return () => {
    active = false
    unsubscribe()
    if (progress.cancel === cancel) progress.cancel = null
  }
}
