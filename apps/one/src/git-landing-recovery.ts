import type { LandingJob, LandOutcome, WakuClient } from '@waku/client'

type Conflict = Extract<LandOutcome, { conflict: unknown }>['conflict']

export function ownsLandingConflict(job: LandingJob | null, taskId: string, cwd: string) {
  return (
    job?.kind === 'land' &&
    job.state === 'finished' &&
    job.cwd === cwd &&
    job.taskId === taskId &&
    job.result?.type === 'land' &&
    'conflict' in job.result.outcome
  )
}

export async function checkLandingQueue(client: WakuClient, job: LandingJob) {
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
    !queue.jobs.some((item) => item.id === job.id && item.state === 'finished') ||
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
