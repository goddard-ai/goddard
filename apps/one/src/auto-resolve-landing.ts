import type { DesktopLocale } from './desktop-language'
import { observedLanding, type AgentSession, type WakuClient } from '@waku/client'
import { hasTaskStarted } from './git-base'
import { beginGitOperation, watchGitCheckout } from './git-operation'
import {
  checkLandingQueue,
  landingResolutionPrompt,
  legacyConflict,
  pendingLandingConflict,
} from './git-landing-recovery'
import type { SyncScope } from './palette-sync'
import { remoteGitOwnerMatches } from './remote-git-owner'
import type { RemoteQueue } from './remote-follow-ups'
import { captureTaskCheckout } from './palette-git'
import { loadComposerTarget, needsFollowUpQueue, sendRemotePrompt } from './send-prompt'

export type LandingOwner = {
  scope: SyncScope
  landingTaskId: string
  historyGeneration: number
  incognito: boolean
}
export type LandingResolution = LandingOwner & {
  target: { cwd: string }
  panelBase?: string
  attempt: { jobId: string } | { record: string }
}
export type OwnerDelivery = {
  queue: (id: string) => Pick<RemoteQueue, 'allowsComposerSend' | 'enqueue'> | null
  observe: (task: AgentSession) => Promise<void>
  freshFallback: boolean
}

export async function sendToWorktreeOwner(
  client: WakuClient,
  cwd: string,
  taskId: string,
  prompt: string,
  delivery: OwnerDelivery,
  current: () => boolean,
  recheck: () => Promise<void>,
  landing?: LandingOwner,
  shouldSend?: (owner: AgentSession) => boolean,
) {
  const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
  let task = response.type === 'session' ? response.session : null
  if (
    !current() ||
    !task ||
    task.id !== taskId ||
    task.workspace?.kind !== 'worktree' ||
    task.workspace.path !== cwd ||
    task.workspace.adoptedBy ||
    task.archived_at != null ||
    (landing &&
      ((task.history_generation ?? 0) !== landing.historyGeneration ||
        !!task.incognito !== landing.incognito))
  )
    throw new Error('The worktree task changed before conflict resolution.')
  if (task.quarantined || !hasTaskStarted(task)) {
    const catalog = await client.request({ type: 'loadTaskState' })
    if (!current() || catalog.type !== 'taskState')
      throw new Error('Could not verify the worktree owner.')
    // A task opened directly on the worktree directory has a local workspace.
    const localProjects = new Set(
      catalog.projects
        .filter((project) => project.kind !== 'friends' && project.path === cwd)
        .map((project) => project.id),
    )
    const eligible = (row: AgentSession) =>
      row.id !== taskId &&
      row.archived_at == null &&
      !row.quarantined &&
      hasTaskStarted(row) &&
      (row.workspace?.kind === 'worktree'
        ? !row.workspace.adoptedBy && row.workspace.path === cwd
        : row.workspace?.kind === 'local' && localProjects.has(row.project_id))
    const candidate = catalog.sessions.find(eligible)
    if (!candidate) return false
    const live = await client.request({ type: 'hydrateSession', sessionId: candidate.id })
    task = live.type === 'session' ? live.session : null
    if (
      !current() ||
      !task ||
      task.id !== candidate.id ||
      task.project_id !== candidate.project_id ||
      (task.history_generation ?? 0) !== (candidate.history_generation ?? 0) ||
      !!task.incognito !== !!candidate.incognito ||
      !eligible(task)
    )
      throw new Error('The worktree owner changed.')
  }
  if (shouldSend && !shouldSend(task)) return false
  const owner = task
  const busy = needsFollowUpQueue(owner)
  const projectPath = owner.workspace?.kind === 'local' ? cwd : null
  const checkout = captureTaskCheckout(owner, projectPath)
  const queue = delivery.queue(owner.id)
  if (!queue) throw new Error('The task queue is unavailable.')
  function check() {
    if (!current() || !queue?.allowsComposerSend(owner.id, client))
      throw new Error('The task is unavailable for conflict resolution.')
  }
  // The stopped HEAD can survive adoption, a rewind or a project move.
  // Revalidate the recipient after attachment and the final Git read.
  async function recheckOwner() {
    await recheck()
    check()
    if (projectPath) {
      const catalog = await client.request({ type: 'loadTaskState' })
      check()
      if (
        catalog.type !== 'taskState' ||
        !catalog.projects.some(
          (row) => row.id === owner.project_id && row.path === cwd && row.kind !== 'friends',
        )
      )
        throw new Error('The worktree owner changed.')
    }
    const latest = await loadComposerTarget(client, owner)
    check()
    if (
      !checkout.matches(latest, projectPath) ||
      latest.quarantined ||
      !hasTaskStarted(latest) ||
      needsFollowUpQueue(latest) !== busy ||
      (shouldSend && !shouldSend(latest))
    )
      throw new Error('The worktree owner changed.')
    return latest
  }
  check()
  if (busy) {
    const latest = await recheckOwner()
    check()
    await queue.enqueue(latest, prompt, [])
  } else {
    await sendRemotePrompt(
      client,
      task,
      prompt,
      async () => {
        check()
        await delivery.observe(owner)
        check()
        await recheckOwner()
      },
      [],
      undefined,
      check,
    )
  }
  return true
}

