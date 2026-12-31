import type { WakuClient } from '@waku/client'

const closePrefix = (scope: string) => `goddard.one.terminal-close.v1:${encodeURIComponent(scope)}:`

export function savedTerminalClose(storage: Storage, scope: string, id: string) {
  return storage.getItem(closePrefix(scope) + id) === '1'
}

/** Retries explicit terminal closes after a connection returns. */
export function createTerminalCloseQueue() {
  const pending = new Set<string>()
  const restoredCloses = new Set<string>()
  const held = new Set<string>()
  const inFlight = new Set<string>()
  let client: WakuClient | null = null
  let storage: Storage | null = null
  let prefix = ''
  let restored = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let disposed = false

  function flush() {
    if (disposed || !client || !client.connected) return
    const current = client
    for (const id of pending) {
      if (inFlight.has(id) || held.has(id)) continue
      inFlight.add(id)
      void current
        .request({ type: 'closeTerminal' }, id, id, { timeoutMs: 5000 })
        .then((response) => {
          if (response.type !== 'ack')
            throw new Error('The daemon did not confirm terminal closure.')
          confirm(id)
        })
        .catch(() => {})
        .finally(() => {
          inFlight.delete(id)
          if (disposed || !pending.has(id)) return
          if (client !== current) flush()
          else if (client?.connected && timer === undefined)
            timer = setTimeout(() => {
              timer = undefined
              flush()
            }, 5000)
        })
    }
  }

  function confirm(id: string) {
    if (storage && prefix) storage.removeItem(prefix + id)
    pending.delete(id)
    held.delete(id)
  }

  return {
    isPending: (id: string) => pending.has(id) || restoredCloses.has(id),
    isDurable: () => storage !== null && prefix !== '',
    restore(source: Storage | null, scope: string) {
      if (disposed || restored) return
      restored = true
      storage = source
      prefix = closePrefix(scope)
      if (!storage) return
      try {
        for (let index = 0; index < storage.length; index++) {
          const key = storage.key(index)
          if (!key?.startsWith(prefix)) continue
          const id = key.slice(prefix.length)
          if (
            /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id) &&
            storage.getItem(key) === '1'
          )
            pending.add(id)
        }
      } catch {
        storage = null
      }
      // Acknowledgements may arrive before the task catalog and layout.
      for (const id of pending) restoredCloses.add(id)
      flush()
    },
    stage(id: string): boolean {
      if (disposed) return false
      pending.add(id)
      held.add(id)
      if (!storage || !prefix) return false
      try {
        storage.setItem(prefix + id, '1')
        return true
      } catch {
        return false
      }
    },
    release(id: string) {
      held.delete(id)
      flush()
    },
    confirm(id: string) {
      try {
        confirm(id)
      } catch {
        held.delete(id)
        flush()
      }
    },
    setClient(next: WakuClient | null) {
      client = next
      flush()
    },
    dispose() {
      disposed = true
      client = null
      if (timer !== undefined) clearTimeout(timer)
    },
  }
}
