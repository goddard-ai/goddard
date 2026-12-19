// Both v1 indexes share one storage key across all connected daemons.
// Merge against the latest value on every write, including removals.
function readIndex(storage: Storage, key: string): Record<string, unknown> {
  const value: unknown = JSON.parse(storage.getItem(key) ?? '{}')
  if (!value || typeof value !== 'object' || Array.isArray(value))
    throw new Error('Invalid steering index.')
  return value as Record<string, unknown>
}

export function loadSteerIds(key: string, daemon: string) {
  const entries = new Map<string, Set<string>>()
  try {
    const stored = readIndex(globalThis.localStorage, key)[daemon]
    if (stored && typeof stored === 'object' && !Array.isArray(stored)) {
      for (const [task, ids] of Object.entries(stored))
        if (Array.isArray(ids))
          entries.set(task, new Set(ids.filter((id) => typeof id === 'string')))
    }
  } catch {
    // Preview IDs can still be held in memory. Dispatch requires a successful write.
  }
  return entries
}

export function saveSteerIds(key: string, daemon: string, entries: Map<string, Set<string>>) {
  try {
    const storage = globalThis.localStorage
    const all = readIndex(storage, key)
    const tasks = Object.fromEntries([...entries].map(([task, ids]) => [task, [...ids]]))
    storage.setItem(key, JSON.stringify({ ...all, [daemon]: tasks }))
    return true
  } catch {
    return false
  }
}
