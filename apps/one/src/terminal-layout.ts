import type { proxy } from 'onyxia/valtio'
import { commandIconNames } from './command-icon-names'
import type { CustomCommand } from '@waku/client'
import { paneLimit, type PaneTree } from './terminal-panes'
import type { DetachedTerminalReason } from './terminal-ownership'
import type { TerminalShellState } from './terminal-shell-state'
import { terminalRows, withoutTerminal } from './terminal-sidebar'
import { insideWorkspace } from './archive-cleanup'

export type TerminalHost = { hostId: string; transport: string }
function validHost(value: unknown): value is TerminalHost {
  const host = value as Partial<TerminalHost> | null
  return (
    typeof host?.hostId === 'string' &&
    !!host.hostId &&
    typeof host.transport === 'string' &&
    /^remote-terminal-v1:[a-f0-9]{64}$/.test(host.transport)
  )
}

export type DesktopTerminal = {
  remote?: TerminalHost
  id: string
  cwd: string
  title: string
  /** Unix milliseconds; absent for older saved layouts with no known creation time. */
  openedAt?: number
  commandStartedAt?: number
  error: string | null
  exited: boolean
  shell: TerminalShellState
  unreadCompletion?: boolean
  owner?: string
  /** Original live PTY binding after a pinned group leaves its task. Never serialized. */
  bridgeOwner?: string
  pinned?: boolean
  customTitle?: string
  launchDirectory?: string
  command?: CustomCommand
  commandTerminal?: boolean
  /** Restored command tabs carry display metadata only, never a launch definition. */
  commandIcon?: CustomCommand['icon']
  backgroundCommand?: boolean
  commandPreview?: ReturnType<typeof proxy<{ text: string }>>
  syncCommand?: boolean
  detached?: DetachedTerminalReason
  resume?: boolean
  deferred?: boolean
  legacyScrollbackId?: string
  scrollbackId?: string
}
export type Layout = {
  /** A partial read may display healthy tabs but must not replace the saved records. */
  readOnly?: boolean
  terminals: DesktopTerminal[]
  groups: PaneTree[]
  selected: string | null
  expanded: boolean
}
type Owner = { id: string; incognito?: boolean | null }
const validId = (id: unknown): id is string =>
  typeof id === 'string' &&
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id)
const directory = (path: unknown): path is string =>
  typeof path === 'string' && path.startsWith('/') && !path.includes('\0')
const key = (scope: string) => 'goddard.one.terminal-layout.v1:' + encodeURIComponent(scope)

type TaskDock = { owner: string; cwd: string }
const checkPath = (value: unknown): value is string =>
  directory(value) && !value.split('/').some((segment) => segment === '.' || segment === '..')

function verifyTaskPane(
  pane: { owner?: unknown; cwd?: unknown; directory?: unknown },
  dock: TaskDock,
) {
  if (
    'remote' in pane ||
    pane.owner !== dock.owner ||
    pane.cwd !== dock.cwd ||
    !checkPath(pane.cwd) ||
    (pane.directory != null && !checkPath(pane.directory))
  )
    throw new Error('Saved terminal does not match its remote task')
}

/** Saved panes may still own a daemon terminal before the UI restores them. */
export function savedTerminalLayoutUses(
  storage: Storage,
  scope: string,
  owners: readonly string[],
  workspace: string,
  target?: { transport: string } | TaskDock,
) {
  const raw = storage.getItem(key(scope))
  if (raw === null) return false
  const data = JSON.parse(raw)
  if (!Array.isArray(data?.terminals)) throw new Error('Invalid terminal layout')
  return data.terminals.some((item: unknown) => {
    if (!item || typeof item !== 'object') throw new Error('Invalid saved terminal')
    const terminal = item as {
      owner?: unknown
      cwd?: unknown
      directory?: unknown
      remote?: unknown
      remoteCwd?: unknown
    }
    // Task docks encode their host in the storage scope. Standalone
    // remote panes share a desktop layout and carry their own transport.
    if (target && 'owner' in target) {
      verifyTaskPane(terminal, target)
    } else if ('remote' in terminal) {
      if (!validHost(terminal.remote) || !checkPath(terminal.remoteCwd))
        throw new Error('Invalid remote terminal')
      if (terminal.remote.transport !== target?.transport) return false
      terminal.cwd = terminal.remoteCwd
    } else if (target) return false
    if (
      !checkPath(terminal.cwd) ||
      (terminal.directory != null && !checkPath(terminal.directory)) ||
      (terminal.owner != null && typeof terminal.owner !== 'string')
    )
      throw new Error('Invalid saved terminal')
    return (
      (typeof terminal.owner === 'string' && owners.includes(terminal.owner)) ||
      insideWorkspace(terminal.cwd, workspace) ||
      (typeof terminal.directory === 'string' && insideWorkspace(terminal.directory, workspace))
    )
  })
}

