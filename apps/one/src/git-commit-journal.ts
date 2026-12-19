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
): void {
  const intent: CommitIntent = {
    version: 1,
    message,
    includeUnstaged,
    headBefore,
    ...(push ? { push } : {}),
  }
  storage.setItem(key, incognito ? 'pending' : JSON.stringify(intent))
}

export function readCommitIntent(storage: Storage, key: string): CommitIntent | null {
  const raw = storage.getItem(key)
  if (!raw || raw === 'pending') return null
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
