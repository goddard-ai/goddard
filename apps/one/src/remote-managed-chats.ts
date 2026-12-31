import type { AgentSession, WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import {
  bossLinkTarget,
  managedChats,
  openManagedChat,
  type ChatReset,
  type ChatRole,
  type ChatRow,
} from './managed-chats'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { remoteTaskVisit } from './remote-palette'

type Remotes = RemoteWorkspace['remotes']
export type RemoteChatHost = {
  hostId: string
  name: string
  identity: object
  client: WakuClient
  rows: readonly ChatRow[]
  chats: ReturnType<typeof managedChats>
}

export function ownsChatHost(remotes: Remotes, host: RemoteChatHost) {
  return (
    remotes.state.hosts[host.hostId]?.phase === 'connected' &&
    remotes.identityFor(host.hostId) === host.identity &&
    remotes.clientFor(host.hostId) === host.client &&
    host.client.connected
  )
}

// Recommendation sources belong to the daemon that supplied the card.
// A generic task link would restore an archived source as a side effect.
export function remoteManagedInspection(remotes: Remotes, host: RemoteChatHost, id: string) {
  if (!ownsChatHost(remotes, host)) return null
  const catalog = remotes.state.hosts[host.hostId]?.catalog
  if (!catalog || !('type' in catalog) || catalog.type !== 'taskState') return null
  const source = catalog.sessions.find(task => task.id === id)
  if (!source || source.friend_peer_id || source.side_chat_of) return null
  const task = bossLinkTarget(source, catalog.sessions, host.chats)
  return remoteTaskVisit(host.hostId, host.identity, task, 'inspect')
}

// Only observe existing, verified connections. Neither a cached host nor an
// offline task row should start a connection to discover optional features.
export function observeRemoteChats(
  remotes: Remotes,
  publish: (hosts: RemoteChatHost[]) => void,
  rotated?: (host: RemoteChatHost, from: string, to: string) => void,
) {
  const active = new Map<string, { host: RemoteChatHost; dispose: () => void }>()
  function emit() {
    publish(
      [...active.values()]
        .map((entry) => entry.host)
        .filter((host) => host.rows.length && ownsChatHost(remotes, host)),
    )
  }
  function reconcile() {
    let changed = false
    for (const [id, entry] of active) {
      if (ownsChatHost(remotes, entry.host)) continue
      active.delete(id)
      entry.dispose()
      changed = true
    }
    for (const [hostId, view] of Object.entries(remotes.state.hosts)) {
      const existing = active.get(hostId)
      if (existing) {
        if (existing.host.name !== view.name) {
          existing.host = { ...existing.host, name: view.name }
          changed = true
        }
        continue
      }
      if (view.phase !== 'connected') continue
      const identity = remotes.identityFor(hostId)
      const client = remotes.clientFor(hostId)
      if (!identity || !client?.connected) continue
      const chats = managedChats(client)
      const unsubscribe = subscribe(chats.state, () => {
        const entry = active.get(hostId)
        if (entry?.host.chats !== chats) return
        entry.host = { ...entry.host, rows: [...chats.state.rows] }
        emit()
      })
      const stop = chats.observe((from, to) => {
        const host = active.get(hostId)?.host
        if (host?.chats === chats && ownsChatHost(remotes, host)) rotated?.(host, from, to)
      })
      active.set(hostId, {
        host: { hostId, name: view.name, identity, client, rows: [], chats },
        dispose() {
          unsubscribe()
          stop?.()
        },
      })
    }
    if (changed) emit()
  }
  const unsubscribe = subscribe(remotes.state, reconcile)
  reconcile()
  return () => {
    unsubscribe()
    for (const entry of active.values()) entry.dispose()
    active.clear()
  }
}

export function remoteChatIds(hosts: readonly RemoteChatHost[]) {
  const ids = new Set<string>()
  for (const { hostId, rows } of hosts)
    for (const row of rows) if (row.sessionId) ids.add(JSON.stringify([hostId, row.sessionId]))
  return ids
}

export async function openRemoteChat(
  remotes: Remotes,
  host: RemoteChatHost,
  role: ChatRole,
  source: Pick<AgentSession, 'provider' | 'model' | 'runtime_mode'>,
  active: () => boolean,
  reset?: ChatReset,
) {
  const current = () =>
    active() &&
    ownsChatHost(remotes, host) &&
    host.chats.state.rows.some((row) => row.role === role)
  const result = await openManagedChat(host.client, role, source, current, reset)
  if (!result || !current()) return
  // Open returns the private project even when it isn't in LoadTaskState.
  // Selection still needs the new session's catalog row.
  await remotes.connect(host.hostId)
  if (!current()) return
  host.chats.refresh()
  return remoteTaskVisit(host.hostId, host.identity, result.session)
}
