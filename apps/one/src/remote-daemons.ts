import { WakuClient, type ResponsePayload } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import type { RemoteHost } from './remote-hosts'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
type Link = {
  client: WakuClient
  close(): void | Promise<void>
  load(): Promise<Catalog>
  subscribe(change: () => void, disconnected: () => void): () => void
}
export type RemoteLinkFactory = (
  host: RemoteHost,
  interactive: boolean,
  signal: AbortSignal,
) => Promise<Link>
type View = {
  name: string
  phase: 'offline' | 'connecting' | 'connected' | 'error'
  catalog: Catalog | null
  error: string | null
}
type Entry = {
  host: RemoteHost
  generation: number
  link?: Link
  unsubscribe?: () => void
  connecting?: Promise<void>
  abort?: AbortController
  refreshing: boolean
  pending: boolean
}
/** A transport may still own resources; do not start a replacement on its identity. */
export class RemoteTransportCleanupError extends Error {}
class RetiredLinkCleanupError extends RemoteTransportCleanupError {}

/** Open a direct daemon without owning or stopping its process. SSH is supplied by the platform adapter. */
export const openDirectRemote: RemoteLinkFactory = async (host, _interactive, signal) => {
  if (host.transport.kind !== 'direct') throw new Error('SSH transport is unavailable.')
  const client = new WakuClient({
    address: host.transport.address,
    token: host.transport.token,
    bufferUnsubscribedRuntimeEvents: false,
  })
  const abort = () => client.disconnect()
  if (signal.aborted) throw new Error('Remote connection cancelled.')
  signal.addEventListener('abort', abort, { once: true })
  try {
    await client.connect()
    if (!client.connected) throw new Error('Connection closed.')
    if (client.taskViewsAvailable) {
      const response = await client.request(
        { type: 'setTaskView', detail: false, generation: 1, payloads: { kind: 'compact' } },
        undefined,
        undefined,
        { timeoutMs: 5000 },
      )
      if (response.type !== 'ack') throw new Error('Task view setup failed.')
    }
    if (signal.aborted || !client.connected) throw new Error('Connection closed.')
    return {
      client,
      close: () => client.disconnect(),
      async load() {
        const response = await client.request({ type: 'loadTaskState' })
        if (response.type !== 'taskState') throw new Error('Workspace response was invalid.')
        return response
      },
      subscribe(change, disconnected) {
        const a = client.subscribeTaskState(change)
        const b = client.subscribeConnectionState((state) => {
          if (state === 'disconnected') disconnected()
        })
        return () => {
          a()
          b()
        }
      },
    }
  } catch {
    client.disconnect()
    throw new Error('Could not connect to the remote daemon.')
  } finally {
    signal.removeEventListener('abort', abort)
  }
}

