import type { WakuClient } from '@waku/client'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { createTerminalCloseQueue } from './terminal-close-queue'
import type { TerminalHost } from './terminal-layout'

type Remotes = Pick<RemoteWorkspace['remotes'], 'clientFor' | 'identityFor' | 'terminalScopeFor'>
export const standaloneScope = (host: TerminalHost) =>
  JSON.stringify(['standalone', host.transport])

// A host ID can be reused after editing a remote. Only the same transport
// may reclaim a PTY, its close journal and its scrollback.
export function standaloneTerminalHosts(storage: () => Storage | null, changed: () => void) {
  type Entry = { identity: object; client: WakuClient; transport?: string }
  const entries = new Map<string, Entry>()
  const queues = new Map<string, ReturnType<typeof createTerminalCloseQueue>>()
  let remotes: Remotes | null = null
  function queue(host: TerminalHost) {
    const scope = standaloneScope(host)
    let item = queues.get(scope)
    if (!item) {
      item = createTerminalCloseQueue()
      item.restore(storage(), scope)
      queues.set(scope, item)
    }
    return item
  }
  function client(host: TerminalHost) {
    const entry = entries.get(host.hostId)
    return entry?.transport === host.transport &&
      entry.client.connected &&
      remotes?.identityFor(host.hostId) === entry.identity &&
      remotes.clientFor(host.hostId) === entry.client
      ? entry.client
      : null
  }
  function refresh(next: Remotes | null, ids: string[]) {
    remotes = next
    const live = new Set(ids)
    for (const [hostId, entry] of entries) {
      if (
        live.has(hostId) &&
        next?.identityFor(hostId) === entry.identity &&
        next.clientFor(hostId) === entry.client &&
        entry.client.connected
      )
        continue
      if (entry.transport) queue({ hostId, transport: entry.transport }).setClient(null)
      entries.delete(hostId)
      changed()
    }
    if (!next) return
    for (const hostId of ids) {
      const identity = next.identityFor(hostId)
      const link = next.clientFor(hostId)
      if (!identity || !link?.connected || entries.has(hostId)) continue
      const entry: Entry = { identity, client: link }
      entries.set(hostId, entry)
      void next
        .terminalScopeFor(hostId, identity)
        .then((transport) => {
          if (entries.get(hostId) !== entry) return
          if (!transport) {
            entries.delete(hostId)
            return
          }
          entry.transport = transport
          const host = { hostId, transport }
          queue(host).setClient(client(host))
          changed()
        })
        .catch(() => {
          if (entries.get(hostId) === entry) entries.delete(hostId)
        })
    }
  }
  return {
    client,
    queue,
    refresh,
    dispose() {
      entries.clear()
      for (const item of queues.values()) item.dispose()
      queues.clear()
      remotes = null
    },
  }
}
