import type { WakuClient } from '@waku/client'

/** Retries explicit terminal closes after a connection returns. */
export function createTerminalCloseQueue() {
  const pending = new Set<string>()
  const inFlight = new Set<string>()
  let client: WakuClient | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  let disposed = false

  function flush() {
    if (disposed || !client || !client.connected) return
    const current = client
    for (const id of pending) {
      if (inFlight.has(id)) continue
      inFlight.add(id)
      void current
        .request({ type: 'closeTerminal' }, id, id, { timeoutMs: 5000 })
        .then((response) => {
          if (response.type !== 'ack')
            throw new Error('The daemon did not confirm terminal closure.')
          pending.delete(id)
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

  return {
    enqueue(id: string) {
      if (!disposed) {
        pending.add(id)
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
