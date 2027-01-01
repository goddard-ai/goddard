import { remoteTransportScope } from './remote-draft-owner'
import type { OfflineCatalog, RemoteCatalogCache } from './remote-catalog-cache'
import { WakuClient, type AgentSession, type ResponsePayload } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import type { RemoteHost } from './remote-host-records'
import { createIncognitoContinuity } from './incognito-continuity'
import { createLostRuntimeRecovery } from './lost-runtime-recovery'
import { createRecoveryDispatchJournal } from './recovery-dispatch-journal'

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
  needsAuth?: boolean
  name: string
  phase: 'offline' | 'connecting' | 'connected' | 'error'
  catalog: Catalog | OfflineCatalog | null
  error: string | null
}
type Entry = {
  transportScope?: string
  saveCatalog?: RemoteCatalogCache['save']
  verified?: boolean
  host: RemoteHost
  identity: { draftOwner?: string }
  continuity: ReturnType<typeof createIncognitoContinuity>
  lostRuntimeRecovery: ReturnType<typeof createLostRuntimeRecovery>
  fresh: boolean
  generation: number
  link?: Link
  unsubscribe?: () => void
  connecting?: Promise<void>
  abort?: AbortController
  refreshing?: Promise<void>
  pending: boolean
  retryCancel?: () => void
  failures: number
  interactive?: boolean
  requestedInteractive?: Promise<void>
  blocked?: boolean
}
export class RemoteAuthCancelled extends Error {}

