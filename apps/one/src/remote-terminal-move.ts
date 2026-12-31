import type { WakuClient } from '@waku/client'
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

// A task switch unmounts the transcript, but its dock and PTYs survive.
// Remember only successfully restored docks, for the lifetime of this client.
const restoredLocations = new WeakMap<WakuClient, Map<string, RemoteTerminalLocation>>()

export function rememberRemoteDock(location: RemoteTerminalLocation) {
  let tasks = restoredLocations.get(location.client)
  if (!tasks) restoredLocations.set(location.client, (tasks = new Map()))
  tasks.set(location.task, location)
}

export function forgetRemoteDock(client: WakuClient, task: string) {
  restoredLocations.get(client)?.delete(task)
}

export function remoteDockMoveOnVisit(to: RemoteTerminalLocation) {
  const from = restoredLocations.get(to.client)?.get(to.task)
  if (from) return planRemoteTerminalMove(from, to)
}

// Sample the old bridge before WebKit tears it down. A pane with uncertain
// input or a command is always reattached by ID, never launched from its script.
export function planRemoteTerminalMove(from: RemoteTerminalLocation, to: RemoteTerminalLocation) {
  if (
    from.identity !== to.identity ||
    from.client !== to.client ||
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
      () => !!source.followers.get(pane.id)?.(),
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
    client: from.client,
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

export type RemoteTerminalMove = NonNullable<ReturnType<typeof planRemoteTerminalMove>>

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
