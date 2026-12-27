import { refreshUpstream } from './upstream-refresh'
import type { WakuClient } from '@waku/client'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'

export type LandedStatus = { name: string; ahead: number | null; pushing?: boolean } | null
type Listener = (value: LandedStatus) => void

// Multiple visible receipts can refer to the same base. Keep one read and
// connection subscription alive for exactly as long as a receipt needs them.
function createStatus(client: WakuClient, cwd: string, base: string) {
  const autoFetch = new Set<Listener>()
  const listeners = new Set<Listener>()
  let status: LandedStatus = null
  let revision = 0
  let scheduled = false
  let pushing = false
  const publish = (next: LandedStatus) => {
    status = next
    for (const listener of listeners) listener(status)
  }
  function refresh() {
    revision++
    if (scheduled) return
    scheduled = true
    queueMicrotask(async () => {
      scheduled = false
      if (!listeners.size || !client.connected || pushing) return
      if (autoFetch.size) void refreshUpstream(client, cwd, base)
      const request = revision
      let value: LandedStatus = null
      try {
        const reply = await client.request({
          type: 'workspace',
          operation: { type: 'basePushState', cwd, base },
        })
        if (reply.type === 'workspace' && reply.result.type === 'basePushState') {
          const { upstream, ahead } = reply.result.state
          if (upstream) value = { name: upstream, ahead }
        }
      } catch {
        // As in GPUI an unreadable base hides the affordance, not the receipt.
      }
      if (request === revision && client.connected) publish(value)
    })
  }
  const stop = client.subscribeConnectionState((state) => {
    if (state === 'connected') refresh()
    else {
      revision++
      publish(null)
    }
  })
  refresh()
  return {
    listeners,
    autoFetch,
    refresh,
    setPushing(active: boolean) {
      pushing = active
      revision++
      if (active && status) publish({ ...status, pushing: true })
      if (!active) refresh()
    },
    get value() {
      return status
    },
    dispose() {
      revision++
      stop()
    },
  }
}

const clients = new WeakMap<WakuClient, Map<string, ReturnType<typeof createStatus>>>()

export function watchLandedStatus(
  client: WakuClient,
  taskId: string,
  cwd: string,
  base: string,
  listener: Listener,
  autoFetch = false,
) {
  const entries = clients.get(client) ?? new Map<string, ReturnType<typeof createStatus>>()
  clients.set(client, entries)
  const key = JSON.stringify([cwd, base])
  const entry = entries.get(key) ?? createStatus(client, cwd, base)
  entries.set(key, entry)
  entry.listeners.add(listener)
  if (autoFetch) {
    entry.autoFetch.add(listener)
    if (client.connected) void refreshUpstream(client, cwd, base)
  }
  listener(entry.value)
  const stop = subscribeWorkspaceInvalidation(client, taskId, entry.refresh, cwd)
  return () => {
    stop()
    entry.autoFetch.delete(listener)
    if (!entry.listeners.delete(listener) || entry.listeners.size) return
    entry.dispose()
    entries.delete(key)
  }
}

export function refreshLandedStatus(client: WakuClient, cwd: string, base: string) {
  clients
    .get(client)
    ?.get(JSON.stringify([cwd, base]))
    ?.refresh()
}

export function setLandedPushing(client: WakuClient, cwd: string, base: string, active: boolean) {
  clients
    .get(client)
    ?.get(JSON.stringify([cwd, base]))
    ?.setPushing(active)
}
