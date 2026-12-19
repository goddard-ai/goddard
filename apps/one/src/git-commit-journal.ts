import type { WakuClient } from '@waku/client'

type CommitIntent = {
  version: 1
  push?: boolean
  message: string
  includeUnstaged: boolean
  headBefore?: string | null
}

/** A missing reference means the history read failed, not an unborn repository. */
export async function readCommitHead(
  client: WakuClient,
  cwd: string,
): Promise<string | null | undefined> {
  const response = await client
    .request({ type: 'workspace', operation: { type: 'listCommits', cwd, skip: 0, limit: 1 } })
    .catch(() => null)
  return response?.type === 'workspace' && response.result.type === 'commits'
    ? (response.result.entries[0]?.sha ?? null)
    : undefined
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
): string {
  if (storage.getItem(key) !== null)
    throw new Error('A commit already needs review. Check the Git history before trying again.')
  const intent: CommitIntent = {
    version: 1,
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
  return true
}

export function parseCommitIntent(raw: string | null | undefined): CommitIntent | null {
  if (!raw || raw === 'pending' || raw.startsWith('pending:')) return null
  try {
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== 'object') return null
    const intent = value as Partial<CommitIntent>
    return intent.version === 1 &&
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
