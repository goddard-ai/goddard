import type { WakuClient } from '@waku/client'
import type { RemoteWorkspace } from './remote-workspace-mount'
import {
  forgetClosedLayoutPanes,
  writeTerminalLayout,
  type DesktopTerminal,
  type Layout,
  type TerminalHost,
} from './terminal-layout'
import { movedTerminal, movePaneGroups } from './terminal-ownership'
import { paneIds } from './terminal-panes'
import { remoteDock } from './remote-terminals'

export type RemoteTerminalLocation = {
  identity: object
  client: WakuClient
  host: TerminalHost
  task: string
  cwd: string
}

// The remote host identity survives reconnects but changes on transport edits.
// Do not keep retired clients alive for background tasks.
type RestoredDock = Omit<RemoteTerminalLocation, 'client'> & { connection: WeakSet<WakuClient> }
const restoredLocations = new WeakMap<object, Map<string, RestoredDock>>()

export function rememberRemoteDock({ client, ...location }: RemoteTerminalLocation) {
  let tasks = restoredLocations.get(location.identity)
  if (!tasks) restoredLocations.set(location.identity, (tasks = new Map()))
  tasks.set(location.task, { ...location, connection: new WeakSet([client]) })
}

export function forgetRemoteDock(identity: object, task: string) {
  restoredLocations.get(identity)?.delete(task)
}

export function remoteDockMoveOnVisit(
  to: RemoteTerminalLocation,
  remotes?: RemoteWorkspace['remotes'],
) {
  const from = restoredLocations.get(to.identity)?.get(to.task)
  if (!from) return
  const sameConnection = from.connection.has(to.client)
  if (remotes) {
    const { hostId, transport } = to.host
    if (
      remotes.clientFor(hostId) !== to.client ||
      remotes.identityFor(hostId) !== to.identity ||
      remotes.knownTerminalScope(hostId, to.identity) !== transport
    )
      return
  } else if (!sameConnection) return
  return planMove(from, to, sameConnection)
}

// Only a live bridge on the original connection may authorize replacing a
// shell. After reconnect, every pane must resume by ID without replay.
function planMove(
  from: Omit<RemoteTerminalLocation, 'client'>,
  to: RemoteTerminalLocation,
  sameConnection: boolean,
) {
  if (
    from.identity !== to.identity ||
    !to.client.connected ||
    !from.host.transport ||
    from.host.transport !== to.host.transport ||
    from.host.hostId !== to.host.hostId ||
    from.task !== to.task ||
    from.cwd === to.cwd
  )
    return
  const source = remoteDock(from.identity, from.task, from.cwd)
  const destination = remoteDock(to.identity, to.task, to.cwd)
  const paths = new Map([[from.task, to.cwd]])
  const moved = new Map<string, DesktopTerminal>()
  const detached: DesktopTerminal[] = []
  const ids = new Set<string>()
  for (const pane of source.state.panes) {
    if (!pane.started || pane.exited || pane.closing) continue
    const idle = movedTerminal(
      {
        ...pane,
        owner: from.task,
        cwd: from.cwd,
        launchDirectory: pane.cwd,
      },
      paths,
      () => sameConnection && !!source.followers.get(pane.id)?.(),
    )
    if (idle) moved.set(pane.id, idle)
    else
      detached.push({
        id: pane.id,
        remote: from.host,
        cwd: from.cwd,
        launchDirectory: pane.cwd,
        title: pane.title,
        customTitle: pane.customTitle,
        shell: { ...pane.shell },
        commandTerminal: !!pane.command || pane.commandTerminal,
        commandIcon: pane.command?.icon ?? pane.commandIcon,
        scrollbackId: pane.scrollbackId,
        resume: true,
        detached: 'workspace-changed',
        exited: false,
        error: null,
      })
    ids.add(pane.id)
  }
  if (!ids.size) return
  const groups = movePaneGroups(source.state.groups, moved)
  const kept = new Set(detached.map((pane) => pane.id))
  const incoming = new Set([...moved.values()].map((pane) => pane.id))
  const selected = moved.get(source.state.selected)?.id ?? moved.values().next().value?.id
  const visible = source.state.visible
  return {
    host: from.host,
    client: to.client,
    scope: JSON.stringify([from.host.transport, from.task, from.cwd]),
    ids,
    detached,
    groups: groups.filter((tree) => paneIds(tree).every((id) => kept.has(id))),
    retire: [...moved.keys()],
    commit() {
      for (const id of ids) source.close(id)
      for (const pane of moved.values()) {
        destination.state.panes.push({
          id: pane.id,
          cwd: to.cwd,
          title: pane.title,
          customTitle: pane.customTitle,
          shell: pane.shell,
          started: false,
          closing: false,
          exited: false,
          error: null,
        })
      }
      destination.state.groups.push(
        ...groups.filter((tree) => paneIds(tree).every((id) => incoming.has(id))),
      )
      if (selected && (visible || !destination.state.selected)) {
        destination.select(selected)
        destination.state.visible = visible
      }
    },
  }
}

export type RemoteTerminalMove = NonNullable<ReturnType<typeof remoteDockMoveOnVisit>>

// Make the standalone PTYs recoverable before forgetting their old task tabs.
// A failed layout write leaves both live docks untouched.
export function persistRemoteTerminalMove(
  storage: Storage,
  desktopScope: string,
  layout: Layout,
  sessions: readonly { id: string; incognito?: boolean | null }[],
  move: RemoteTerminalMove,
) {
  if (layout.terminals.some((pane) => move.ids.has(pane.id)))
    throw new Error('A terminal is already present in the desktop layout.')
  const next = {
    ...layout,
    terminals: [...layout.terminals, ...move.detached],
    groups: [...layout.groups, ...move.groups],
  }
  const retained = writeTerminalLayout(storage, desktopScope, next, sessions)
  try {
    forgetClosedLayoutPanes(
      storage,
      move.scope,
      [...move.ids].map((id) => ({ id })),
    )
  } catch (error) {
    writeTerminalLayout(storage, desktopScope, layout, sessions)
    throw error
  }
  return retained
}
