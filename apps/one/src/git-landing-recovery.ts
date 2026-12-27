import { gitRoot } from './git-file-content'
import { landingAcknowledgementKey } from './landing-receipt'
import type { LandingJob, LandingView, LandOutcome, WakuClient } from '@waku/client'

type Conflict = Extract<LandOutcome, { conflict: unknown }>['conflict']

export function landingResolutionPrompt({ base, in_progress }: Conflict) {
  const branch = '`' + base + '`'
  const resolution = in_progress === 'rebase'
    ? 'The rebase of this worktree onto ' + branch + ' stopped on conflicts. Resolve the conflicts in the working tree and run `git rebase --continue` until the rebase completes.'
    : 'The merge of ' + branch + ' into this worktree stopped on conflicts. Resolve the conflicts in the working tree and complete the merge.'
  return resolution + ' Then land the result by fast-forwarding ' + branch +
    ' to this HEAD: use `git worktree list` to find where ' + branch +
    ' is checked out and run `git -C <path> merge --ff-only HEAD` there — or `git branch -f ' +
    base + ' HEAD` when it is not checked out anywhere. Do not switch branches in that other checkout.'
}

// The daemon queues the canonical Git root, while a saved worktree can use
// a symlink. Cache only for presentation. Recheck the root before acting.
const verified = new WeakMap<WakuClient, Map<string, string>>()

export function landingCheckout(client: WakuClient, cwd: string, job: LandingJob) {
  return job.cwd === cwd || verified.get(client)?.get(cwd) === job.cwd
}

export async function verifyLandingCheckout(client: WakuClient, cwd: string, job: LandingJob) {
  if (job.cwd === cwd) return true
  const root = await gitRoot(client, cwd)
  let roots = verified.get(client)
  if (!roots) verified.set(client, (roots = new Map()))
  roots.set(cwd, root)
  return root === job.cwd
}

export function ownsLandingConflict(job: LandingJob | null, taskId: string, cwd: string, client?: WakuClient) {
  return (
    job?.kind === 'land' &&
    job.state === 'finished' &&
    (job.cwd === cwd || (!!client && landingCheckout(client, cwd, job))) &&
    job.taskId === taskId &&
    job.result?.type === 'land' &&
    'conflict' in job.result.outcome
  )
}

export function pendingLandingConflict(
  storage: Pick<Storage, 'getItem'>,
  view: LandingView | undefined,
  daemon: string,
  cwd: string,
  taskId: string,
  remoteScope?: string,
  client?: WakuClient,
) {
  const legacyKey = 'goddard.one.legacy-landing:' + JSON.stringify([daemon, cwd])
  const record = storage.getItem(legacyKey)
  if (record !== null)
    return legacyConflict(record, taskId) ? { kind: 'legacy' as const, key: legacyKey, record } : null
  const job = view?.job
  if (view?.phase !== 'known' || !job || !ownsLandingConflict(job, taskId, cwd, client)) return null
  const key = landingAcknowledgementKey(daemon, cwd, job.id, remoteScope)
  return storage.getItem(key) === 'resolved' ? null : { kind: 'queued' as const, key, job }
}

export async function checkLandingQueue(client: WakuClient, job: LandingJob, cwd = job.cwd) {
  if (!await verifyLandingCheckout(client, cwd, job))
    throw new Error('The landing checkout changed.')
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'landingQueue', cwd: job.cwd },
  })
  const queue =
    response.type === 'workspace' && response.result.type === 'landingQueue'
      ? response.result.snapshot
      : null
  if (
    !queue ||
    queue.queueId !== job.queueId ||
    !queue.jobs.some((item) =>
      item.id === job.id && item.state === 'finished' && item.taskId === job.taskId &&
      item.cwd === job.cwd && item.kind === job.kind && item.sequence === job.sequence,
    ) ||
    queue.jobs.some(
      (item) =>
        item.sequence > job.sequence && (item.taskId === job.taskId || item.cwd === job.cwd),
    )
  )
    throw new Error('The landing queue changed. Check the current job before continuing.')
}

// Old display-only notices can still be resolved manually, but cannot identify a retry.
export function legacyConflict(raw: string | null, taskId: string): Conflict | null {
  if (!raw?.startsWith('{')) return null
  try {
    const value = JSON.parse(raw)
    const conflict = value?.conflict
    if (
      value?.taskId === taskId &&
      typeof conflict?.base === 'string' &&
      conflict.base &&
      ['merge', 'rebase'].includes(conflict.in_progress) &&
      Array.isArray(conflict.files) &&
      conflict.files.every((file: unknown) => typeof file === 'string')
    )
      return conflict
  } catch {}
  return null
}

export async function mergeLandingInstead(
  client: WakuClient,
  taskId: string,
  cwd: string,
  conflict: Conflict,
  current: () => boolean,
  aborted: () => void,
  submit: (base: string) => Promise<LandOutcome>,
) {
  function check() {
    if (!current() || !client.connected)
      throw new Error('The selected landing changed. Check the checkout.')
  }
  check()
  if (conflict.in_progress !== 'rebase' || !conflict.base)
    throw new Error('Only a stopped rebase can be retried as a merge.')
  const identity = await client.request(
    { type: 'workspace', operation: { type: 'inspectBranchMetadata', cwd, identity_only: true } },
    taskId,
  )
  check()
  const branch =
    identity.type === 'workspace' && identity.result.type === 'branchMetadata'
      ? identity.result.snapshot
      : null
  if (!branch?.detached_head || branch.current !== null)
    throw new Error('The checkout no longer has a stopped rebase.')
  const response = await client.request(
    { type: 'workspace', operation: { type: 'abortSync', cwd } },
    taskId,
  )
  if (response.type !== 'workspace' || response.result.type !== 'ack')
    throw new Error('Could not confirm that the landing was aborted.')
  check()
  aborted()
  const status = await client.request(
    { type: 'workspace', operation: { type: 'inspectGitPanel', cwd, base: conflict.base } },
    taskId,
  )
  check()
  if (
    status.type !== 'workspace' ||
    status.result.type !== 'gitPanel' ||
    status.result.snapshot?.land_target?.branch !== conflict.base
  )
    throw new Error('The landing target changed. Review the checkout before landing again.')
  return submit(conflict.base)
}