// Only locally defined diagnostics can cross into observable host state.
export class RemoteCompatibilityError extends Error {
  constructor(reason: 'platform' | 'protocol') {
    super(
      reason === 'platform'
        ? 'The remote platform does not match this app. Install goddard-daemon there manually.'
        : 'The remote daemon protocol does not match. Install a matching version of goddard-daemon.',
    )
  }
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
    retainUnfilteredAttention: true,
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
type RetryClock = { schedule(callback: () => void, delayMs: number): () => void; random(): number }
const defaultClock: RetryClock = {
  schedule(callback, delayMs) {
    const timer = setTimeout(callback, delayMs)
    return () => clearTimeout(timer)
  },
  random: () => Math.random(),
}

export function remoteRetryDelay(failures: number, random: number): number {
  const ceiling = Math.min(300_000, 5000 * 2 ** Math.min(Math.max(0, failures - 1), 6))
  const floor = Math.floor(ceiling / 2)
  return floor + Math.floor(Math.max(0, Math.min(0.999999, random)) * (ceiling - floor))
}

export function createRemoteDaemons(
  open: RemoteLinkFactory = openDirectRemote,
  clock: RetryClock = defaultClock,
  unconfirmed: (host: RemoteHost, task: AgentSession, dismiss?: () => void) => void = () => {},
  recoveryStorage: () => Storage = () => localStorage,
) {
  const state$ = proxy<{ hosts: Record<string, View> }>({ hosts: {} })
  const entries = new Map<string, Entry>()
  const barriers = new Map<string, Promise<void>>()
  let stopped = false
  let stopping: Promise<void> | undefined
  let started = false
  let interactiveTail = Promise.resolve()

  function retire(entry: Entry): Promise<void> {
    entry.continuity.disconnect()
    entry.lostRuntimeRecovery.disconnect()
    const pending = entry.connecting
    const link = entry.link
    entry.generation++
    entry.retryCancel?.()
    entry.retryCancel = undefined
    entry.abort?.abort()
    entry.abort = undefined
    entry.unsubscribe?.()
    entry.unsubscribe = undefined
    entry.verified = false
    entry.link = undefined
    entry.connecting = undefined
    entry.pending = false
    entry.refreshing = undefined
    return Promise.all([Promise.resolve().then(() => link?.close()), pending]).then(() => {})
  }

  function fence(id: string, entry: Entry) {
    const previous = barriers.get(id)
    const cleanup = retire(entry)
    const barrier = Promise.all([previous, cleanup]).then(() => {})
    barriers.set(id, barrier)
    void barrier.catch(() => {})
  }

  function setHosts(
    hosts: readonly (RemoteHost & { cache?: RemoteCatalogCache; draftOwner?: string })[],
    savedId?: string,
  ) {
    if (stopped) return
    const ids = new Set(hosts.map((host) => host.id))
    for (const [id, entry] of entries)
      if (!ids.has(id)) {
        fence(id, entry)
        entries.delete(id)
        delete state$.hosts[id]
      }
    for (const { cache, draftOwner, ...host } of hosts) {
      const saved = { ...host, transport: { ...host.transport } } as RemoteHost
      const existing = entries.get(host.id)
      if (existing && existing.identity.draftOwner === draftOwner &&
          JSON.stringify(existing.host.transport) === JSON.stringify(host.transport)) {
        existing.host = saved
        state$.hosts[host.id]!.name = host.name
      } else {
        if (existing) fence(host.id, existing)
        entries.set(host.id, {
          host: saved,
          saveCatalog: cache?.save,
          identity: { draftOwner },
          continuity: createIncognitoContinuity(),
          lostRuntimeRecovery: createLostRuntimeRecovery(),
          fresh: true,
          generation: (existing?.generation ?? 0) + 1,
          pending: false,
          failures: 0,
        })
        // Cached catalogs can open drafts before the next connection.
        if (cache) void transportScope(host.id, entries.get(host.id)!).catch(() => {})
        let catalog: OfflineCatalog | null = null
        if (!existing && !started && cache) {
          try {
            catalog = cache.load()
          } catch {}
        }
        state$.hosts[host.id] = { name: host.name, phase: 'offline', catalog, error: null }
        if (started && host.id !== savedId) connectBackground(host.id)
      }
    }
  }

  // An explicit save is user intent, even when no catalog exists. Avoid
  // launching a competing batch attempt for the same newly installed host.
  async function applyHostEdit(hosts: Parameters<typeof setHosts>[0], id: string) {
    setHosts(hosts, id)
    if (!stopped && entries.has(id)) await connect(id, true)
  }

  async function transportScope(id: string, entry: Entry) {
    if (entries.get(id) !== entry || stopped) return null
    const scope = await remoteTransportScope(entry.host)
    if (stopped || entries.get(id) !== entry) return null
    entry.transportScope = scope
    return entry.transportScope
  }

  async function refresh(id: string, entry: Entry, generation: number) {
    const link = entry.link
    // A callback already queued when the old link closed must not claim
    // the replacement's refresh promise or queue another load on its link.
    if (stopped || entries.get(id) !== entry || entry.generation !== generation || !link)
      return
    if (entry.refreshing) {
      entry.pending = true
      return entry.refreshing
    }
    // A user action may need the catalog produced by the queued refresh.
    let finish!: () => void
    entry.refreshing = new Promise<void>((resolve) => {
      finish = resolve
    })
    try {
      do {
        entry.pending = false
        let catalog = await link.load()
        if (stopped || entries.get(id) !== entry || entry.generation !== generation || !entry.link)
          return
        const firstCatalog = entry.fresh
        catalog = await entry.continuity.reconcile(
          link.client,
          catalog,
          entry.fresh,
          () =>
            !stopped && entries.get(id) === entry && entry.generation === generation && entry.link === link,
          () => {
            if (
              !stopped && entries.get(id) === entry && entry.generation === generation && entry.link === link
            )
              void refresh(id, entry, generation)
          },
          () => !stopped && entries.get(id) === entry && entry.generation === generation && entry.link === link,
          (task) => {
            if (!stopped && entries.get(id) === entry) unconfirmed(entry.host, task)
          },
        )
        if (
          stopped || entries.get(id) !== entry || entry.generation !== generation || entry.link !== link
        )
          return
        entry.fresh = false
        entry.verified = true
        state$.hosts[id]!.catalog = catalog
        let recoveryJournal = null
        if (firstCatalog) {
          try {
            const scope = await transportScope(id, entry)
            if (scope) recoveryJournal = createRecoveryDispatchJournal(scope, recoveryStorage())
          } catch {}
        }
        if (
          stopped || entries.get(id) !== entry || entry.generation !== generation || entry.link !== link
        ) return
        entry.lostRuntimeRecovery.observe(
          link.client,
          catalog,
          firstCatalog,
          () => !stopped && entries.get(id) === entry && entry.generation === generation && entry.link === link,
          () => {
            if (!stopped && entries.get(id) === entry && entry.generation === generation && entry.link === link)
              void refresh(id, entry, generation)
          },
          (task, dismiss) => {
            if (!stopped && entries.get(id) === entry) unconfirmed(entry.host, task, dismiss)
          },
          recoveryJournal,
        )
        // Cache failures must never take a live workspace offline.
        try {
          entry.saveCatalog?.(catalog)
        } catch {}
        state$.hosts[id]!.needsAuth = false
        state$.hosts[id]!.phase = 'connected'
        state$.hosts[id]!.error = null
        entry.failures = 0
        entry.retryCancel?.()
        entry.retryCancel = undefined
      } while (entry.pending && entry.generation === generation && entry.link === link)
    } catch {
      if (!stopped && entries.get(id) === entry && entry.generation === generation) {
        state$.hosts[id]!.phase = 'error'
        state$.hosts[id]!.error = 'Could not load the remote workspace.'
        scheduleRetry(id, entry)
      }
    } finally {
      finish()
      if (entries.get(id) === entry && entry.generation === generation) entry.refreshing = undefined
    }
  }

  function scheduleRetry(id: string, entry: Entry) {
    if (!started || stopped || entry.blocked || entry.retryCancel || entries.get(id) !== entry)
      return
    const delay = remoteRetryDelay(++entry.failures, clock.random())
    entry.retryCancel = clock.schedule(() => {
      entry.retryCancel = undefined
      if (!stopped && entries.get(id) === entry) connectBackground(id)
    }, delay)
  }

  function connectBackground(id: string) {
    void connect(id).catch(() => {})
  }

  async function openInteractive(entry: Entry, signal: AbortSignal): Promise<Link> {
    const previous = interactiveTail
    let release!: () => void
    interactiveTail = new Promise<void>((resolve) => {
      release = resolve
    })
    try {
      await previous
      if (signal.aborted) throw new Error('Connection cancelled.')
      return await open(entry.host, true, signal)
    } finally {
      release()
    }
  }

  function connect(id: string, interactive = false): Promise<void> {
    const entry = entries.get(id)
    if (stopped || !entry) return Promise.reject(new Error('The remote host is unavailable.'))
    entry.retryCancel?.()
    entry.retryCancel = undefined
    if (entry.link && entry.connecting) return entry.connecting
    if (entry.link) return refresh(id, entry, entry.generation)
    const wantsInteractive = interactive && entry.host.transport.kind === 'ssh'
    if (entry.connecting) {
      if (!wantsInteractive || entry.interactive) return entry.connecting
      if (entry.requestedInteractive) return entry.requestedInteractive
      const pending = entry.connecting
        .then(() => {
          if (!stopped && entries.get(id) === entry && !entry.link) return connect(id, true)
        })
        .finally(() => {
          entry.requestedInteractive = undefined
        })
      entry.requestedInteractive = pending
      return pending
    }
    const generation = ++entry.generation
    entry.fresh = true
    const abort = new AbortController()
    entry.abort = abort
    entry.interactive = wantsInteractive
    if (wantsInteractive) state$.hosts[id]!.needsAuth = false
    state$.hosts[id]!.phase = 'connecting'
    state$.hosts[id]!.error = null
    const operation = (async () => {
      try {
        await barriers.get(id)
        if (stopped || entries.get(id) !== entry || entry.generation !== generation) return
        const link = wantsInteractive
          ? await openInteractive(entry, abort.signal)
          : await open(entry.host, false, abort.signal)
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
            scheduleRetry(id, entry)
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
            entry.blocked = true
            const failed = Promise.reject(cause)
            void failed.catch(() => {})
            barriers.set(id, failed)
          }
          fence(id, entry)
          const host = state$.hosts[id]!
          if (cause instanceof RemoteAuthCancelled) host.needsAuth = true
          host.phase = host.needsAuth ? 'offline' : 'error'
          host.error = host.needsAuth
            ? null
            : cause instanceof RemoteCompatibilityError
              ? cause.message
              : 'Could not connect to the remote host.'
          scheduleRetry(id, entry)
        }
      } finally {
        if (entries.get(id) === entry && entry.generation === generation)
          entry.connecting = undefined
      }
    })()
    entry.connecting = operation
    return operation
  }

  function stop(): Promise<void> {
    if (stopping) return stopping
    stopped = true
    for (const [id, entry] of entries) {
      fence(id, entry)
      state$.hosts[id]!.phase = 'offline'
    }
    stopping = Promise.allSettled(barriers.values()).then((results) => {
      if (results.some((result) => result.status === 'rejected'))
        throw new Error('Could not close a remote connection.')
    })
    return stopping
  }
  return {
    state: readonly(state$),
    setHosts,
    applyHostEdit,
    start() {
      if (started || stopped) return
      started = true
      for (const id of entries.keys()) connectBackground(id)
    },
    connect,
    clientFor: (id: string) => {
      const entry = entries.get(id)
      return entry?.verified ? (entry.link?.client ?? null) : null
    },
    identityFor: (id: string) => entries.get(id)?.identity ?? null,
    knownTerminalScope(id: string, identity: object) {
      const entry = entries.get(id)
      return !stopped && entry?.identity === identity ? entry.transportScope : undefined
    },
    async terminalScopeFor(id: string, identity: object) {
      const entry = entries.get(id)
      if (!entry || entry.identity !== identity) return null
      return transportScope(id, entry)
    },
    stop,
  }
}
