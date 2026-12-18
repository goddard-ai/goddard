type CommitIntent = { version: 1; message: string; includeUnstaged: boolean }

/** Save enough to recover the user's message without ever retrying a commit automatically. */
export function saveCommitIntent(
  storage: Storage,
  key: string,
  message: string,
  includeUnstaged: boolean,
  incognito: boolean,
): void {
  const intent: CommitIntent = { version: 1, message, includeUnstaged }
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
      typeof intent.message === 'string' &&
      typeof intent.includeUnstaged === 'boolean'
      ? (intent as CommitIntent)
      : null
  } catch {
    return null
  }
}