function repair(groups: unknown, items: DesktopTerminal[]) {
  const records = new Map(items.map((item) => [item.id, item]))
  const used = new Set<string>()
  const result: PaneTree[] = []
  if (!Array.isArray(groups)) return result
  for (const group of groups) {
    const members = new Set<string>()
    let invalid = false
    function read(node: unknown, depth: number): PaneTree | null {
      if (depth >= paneLimit) {
        invalid = true
        return null
      }
      if (typeof node === 'string') {
        const item = records.get(node)
        if (!item) return null
        if (used.has(node) || members.has(node) || members.size >= paneLimit) {
          invalid = true
          return null
        }
        members.add(node)
        return node
      }
      if (
        !node ||
        typeof node !== 'object' ||
        !('first' in node) ||
        !('second' in node) ||
        !('down' in node) ||
        typeof node.down !== 'boolean'
      ) {
        invalid = true
        return null
      }
      const first = read(node.first, depth + 1)
      const second = read(node.second, depth + 1)
      return first && second ? { first, second, down: node.down } : (first ?? second)
    }
    const tree = read(group, 0)
    if (invalid || !tree || typeof tree === 'string') continue
    if (new Set([...members].map((id) => records.get(id)?.remote?.transport)).size !== 1) continue
    for (const id of members) used.add(id)
    result.push(tree)
  }
  return result
}

export function encodeTerminalLayout(layout: Layout, sessions: readonly Owner[]) {
  if (layout.readOnly) throw new Error('Cannot overwrite a partially restored terminal layout')
  const owners = new Set(sessions.filter((item) => !item.incognito).map((item) => item.id))
  const live = layout.terminals.filter(
    (item) => !item.exited && (!item.owner || owners.has(item.owner)),
  )
  const groups = repair(layout.groups, live)
  // Only public owners survive the filter above. Mark exactly the members of
  // pinned local groups so a later missing task cannot revive unrelated tabs.
  const pinnedGroups = new Map<string, string>()
  for (const { anchor, members } of terminalRows(live, groups)) {
    if (!anchor.pinned || !anchor.owner || anchor.remote) continue
    for (const pane of members) pinnedGroups.set(pane.id, anchor.id)
  }
  const terminals = live.map(
    ({
      id,
      cwd,
      remote,
      owner,
      pinned,
      customTitle,
      openedAt,
      shell,
      detached,
      deferred,
      legacyScrollbackId,
      scrollbackId,
      resume,
      command,
      commandTerminal,
      commandIcon,
    }) => ({
      id,
      // Older readers require cwd. Never let them launch a remote path locally.
      ...(remote ? { remote, remoteCwd: cwd } : { cwd }),
      owner,
      pinned,
      pinnedGroup: pinnedGroups.get(id),
      customTitle,
      openedAt,
      directory: shell.workingDirectory,
      commandTerminal: command || commandTerminal ? true : undefined,
      commandIcon: command?.icon ?? (commandTerminal ? commandIcon : undefined),
      scrollbackId: scrollbackId ?? id,
      legacyScrollbackId: resume ? legacyScrollbackId : undefined,
      deferred,
      detached,
    }),
  )
  const selected = live.some((item) => item.id === layout.selected) ? layout.selected : null
  return {
    ids: new Set(live.map((item) => item.id)),
    value: JSON.stringify({
      terminals,
      groups,
      selected,
      expanded: layout.expanded,
    }),
  }
}

