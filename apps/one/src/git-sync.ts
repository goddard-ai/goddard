import type { GitPanelSnapshot, WakuClient } from '@waku/client'

type Target = { branch: string; upstream: string }
type SyncRecord = {
  attempt: string
  stoppedHead?: string
  target: Target
  conflict?: { in_progress: 'merge' | 'rebase'; files: string[] }
}

function decode(raw: string): SyncRecord | null {
  try {
    const row = JSON.parse(raw) as SyncRecord
    if (
      !row.attempt ||
      typeof row.attempt !== 'string' ||
      typeof row.target?.branch !== 'string' ||
      typeof row.target.upstream !== 'string'
    )
      return null
    const conflict = row.conflict
    if (
      conflict &&
      ((conflict.in_progress !== 'rebase' && conflict.in_progress !== 'merge') ||
        !Array.isArray(conflict.files) ||
        !conflict.files.every((file) => typeof file === 'string'))
    )
      return null
    return row
  } catch {
    return null
  }
}

export function syncDetails(raw: string | null) {
  if (raw === null) return null
  const record = decode(raw)
  const conflict = record?.conflict
  // Older records only have display text. Never infer a retry destination from it.
  const legacy = raw.startsWith('Conflict during ') ? raw : null
  return {
    canMerge: conflict?.in_progress === 'rebase' && !!record?.stoppedHead,
    detail: conflict
      ? 'Conflict during ' +
        conflict.in_progress +
        (conflict.files.length ? ': ' + conflict.files.join(', ') : '.')
      : legacy,
  }
}

export function replaceSyncRecord(
  storage: Storage,
  key: string,
  expected: string | null,
  next: string | null,
) {
  if (storage.getItem(key) !== expected)
    throw new Error('The pending sync changed. Check the checkout.')
  if (next === null) storage.removeItem(key)
  else storage.setItem(key, next)
}

type Action =
  { kind: 'sync'; reviewed: GitPanelSnapshot } | { kind: 'abort' | 'merge'; record: string }

export async function runGitSync(
  client: WakuClient,
  cwd: string,
  base: string | null,
  action: Action,
  storage: Storage,
  key: string,
  current: () => boolean,
) {
  let raw = action.kind === 'sync' ? null : action.record
  function requireCurrent() {
    if (!current() || !client.connected || storage.getItem(key) !== raw)
      throw new Error('The selected checkout or pending sync changed.')
  }
  function update(next: string | null) {
    replaceSyncRecord(storage, key, raw, next)
    raw = next
  }
  async function branchIdentity() {
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
    })
    return response.type === 'workspace' && response.result.type === 'branchMetadata'
      ? response.result.snapshot
      : null
  }
  requireCurrent()
  const previous = raw ? decode(raw) : null
  if (
    action.kind === 'merge' &&
    (!previous?.stoppedHead || previous.conflict?.in_progress !== 'rebase')
  )
    throw new Error('Only a stopped rebase can be retried as a merge.')
  if (action.kind !== 'sync') {
    if (previous?.conflict) {
      // A stopped pull --rebase detaches HEAD. A merge conflict stays on its branch.
      const branch = await branchIdentity()
      requireCurrent()
      if (
        !branch ||
        (previous.conflict.in_progress === 'rebase'
          ? !branch.detached_head ||
            branch.current !== null ||
            (previous.stoppedHead && previous.stoppedHead !== branch.detached_head)
          : branch.current !== previous.target.branch)
      )
        throw new Error('The checkout no longer matches the stopped sync.')

      // Once an abort has been dispatched, an interrupted request is not retryable as a rebase conflict.
      update(JSON.stringify({ attempt: crypto.randomUUID(), target: previous.target }))
    }
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'abortSync', cwd },
    })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('The daemon did not confirm that sync was aborted.')
    if (action.kind === 'abort') {
      update(null)
      return 'Sync aborted.'
    }
  }
  requireCurrent()
  const target =
    action.kind === 'sync'
      ? { branch: action.reviewed.branch, upstream: action.reviewed.upstream?.name }
      : previous && previous.target
  const check = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  requireCurrent()
  const snapshot =
    check.type === 'workspace' && check.result.type === 'gitPanel' ? check.result.snapshot : null
  if (
    !target ||
    !target.upstream ||
    !snapshot ||
    snapshot.branch !== target.branch ||
    snapshot.upstream?.name !== target.upstream ||
    (action.kind === 'sync' && snapshot.origin_url !== action.reviewed.origin_url)
  ) {
    if (action.kind === 'merge') update(null)
    throw new Error('The branch or upstream changed. Review the checkout before syncing.')
  }
  const attempt = crypto.randomUUID()
  update(JSON.stringify({ attempt, target }))
  requireCurrent()
  const reply = await client.request({
    type: 'workspace',
    operation: {
      type: 'pullUpstream',
      cwd,
      strategy: action.kind === 'merge' ? 'merge' : 'rebase',
    },
  })
  if (reply.type !== 'workspace' || reply.result.type !== 'pull')
    throw new Error('The daemon did not confirm the sync.')
  const outcome = reply.result.outcome
  if (typeof outcome === 'object' && 'conflict' in outcome) {
    const record = { attempt, target, conflict: outcome.conflict }
    update(JSON.stringify(record))
    if (outcome.conflict.in_progress === 'rebase' && current()) {
      const branch = await branchIdentity().catch(() => null)
      if (branch?.detached_head && current())
        update(JSON.stringify({ ...record, stoppedHead: branch.detached_head }))
    }
    return null
  }
  update(null)
  return 'Sync completed.'
}