/** Own independent remote clients and their last confirmed catalog by stable host ID. */
export function createRemoteDaemons(open: RemoteLinkFactory = openDirectRemote) {
  const state$ = proxy<{ hosts: Record<string, View> }>({ hosts: {} })
  const entries = new Map<string, Entry>()
  const barriers = new Map<string, Promise<void>>()
  let stopped = false

  function retire(entry: Entry): Promise<void> {
    const pending = entry.connecting
    const link = entry.link
    entry.generation++
    entry.abort?.abort()
    entry.abort = undefined
    entry.unsubscribe?.()
    entry.unsubscribe = undefined
    entry.link = undefined
    entry.connecting = undefined
    entry.pending = false
    entry.refreshing = false
    return Promise.all([Promise.resolve().then(() => link?.close()), pending]).then(() => {})
  }

  function fence(id: string, entry: Entry) {
    const previous = barriers.get(id)
    const cleanup = retire(entry)
    const barrier = Promise.all([previous, cleanup]).then(() => {})
    barriers.set(id, barrier)
    void barrier.catch(() => {})
  }

  function setHosts(hosts: readonly RemoteHost[]) {
    if (stopped) return
    const ids = new Set(hosts.map((host) => host.id))
    for (const [id, entry] of entries)
      if (!ids.has(id)) {
        fence(id, entry)
        entries.delete(id)
        delete state$.hosts[id]
      }
    for (const host of hosts) {
      const saved = { ...host, transport: { ...host.transport } } as RemoteHost
      const existing = entries.get(host.id)
      if (existing && JSON.stringify(existing.host.transport) === JSON.stringify(host.transport)) {
        existing.host = saved
        state$.hosts[host.id]!.name = host.name
      } else {
        if (existing) fence(host.id, existing)
        entries.set(host.id, {
          host: saved,
          generation: (existing?.generation ?? 0) + 1,
          refreshing: false,
          pending: false,
        })
        state$.hosts[host.id] = { name: host.name, phase: 'offline', catalog: null, error: null }
      }
    }
  }

  async function refresh(id: string, entry: Entry, generation: number) {
    if (entry.refreshing) {
      entry.pending = true
      return
    }
    entry.refreshing = true
    try {
      do {
        entry.pending = false
        const catalog = await entry.link!.load()
        if (stopped || entries.get(id) !== entry || entry.generation !== generation || !entry.link)
          return
        state$.hosts[id]!.catalog = catalog
        state$.hosts[id]!.phase = 'connected'
        state$.hosts[id]!.error = null
      } while (entry.pending)
    } catch {
      if (!stopped && entries.get(id) === entry && entry.generation === generation) {
        state$.hosts[id]!.phase = 'error'
        state$.hosts[id]!.error = 'Could not load the remote workspace.'
      }
    } finally {
      if (entries.get(id) === entry && entry.generation === generation) entry.refreshing = false
    }
  }

  function connect(id: string, interactive = false): Promise<void> {
    const entry = entries.get(id)
    if (stopped || !entry) return Promise.reject(new Error('The remote host is unavailable.'))
    if (entry.link) return refresh(id, entry, entry.generation)
    if (entry.connecting) return entry.connecting
    const generation = ++entry.generation
    const abort = new AbortController()
    entry.abort = abort
    state$.hosts[id]!.phase = 'connecting'
    state$.hosts[id]!.error = null
    const operation = (async () => {
      try {
        await barriers.get(id)
        if (stopped || entries.get(id) !== entry || entry.generation !== generation) return
        const link = await open(entry.host, interactive, abort.signal)
        if (stopped || entries.get(id) !== entry || entry.generation !== generation) {
          try {
            await link.close()
          } catch {
            throw new RetiredLinkCleanupError('Could not close a retired remote connection.')
          }
          return
        }
        entry.link = link
        const unsubscribe = link.subscribe(
          () => {
            void refresh(id, entry, generation)
          },
          () => {
            if (entries.get(id) !== entry || entry.generation !== generation) return
            fence(id, entry)
            state$.hosts[id]!.phase = 'offline'
          },
        )
        if (stopped || entries.get(id) !== entry || entry.generation !== generation) {
          unsubscribe()
          return
        }
        entry.unsubscribe = unsubscribe
        await refresh(id, entry, generation)
      } catch (cause) {
        if (
          cause instanceof RemoteTransportCleanupError &&
          (stopped || entries.get(id) !== entry || entry.generation !== generation)
        )
          throw cause
        if (!stopped && entries.get(id) === entry && entry.generation === generation) {
          if (cause instanceof RemoteTransportCleanupError) {
            const failed = Promise.reject(cause)
            void failed.catch(() => {})
            barriers.set(id, failed)
          }
          fence(id, entry)
          state$.hosts[id]!.phase = 'error'
          state$.hosts[id]!.error = 'Could not connect to the remote host.'
        }
      } finally {
        if (entries.get(id) === entry && entry.generation === generation)
          entry.connecting = undefined
      }
    })()
    entry.connecting = operation
    return operation
  }

  async function stop() {
    if (stopped) return
    stopped = true
    for (const [id, entry] of entries) {
      fence(id, entry)
      state$.hosts[id]!.phase = 'offline'
    }
    try {
      await Promise.all(barriers.values())
    } catch {
      throw new Error('Could not close a remote connection.')
    }
  }
  return {
    state: readonly(state$),
    setHosts,
    connect,
    clientFor: (id: string) => entries.get(id)?.link?.client ?? null,
    stop,
  }
}