// Only a fresh submission can supply an attempt. Merely observing a stopped
// landing after a reconnect must never start another resolution turn.
export async function prepareLandingResolution(
  recovery: LandingResolution,
  storage: Storage,
  open: (prompt: string, current: () => boolean, recheck: () => Promise<void>) => Promise<void>,
  locale: DesktopLocale = 'en',
) {
  const { scope, landingTaskId: taskId, attempt } = recovery
  const { client, daemon, cwd, remoteOwner } = scope
  const checkout = JSON.stringify([daemon, cwd])
  function pending() {
    return pendingLandingConflict(
      storage,
      observedLanding(client, taskId, cwd),
      daemon,
      cwd,
      taskId,
      remoteOwner ?? undefined,
      client,
    )
  }
  const stopped = pending()
  if (
    !stopped ||
    recovery.target.cwd !== cwd ||
    (stopped.kind === 'queued'
      ? !('jobId' in attempt) || stopped.job.id !== attempt.jobId
      : !('record' in attempt) || stopped.record !== attempt.record)
  )
    throw new Error('The selected landing changed.')
  const result = stopped.kind === 'queued' ? stopped.job.result : null
  const conflict =
    stopped.kind === 'legacy'
      ? legacyConflict(stopped.record, taskId)
      : result?.type === 'land' && 'conflict' in result.outcome
        ? result.outcome.conflict
        : null
  if (!conflict) throw new Error('The landing conflict is unavailable.')
  const current = () => {
    if (
      !client.connected ||
      !scope.current() ||
      (remoteOwner !== undefined &&
        (!remoteOwner || !remoteGitOwnerMatches(storage, checkout, remoteOwner))) ||
      storage.getItem('goddard.one.pending-commit:' + checkout) !== null ||
      storage.getItem('goddard.one.pending-sync:' + checkout) !== null
    )
      return false
    const live = pending()
    return (
      live?.key === stopped.key &&
      (live.kind === 'queued' || (stopped.kind === 'legacy' && live.record === stopped.record))
    )
  }
  if (!current()) throw new Error('The selected landing changed.')
  const finish = beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation is still running.')
  const visit = watchGitCheckout(client, current)
  let identity: string | undefined
  async function recheck() {
    if (!visit.current()) throw new Error('The selected landing changed.')
    if (stopped?.kind === 'queued') await checkLandingQueue(client, stopped.job, cwd)
    const reply = await client.request(
      { type: 'workspace', operation: { type: 'inspectBranchMetadata', cwd, identity_only: true } },
      taskId,
    )
    const branch =
      reply.type === 'workspace' && reply.result.type === 'branchMetadata'
        ? reply.result.snapshot
        : null
    const head =
      conflict?.in_progress === 'rebase'
        ? !branch?.current && branch?.detached_head
        : !branch?.detached_head && branch?.current
    if (!visit.current() || !head || (identity && identity !== head))
      throw new Error('The landing checkout changed.')
    identity = head
  }
  try {
    await recheck()
    await open(landingResolutionPrompt(conflict, locale), visit.current, recheck)
    if (stopped.kind === 'queued') storage.setItem(stopped.key, 'resolved')
    else if (storage.getItem(stopped.key) === stopped.record) storage.removeItem(stopped.key)
  } finally {
    visit.stop()
    finish()
  }
}
