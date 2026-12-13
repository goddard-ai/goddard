import { PROTOCOL_VERSION } from '@waku/client'
import { createMachine, interpret, state, transition } from 'onyxia/robot'

export type ManagedDaemonSettings = {
  token: string
  allowedOrigins: string[]
  exposure?: { port: number; allowedOrigins: string[]; token: string } | null
}
type OwnedChild = { pid: number; isAlive(): boolean; terminate(): Promise<void> }
export type ManagedDaemonHost = {
  /** Read or create the existing desktop daemon settings, including its stable token. */
  loadSettings(): Promise<ManagedDaemonSettings>
  /** Launch the bundled executable with a private environment and streamed stdout. */
  spawn(options: {
    token: string
    allowedOrigins: string[]
    onStdout: (chunk: string) => void
    onExit: () => void
  }): Promise<OwnedChild>
}
type Endpoint = { address: string; token: string; exposure?: ManagedDaemonSettings['exposure'] }
class StartupFailure extends Error {}
/** A host error whose message contains no child output or credential data. */
export class ManagedDaemonHostError extends Error {}

const machine = createMachine({
  idle: state(transition('start', 'starting'), transition('stop', 'stopped')),
  starting: state(
    transition('ready', 'ready'),
    transition('fail', 'failed'),
    transition('stop', 'stopped'),
  ),
  ready: state(transition('fail', 'failed'), transition('stop', 'stopped')),
  failed: state(transition('start', 'starting'), transition('stop', 'stopped')),
  stopped: state(),
})

