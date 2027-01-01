import type { AgentSession, WakuClient } from '@waku/client'
import { pendingGitOperation } from './git-operation'

type CommitIntent = {
  version: 1
  taskId?: string
  branchBefore?: string
  stagedRevisionBefore?: string
  workingRevisionBefore?: string
  push?: boolean
  message: string
  includeUnstaged: boolean
  headBefore?: string | null
}

export function commitBranchWarning(intent: CommitIntent | null, branch: string | undefined) {
  if (intent?.branchBefore && branch && intent.branchBefore !== branch)
    return `The commit was attempted on ${intent.branchBefore}. You are now on ${branch}. Check the original branch before continuing.`
}

// A receipt describes the attempted commit. Its subject is only a draft
// for the same non-private task while the reviewed branch, parent and index are unchanged.
export function recoverCommitDraft(
  intent: CommitIntent | null,
  task: Pick<AgentSession, 'id' | 'incognito'> | null,
  head: string | null | undefined,
  branch?: string,
  stagedRevision?: string,
) {
  if (!task || task.incognito || !intent?.taskId || intent.taskId !== task.id)
    return { message: '', include: true }
  // Older receipts and daemons can lack these guards. Never downgrade a
  // recorded revision to a parent-only check when reconnecting.
  if (
    (intent.branchBefore !== undefined && intent.branchBefore !== branch) ||
    (intent.stagedRevisionBefore !== undefined && intent.stagedRevisionBefore !== stagedRevision)
  )
    return { message: '', include: false }
  return {
    message: head !== undefined && intent.headBefore === head ? intent.message : '',
    include: intent.includeUnstaged,
  }
}

// Keep the receipt's branch and parent guards on a restored draft. Once
// rejected at confirmation, it must not reappear after a later checkout.
export function confirmedPanelDraft(
  previous: string | CommitIntent | null,
  intent: CommitIntent | null,
  task: Pick<AgentSession, 'id' | 'incognito'> | null,
  head: string | null | undefined,
  branch: string | undefined,
  stagedRevision?: string,
) {
  if (typeof previous === 'string') return previous
  return recoverCommitDraft(intent, task, head, branch, stagedRevision).message ? intent : null
}

/** An empty history is distinct from an unavailable history. */
export async function readCommitTip(client: WakuClient, cwd: string) {
  const response = await client
    .request({ type: 'workspace', operation: { type: 'listCommits', cwd, skip: 0, limit: 1 } })
    .catch(() => null)
  return response?.type === 'workspace' && response.result.type === 'commits'
    ? (response.result.entries[0] ?? null)
    : undefined
}

export async function readCommitHead(client: WakuClient, cwd: string) {
  const tip = await readCommitTip(client, cwd)
  return tip == null ? tip : tip.sha
}

/** Save enough to recover the user's message without ever retrying a commit automatically. */
export function saveCommitIntent(
  storage: Storage,
  key: string,
  message: string,
  includeUnstaged: boolean,
  incognito: boolean,
  headBefore?: string | null,
  push = false,
  taskId?: string,
  branchBefore?: string,
  stagedRevisionBefore?: string,
  workingRevisionBefore?: string,
): string {
  if (storage.getItem(key) !== null)
    throw new Error('A commit already needs review. Check the Git history before trying again.')
  const intent: CommitIntent = {
    version: 1,
    ...(taskId ? { taskId } : {}),
    branchBefore,
    stagedRevisionBefore,
    workingRevisionBefore,
    message,
    includeUnstaged,
    headBefore,
    ...(push ? { push } : {}),
  }
  // Identical messages and private commits still represent distinct attempts.
  const attempt = crypto.randomUUID()
  const raw = incognito ? 'pending:' + attempt : JSON.stringify({ ...intent, attempt })
  storage.setItem(key, raw)
  if (storage.getItem(key) !== raw) throw new Error('The pending commit changed.')
  return raw
}

export function clearCommitIntent(storage: Storage, key: string, expected: string): boolean {
  const actual = storage.getItem(key)
  if (actual === null) return true
  if (actual !== expected) return false
  storage.removeItem(key)
  return storage.getItem(key) === null
}

// Only null confirms there is no record. Storage errors keep mutations blocked.
export function readPendingCommit(key: string, storage?: Storage): string | null | undefined {
  try {
    return (storage ?? localStorage).getItem(key)
  } catch {
    return undefined
  }
}

/** A manual acknowledgement must never race an in-flight commit or clear its successor. */
export function acknowledgeCommit(
  checkout: string,
  expected: string | undefined,
  current: () => boolean,
  storage?: Storage,
): { receipt: string | null | undefined; error: string | null } {
  if (!current())
    return { receipt: expected, error: 'The selected checkout changed. Reopen Git to review it.' }
  if (pendingGitOperation(checkout))
    return { receipt: expected, error: 'Wait for the current Git operation to finish.' }
  const key = 'goddard.one.pending-commit:' + checkout
  const receipt = readPendingCommit(key, storage)
  if (receipt === undefined)
    return { receipt, error: 'Could not read commit state. Check local storage and try again.' }
  if (receipt === null) return { receipt, error: null }
  if (receipt !== expected)
    return { receipt, error: 'Commit state changed. Check the latest history before continuing.' }
  try {
    if (clearCommitIntent(storage ?? localStorage, key, receipt))
      return { receipt: null, error: null }
    return {
      receipt: readPendingCommit(key, storage),
      error: 'Could not confirm the commit record was cleared. Check the latest history.',
    }
  } catch {
    return { receipt, error: 'Could not update commit state.' }
  }
}

export function parseCommitIntent(
  raw: string | null | undefined,
  taskId?: string,
): CommitIntent | null {
  if (!raw || raw === 'pending' || raw.startsWith('pending:')) return null
  try {
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== 'object') return null
    const intent = value as Partial<CommitIntent>
    return intent.version === 1 &&
      intent.taskId === taskId &&
      (taskId === undefined || (typeof taskId === 'string' && taskId.length > 0)) &&
      (intent.branchBefore === undefined ||
        (typeof intent.branchBefore === 'string' && intent.branchBefore.length > 0)) &&
      (intent.stagedRevisionBefore === undefined ||
        (typeof intent.stagedRevisionBefore === 'string' && intent.stagedRevisionBefore.length > 0)) &&
      (intent.workingRevisionBefore === undefined ||
        (intent.includeUnstaged && typeof intent.workingRevisionBefore === 'string' &&
          /^(clean|[a-f0-9]{64})$/.test(intent.workingRevisionBefore))) &&
      (intent.push === undefined || typeof intent.push === 'boolean') &&
      typeof intent.message === 'string' &&
      typeof intent.includeUnstaged === 'boolean' &&
      (intent.headBefore === undefined ||
        intent.headBefore === null ||
        typeof intent.headBefore === 'string')
      ? (intent as CommitIntent)
      : null
  } catch {
    return null
  }
}
