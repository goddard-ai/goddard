const key = 'goddard.one.steer-preview-ids.v1'

/** Keep only task and queue IDs locally; prompt content stays with the daemon. */
export function createSteerPreviewIndex(daemon: string) {
  let all: Record<string, Record<string, string[]>> = {}
  try {
    const parsed: unknown = JSON.parse(globalThis.localStorage?.getItem(key) ?? '{}')
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) all = parsed as typeof all
  } catch {
    // Malformed or unavailable local storage does not prevent queue use.
  }
  const stored = all[daemon]
  const entries = new Map<string, Set<string>>()
  if (stored && typeof stored === 'object' && !Array.isArray(stored)) {
    for (const [taskId, ids] of Object.entries(stored)) {
      if (Array.isArray(ids))
        entries.set(taskId, new Set(ids.filter((id) => typeof id === 'string')))
    }
  }
  function persist() {
    try {
      all[daemon] = Object.fromEntries([...entries].map(([taskId, ids]) => [taskId, [...ids]]))
      globalThis.localStorage?.setItem(key, JSON.stringify(all))
    } catch {
      // The current process still retains the identifiers.
    }
  }
  return {
    ids: (taskId: string) => entries.get(taskId) ?? new Set<string>(),
    add(taskId: string, id: string) {
      const ids = entries.get(taskId) ?? new Set<string>()
      ids.add(id)
      entries.set(taskId, ids)
      persist()
    },
    remove(taskId: string, id: string) {
      const ids = entries.get(taskId)
      if (!ids?.delete(id)) return
      if (!ids.size) entries.delete(taskId)
      persist()
    },
  }
}