/** Own one managed child. Reconnects reuse its endpoint while it remains alive. */
export function createManagedDaemon(
  host: ManagedDaemonHost,
  timeoutMs = 15_000,
  onUnexpectedExit?: () => void,
) {
  const service = interpret(machine, () => {})
  let child: OwnedChild | undefined
  let endpoint: Endpoint | undefined
  let starting: Promise<Endpoint> | undefined
  let generation = 0
  let stopped = false
  let cancelStartup: (() => void) | undefined
  let terminating: Promise<void> | undefined
  let spawnPending = false

  function terminateOwned(active: OwnedChild): Promise<void> {
    if (terminating) return terminating
    const operation = Promise.resolve().then(async () => {
      try {
        await active.terminate()
        if (active.isAlive()) throw new Error('The daemon is still running.')
        if (child === active) child = undefined
      } finally {
        terminating = undefined
      }
    })
    terminating = operation
    return operation
  }

  function start(): Promise<Endpoint> {
    if (stopped) return Promise.reject(new StartupFailure('The daemon supervisor is stopped.'))
    if (child?.isAlive() && endpoint) return Promise.resolve(endpoint)
    if (starting) return starting
    if (spawnPending || terminating || child?.isAlive())
      return Promise.reject(new StartupFailure('The previous daemon has not stopped.'))
    child = undefined
    endpoint = undefined
    if (service.machine.state.name === 'ready') service.send('fail')
    service.send('start')
    const request = ++generation
    let line = ''
    let timer: ReturnType<typeof setTimeout> | undefined
    let rejectReady: (error: Error) => void = () => {}
    let rejectAbort: (error: Error) => void = () => {}
    let resolveReady: (ready: { address: string; pid: number }) => void = () => {}
    let readySettled = false
    const ready = new Promise<{ address: string; pid: number }>((resolve, reject) => {
      resolveReady = resolve
      rejectReady = reject
    })
    const abort = new Promise<never>((_, reject) => {
      rejectAbort = reject
    })
    void ready.catch(() => {})
    void abort.catch(() => {})
    function fail(error: Error) {
      if (!readySettled) {
        readySettled = true
        rejectReady(error)
      }
      rejectAbort(error)
    }
    cancelStartup = () => fail(new StartupFailure('The daemon startup was cancelled.'))
    function bounded<T>(work: Promise<T>): Promise<T> {
      return Promise.race([work, abort])
    }
    function stdout(chunk: string) {
      if (readySettled || generation !== request) return
      line += chunk
      if (line.length > 16384)
        return fail(new StartupFailure('The daemon sent an invalid readiness response.'))
      const newline = line.indexOf('\n')
      if (newline < 0) return
      try {
        const value = JSON.parse(line.slice(0, newline)) as {
          address?: unknown
          pid?: unknown
          protocolVersion?: unknown
        }
        if (value.protocolVersion !== PROTOCOL_VERSION)
          throw new StartupFailure('The daemon protocol version does not match the app.')
        if (
          typeof value.address !== 'string' ||
          typeof value.pid !== 'number' ||
          !Number.isInteger(value.pid) ||
          value.pid <= 0
        )
          throw new StartupFailure('The daemon sent an invalid readiness response.')
        const url = new URL(`ws://${value.address}`)
        if (
          !['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) ||
          !url.port ||
          Number(url.port) === 0 ||
          url.pathname !== '/' ||
          url.search ||
          url.hash ||
          url.username ||
          url.password
        )
          throw new StartupFailure('The daemon did not bind to a local address.')
        readySettled = true
        resolveReady({ address: value.address, pid: value.pid })
      } catch (cause) {
        fail(
          cause instanceof StartupFailure
            ? cause
            : new StartupFailure('The daemon sent an invalid readiness response.'),
        )
      }
    }
    let operation!: Promise<Endpoint>
    operation = (async () => {
      timer = setTimeout(
        () => fail(new StartupFailure('Timed out waiting for the daemon to start.')),
        timeoutMs,
      )
      try {
        const settings = await bounded(host.loadSettings())
        if (generation !== request || stopped)
          throw new StartupFailure('The daemon startup was cancelled.')
        if (!settings.token.trim())
          throw new StartupFailure('The daemon authentication setting is missing.')
        let abandoned = false
        spawnPending = true
        const spawning = Promise.resolve().then(() =>
          host.spawn({
            token: settings.token,
            allowedOrigins: settings.allowedOrigins,
            onStdout: stdout,
            onExit: () => {
              if (generation !== request) return
              const wasReady = endpoint !== undefined
              fail(new StartupFailure('The daemon exited before it was ready.'))
              endpoint = undefined
              service.send('fail')
              if (wasReady && !stopped) onUnexpectedExit?.()
            },
          }),
        )
        void spawning
          .then((late) => {
            spawnPending = false
            if (abandoned) {
              child = late
              void terminateOwned(late).catch(() => {})
            }
          })
          .catch(() => {
            spawnPending = false
          })
        let spawned: OwnedChild
        try {
          spawned = await bounded(spawning)
        } catch (cause) {
          abandoned = true
          throw cause
        }
        if (generation !== request || stopped) {
          child = spawned
          await terminateOwned(spawned)
          throw new StartupFailure('The daemon startup was cancelled.')
        }
        child = spawned
        const value = await bounded(ready)
        if (value.pid !== spawned.pid || !spawned.isAlive())
          throw new StartupFailure('The daemon exited before it was ready.')
        endpoint = { address: value.address, token: settings.token, exposure: settings.exposure }
        service.send('ready')
        return endpoint
      } catch (cause) {
        if (child) {
          const failed = child
          await terminateOwned(failed).catch(() => {})
        }
        endpoint = undefined
        if (!stopped) service.send('fail')
        throw cause instanceof StartupFailure || cause instanceof ManagedDaemonHostError
          ? cause
          : new StartupFailure('Could not start the daemon.')
      } finally {
        if (timer !== undefined) clearTimeout(timer)
        if (generation === request) cancelStartup = undefined
        if (starting === operation) starting = undefined
      }
    })()
    starting = operation
    return operation
  }

  async function stop() {
    if (!stopped) {
      stopped = true
      cancelStartup?.()
      cancelStartup = undefined
      generation++
      endpoint = undefined
      service.send('stop')
    }
    const active = child
    if (active) {
      try {
        await terminateOwned(active)
      } catch {
        throw new StartupFailure('Could not stop the daemon.')
      }
    }
  }

  return {
    start,
    stop,
    get status() {
      return service.machine.state.name
    },
  }
}