export function readTerminalLayout(
  storage: Storage,
  scope: string,
  source: readonly Owner[] | TaskDock,
  closing: (id: string) => boolean,
  legacy?: () => Layout | undefined,
  remoteClosing?: (host: TerminalHost, id: string) => boolean,
): Layout {
  const raw = storage.getItem(key(scope))
  if (raw === null && legacy) {
    const imported = legacy()
    if (imported) return imported
  }
  const data = raw === null ? { terminals: [] } : JSON.parse(raw)
  if (!Array.isArray(data?.terminals)) throw new Error('Invalid terminal layout')
  const dock = 'owner' in source ? source : undefined
  const owners = new Set(
    'owner' in source
      ? [source.owner]
      : source.filter((item) => !item.incognito).map((item) => item.id),
  )
  const privateOwners = new Set(
    'owner' in source ? [] : source.filter((item) => item.incognito).map((item) => item.id),
  )
  const pinnedGroups = new Map<string, string>()
  let terminals: DesktopTerminal[] = []
  let readOnly = false
  const pending = new Set<string>()
  const seen = new Set<string>()
  const ids = new Set<string>()
  for (const item of data.terminals) {
    if (!validId(item?.id) || ids.has(item.id)) {
      if (dock) throw new Error('Invalid remote terminal ID')
      readOnly = true
      continue
    }
    ids.add(item.id)
    // The dock writes back immediately on activation. Reject a partial
    // restore before it can erase a saved worktree reference.
    if (dock) verifyTaskPane(item, dock)
    const remote = 'remote' in item ? item.remote : undefined
    if ('remote' in item && (!validHost(remote) || item.owner !== undefined || !remoteClosing)) {
      readOnly = true
      continue
    }
    // Resolve group ownership before applying closes. The pending anchor
    // can be the only record carrying the pin of the surviving split.
    if (remote ? remoteClosing!(remote, item.id) : closing(item.id)) pending.add(item.id)
    const cwd = remote ? item.remoteCwd : item.cwd
    if (
      !checkPath(cwd) ||
      (item.directory != null && !checkPath(item.directory)) ||
      (item.owner !== undefined && (typeof item.owner !== 'string' || !item.owner))
    ) {
      readOnly = true
      continue
    }
    if (privateOwners.has(item.owner)) continue
    if (!dock && !remote && validId(item.pinnedGroup)) pinnedGroups.set(item.id, item.pinnedGroup)
    if (item.owner !== undefined && !owners.has(item.owner) && !pinnedGroups.has(item.id)) continue
    if (!pending.has(item.id)) seen.add(item.id)
    terminals.push({
      id: item.id,
      cwd,
      remote,
      owner: item.owner,
      pinned: item.pinned === true,
      customTitle: typeof item.customTitle === 'string' ? item.customTitle : undefined,
      openedAt:
        typeof item.openedAt === 'number' && Number.isFinite(item.openedAt) && item.openedAt >= 0
          ? item.openedAt
          : undefined,
      detached:
        item.detached === 'workspace-changed' || item.detached === 'task-removed'
          ? item.detached
          : undefined,
      title: 'Terminal',
      error: null,
      exited: false,
      resume: true,
      commandTerminal: item.commandTerminal === true ? true : undefined,
      commandIcon:
        item.commandTerminal === true && commandIconNames.includes(item.commandIcon)
          ? item.commandIcon
          : undefined,
      scrollbackId: validId(item.scrollbackId) ? item.scrollbackId : item.id,
      deferred: item.deferred === true,
      legacyScrollbackId:
        typeof item.legacyScrollbackId === 'string' ? item.legacyScrollbackId : undefined,
      shell: {
        workingDirectory: directory(item.directory) ? item.directory : cwd,
        running: false,
        initial: 'restoring',
        lastExit: null,
      },
    })
  }
  let groups = repair(data.groups, terminals)
  if (pinnedGroups.size && terminals.some((pane) => pane.owner && !owners.has(pane.owner))) {
    // Recheck the saved anchor against the surviving split. A close intent,
    // private owner or malformed tree must not promote an unrelated pane.
    const released = new Set<string>()
    for (const { anchor, members } of terminalRows(terminals, groups)) {
      if (
        !anchor.pinned ||
        !anchor.owner ||
        owners.has(anchor.owner) ||
        pinnedGroups.get(anchor.id) !== anchor.id
      )
        continue
      for (const pane of members) {
        if (pinnedGroups.get(pane.id) === anchor.id) released.add(pane.id)
      }
    }
    terminals = terminals.filter((pane) => {
      if (released.has(pane.id)) {
        pane.owner = undefined
        pane.detached ??= 'task-removed'
        return true
      }
      if (!pane.owner || owners.has(pane.owner)) return true
      seen.delete(pane.id)
      return false
    })
    groups = repair(groups, terminals)
  }
  if (pending.size) {
    for (const { anchor, members } of terminalRows(terminals, groups)) {
      if (members.length < 2 || !pending.has(anchor.id)) continue
      const removed = members.filter((pane) => pending.has(pane.id)).map((pane) => pane.id)
      terminals = withoutTerminal(terminals, members, removed)
    }
    terminals = terminals.filter((pane) => !pending.has(pane.id))
    groups = repair(groups, terminals)
  }
  return {
    terminals,
    ...(readOnly ? { readOnly } : {}),
    groups,
    selected: seen.has(data.selected) ? data.selected : null,
    expanded: data.expanded === true,
  }
}

