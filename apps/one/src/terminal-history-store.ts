const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i
/** Standalone shells may persist; task shells require a known non-private owner. */
export function terminalHistoryAllowed(
  owner: string | undefined,
  sessions: readonly { id: string; incognito?: boolean | null }[],
) {
  if (!owner) return true
  const matching = sessions.filter((task) => task.id === owner)
  return matching.length > 0 && matching.every((task) => !task.incognito)
}

export function historyNamespace(storage: Storage, scope: string) {
  const key = 'goddard.one.terminal-history.v1:' + encodeURIComponent(scope)
  const saved = storage.getItem(key)
  if (saved && uuid.test(saved)) return saved
  const id = crypto.randomUUID()
  storage.setItem(key, id)
  return id
}
export function historyPath(root: string, namespace: string, id: string) {
  if (!uuid.test(namespace) || !uuid.test(id)) throw new Error('Invalid terminal history identity.')
  const directory = root + '/one-terminal-scrollback/' + namespace
  return { directory, path: directory + '/' + id + '.txt' }
}

export function scheduleHistory(
  options: {
    enabled: () => boolean
    read: () => Promise<unknown>
    save: (text: string) => void
    failed: () => void
  },
  interval = 2000,
) {
  let timer: ReturnType<typeof setTimeout> | undefined
  let disposed = false
  let busy = false
  let dirty = false
  let last: string | undefined
  function changed() {
    if (disposed) return
    dirty = true
    if (timer !== undefined || busy) return
    timer = setTimeout(async () => {
      timer = undefined
      if (disposed || !options.enabled()) return
      busy = true
      dirty = false
      try {
        const text = await options.read()
        if (!disposed && options.enabled() && typeof text === 'string' && text !== last) {
          options.save(text)
          last = text
        }
      } catch {
        if (!disposed && options.enabled()) {
          options.failed()
          dirty = true
        }
      } finally {
        busy = false
        if (dirty) changed()
      }
    }, interval)
  }
  return {
    changed,
    dispose() {
      disposed = true
      clearTimeout(timer)
    },
  }
}
