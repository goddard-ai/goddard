import { WakuConnectionError, type WakuClient } from '@waku/client'
import { createMachine, interpret, state, transition } from 'onyxia/robot'

const machine = createMachine({
  idle: state(transition('start', 'connecting'), transition('stop', 'stopped')),
  connecting: state(
    transition('connected', 'connected'),
    transition('retry', 'waiting'),
    transition('fail', 'failed'),
    transition('stop', 'stopped'),
  ),
  connected: state(transition('retry', 'waiting'), transition('stop', 'stopped')),
  waiting: state(transition('start', 'connecting'), transition('stop', 'stopped')),
  failed: state(transition('stop', 'stopped')),
  stopped: state(),
})

type Status = 'connecting' | 'connected' | 'disconnected' | 'error'
type Options = {
  onStatus: (status: Status, error: string | null) => void
  onConnected: () => void
  onDisconnected: () => void
  retryDelay?: (attempt: number) => number
}

/** Owns one client and reconnects it in place so its replay cursors survive. */
export function createDaemonConnection(client: WakuClient, options: Options) {
  const service = interpret(machine, () => {})
  let stopped = false
  let established = false
  let everConnected = false
  let attempts = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  const unsubscribe = client.subscribeConnectionState((status) => {
    if (stopped || status !== 'disconnected' || !established) return
    established = false
    options.onDisconnected()
    schedule('The daemon connection was closed.')
  })

  function schedule(message: string) {
    if (stopped) return
    if (attempts >= 5 && !everConnected) {
      service.send('fail')
      options.onStatus('error', message)
      return
    }
    service.send('retry')
    const slow = attempts >= 5
    options.onStatus(slow ? 'error' : 'disconnected', message)
    const delay = slow
      ? 30_000
      : (options.retryDelay ?? ((attempt) => Math.min(500 * 2 ** attempt, 8000)))(attempts)
    attempts = Math.min(attempts + 1, 5)
    timer = setTimeout(() => {
      timer = undefined
      void connect()
    }, delay)
  }

  async function connect() {
    if (stopped) return
    service.send('start')
    options.onStatus('connecting', null)
    try {
      await client.connect()
      if (stopped) return
      if (!client.connected) {
        schedule('The daemon connection was closed.')
        return
      }
      // Register an empty interest set before loading the workspace. This
      // filters transcript detail at the daemon for the current RPC-only
      // shell; live views will explicitly opt their selected task back in.
      if (client.taskViewsAvailable) {
        const response = await client.request(
          { type: 'setTaskView', detail: false, generation: 1, payloads: { kind: 'compact' } },
          undefined,
          undefined,
          { timeoutMs: 5000 },
        )
        if (stopped) return
        if (!client.connected) {
          schedule('The daemon connection was closed.')
          return
        }
        if (response.type !== 'ack') throw new Error('The daemon rejected task view setup.')
      }
      established = true
      everConnected = true
      attempts = 0
      service.send('connected')
      options.onStatus('connected', null)
      options.onConnected()
    } catch (cause) {
      if (stopped) return
      const message = cause instanceof Error ? cause.message : 'Could not connect to the daemon.'
      if (cause instanceof WakuConnectionError ? cause.retryable : !client.connected)
        schedule(message)
      else {
        client.disconnect()
        service.send('fail')
        options.onStatus('error', message)
      }
    }
  }

  return {
    start: () => {
      if (service.machine.state.name === 'idle') void connect()
    },
    stop: () => {
      if (stopped) return
      stopped = true
      if (timer !== undefined) clearTimeout(timer)
      unsubscribe()
      service.send('stop')
      client.disconnect()
    },
  }
}