// A partial layout cannot be regenerated from the visible tabs. An
// explicit close can still retire that PTY on its original transport.
export function forgetClosedLayoutPanes(
  storage: Storage,
  scope: string,
  closed: readonly Pick<DesktopTerminal, 'id' | 'remote'>[],
  members?: readonly DesktopTerminal[],
) {
  const raw = storage.getItem(key(scope))
  if (raw === null) return
  const data = JSON.parse(raw)
  if (!Array.isArray(data?.terminals)) throw new Error('Invalid terminal layout')
  type Saved = { id?: unknown; remote?: unknown; pinned?: boolean; pinnedGroup?: unknown } | null
  const matches = (item: Saved, pane: Pick<DesktopTerminal, 'id' | 'remote'>) => {
    if (!item || !validId(item.id) || pane.id !== item.id) return false
    if (!pane.remote) return !('remote' in item)
    return (
      validHost(item.remote) &&
      item.remote.transport === pane.remote.transport &&
      item.remote.hostId === pane.remote.hostId
    )
  }
  const remaining: Saved[] = data.terminals.filter(
    (item: Saved) => !closed.some((pane) => matches(item, pane)),
  )
  if (remaining.length === data.terminals.length) return
  // Only the live, confirmed group can identify a successor in a damaged layout.
  // Leave unrecognized records and same-ID panes on other transports untouched.
  const anchor = members?.[0]
  if (anchor && closed.length === 1 && closed[0].id === anchor.id && members?.[1]) {
    const next = members[1]
    const position = data.terminals.findIndex((item: Saved) => matches(item, anchor))
    const index = remaining.findIndex((item) => matches(item, next))
    if (position >= 0 && index >= 0) {
      const [promoted] = remaining.splice(index, 1)
      remaining.splice(position, 0, promoted)
      if (anchor.pinned && promoted) {
        promoted.pinned = true
        for (const item of remaining) {
          if (item?.pinnedGroup === anchor.id && members.some((pane) => matches(item, pane)))
            item.pinnedGroup = next.id
        }
      }
    }
  }
  // Selection and split geometry are repaired against surviving IDs on read.
  storage.setItem(key(scope), JSON.stringify({ ...data, terminals: remaining }))
}

export function writeTerminalLayout(
  storage: Storage,
  scope: string,
  layout: Layout,
  sessions: readonly Owner[],
) {
  const { ids, value } = encodeTerminalLayout(layout, sessions)
  if (storage.getItem(key(scope)) !== value) storage.setItem(key(scope), value)
  return ids
}
