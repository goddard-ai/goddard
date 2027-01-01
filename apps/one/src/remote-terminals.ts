import type { CommandClaim } from './terminal-title'
import { readTerminalLayout, writeTerminalLayout, savedTerminalLayoutUses, type DesktopTerminal } from './terminal-layout'
import { terminalRows } from './terminal-sidebar'
import { insideWorkspace } from './archive-cleanup'
import type { AgentSession, CustomCommand, Project } from '@waku/client'
import { relaunchTerminal, replacePaneId } from './terminal-relaunch'
import { proxy } from 'onyxia/valtio'
import {
  paneGroup,
  paneIds,
  paneLimit,
  removePane,
  splitDirectory,
  splitPane,
  taskPaneLimit,
  type PaneTree,
} from './terminal-panes'
import { initialTerminalShell, type TerminalShellState } from './terminal-shell-state'
import type { TerminalCommandReviews } from './terminal-command'

type Pane = {
  id: string
  cwd: string
  scrollbackId?: string
  command?: CustomCommand
  backgroundCommand?: boolean
  commandTerminal?: boolean
  commandIcon?: DesktopTerminal['commandIcon']
  customTitle?: string
  title: string
  closing: boolean
  started: boolean
  exited: boolean
  error: string | null
  shell: TerminalShellState
}

export function remoteSplitLimit(zoomed: boolean, panes: number) {
  return zoomed || panes > taskPaneLimit ? paneLimit : taskPaneLimit
}

function createDock(owner: string, cwd: string) {
  // Output tails change several times per second. Keep them outside the
  // layout subscription so they never trigger session storage writes.
  const previews = new Map<string, NonNullable<DesktopTerminal['commandPreview']>>()
  const claims = new Map<string, CommandClaim>()
  const commandReviews: TerminalCommandReviews = new Map()
  const state = proxy({
    panes: [] as Pane[],
    groups: [] as PaneTree[],
    selected: '',
    zoom: '',
    visible: false,
    focus: 0,
  })
  // Called once, before the dock is used, after the transport scope is verified.
  function restoreLayout(
    storage: Storage,
    scope: string,
    closing: (id: string) => boolean = () => false,
    merge = false,
  ) {
    if (state.panes.length && !merge) throw new Error('The terminal dock is already in use.')
    const layout = readTerminalLayout(storage, scope, { owner, cwd }, closing)
    const existing = new Set(state.panes.map((item) => item.id))
    const restored = layout.terminals
      .filter((item) => !existing.has(item.id))
      .map((item) => ({
        id: item.id,
        cwd: item.shell.workingDirectory,
        scrollbackId: item.scrollbackId,
        commandTerminal: item.commandTerminal,
        commandIcon: item.commandIcon,
        customTitle: item.customTitle,
        title: item.customTitle || 'Terminal',
        closing: false,
        started: true,
        exited: false,
        error: null,
        shell: item.shell,
      }))
    const ids = new Set(restored.map((item) => item.id))
    state.panes = [...state.panes, ...restored]
    state.groups = [
      ...state.groups,
      ...layout.groups.filter((group) => paneIds(group).every((id) => ids.has(id))),
    ]
    if (!state.selected && layout.selected && ids.has(layout.selected))
      state.selected = layout.selected
  }
  function saveLayout(storage: Storage, scope: string) {
    writeTerminalLayout(
      storage,
      scope,
      {
        terminals: state.panes
          .filter((pane) => pane.started && !pane.closing && !pane.exited)
          .map((pane) => ({
            ...pane,
            owner,
            cwd,
            resume: true,
          })),
        groups: state.groups,
        selected: state.selected || null,
        expanded: state.visible,
      },
      [{ id: owner }],
    )
  }
  // Transcript and palette Run actions can arrive before the dock mounts.
  // The reveal belongs only to this live selection, never to a saved layout.
  let commandToReveal: string | undefined
  function select(id: string) {
    commandToReveal = undefined
    state.selected = id
    state.zoom = ''
    state.visible = !!id
    state.focus++
  }
  function panelTabs() {
    return terminalRows(state.panes, state.groups)
      .filter(({ members }) => members.length <= taskPaneLimit)
      .map(({ anchor, members }) => ({
        id: anchor.id,
        label: anchor.title,
        commandIcon: anchor.command?.icon ?? anchor.commandIcon,
        members: members.map(item => item.id),
      }))
  }
  function restoreTab(id: string) {
    if (!state.panes.some(item => item.id === id && !item.closing)) return
    const members = paneIds(paneGroup(state.groups, id))
    // The tab addresses the group, while selection and keyboard focus belong to a pane.
    if (members.length > taskPaneLimit) return
    const keepFocus = members.includes(state.selected) &&
      state.panes.some(item => item.id === state.selected && !item.closing)
    if (keepFocus && state.visible) state.focus++
    else select(keepFocus ? state.selected : id)
  }
  function spawn(
    directory: string,
    split?: { source: string; down: boolean; limit: number },
    command?: CustomCommand,
    background = false,
  ) {
    const id = crypto.randomUUID()
    const groups = split ? splitPane(state.groups, split.source, id, split.down, split.limit) : null
    if (split && groups === state.groups) return
    if (background) {
      previews.set(id, proxy({ text: '' }))
      claims.set(id, { prefix: new Uint8Array() })
    }
    state.panes.push({
      id,
      cwd: directory,
      command,
      backgroundCommand: background,
      customTitle: command?.name?.trim() || undefined,
      title: command?.name?.trim() || 'Terminal',
      closing: false,
      started: false,
      exited: false,
      error: null,
      shell: initialTerminalShell(directory, !!command),
    })
    if (groups) state.groups = groups
    if (!background) select(id)
    return state.panes.at(-1)
  }
  function runCommand(command: CustomCommand) {
    const pane = spawn(cwd, undefined, command)
    commandToReveal = pane?.id
    return pane
  }
  function reconcilePanel(restoredTab?: string | null) {
    const pending = commandToReveal
    commandToReveal = undefined
    if (pending && state.visible && state.selected === pending &&
        state.panes.some(item => item.id === pending && !item.closing)) return true
    if (restoredTab) restoreTab(restoredTab)
    return false
  }
  function finishCommand(id: string, code: number | null) {
    const pane = state.panes.find(item => item.id === id)
    if (!pane?.backgroundCommand || !pane.command || pane.closing) return
    pane.backgroundCommand = false
    if (code !== 0) select(id)
    return {
      command: pane.command,
      preview: previews.get(id),
      reveal: code !== 0,
      close: code === 0 && pane.command.close_on_success,
    }
  }
  function open(source?: string, down = false) {
    if (!source) return spawn(cwd)
    const parent = state.panes.find((item) => item.id === source)
    if (!parent || parent.closing) return
    const limit = remoteSplitLimit(
      state.zoom === source,
      paneIds(paneGroup(state.groups, source)).length,
    )
    spawn(splitDirectory(state.panes, state.groups, source) || cwd, { source, down, limit })
  }
  function newTerminal(focused: string) {
    const source = state.visible && (state.zoom || focused)
    if (!source) return open()
    if (!paneIds(paneGroup(state.groups, state.selected)).includes(source)) return
    if (state.zoom) return open(source)
    const parent = state.panes.find((item) => item.id === source)
    if (!parent || parent.closing) return
    spawn(parent.shell.workingDirectory || cwd)
  }
  function close(id: string) {
    const available = (item: Pane) => item.id !== id && !item.closing
    const remaining = paneIds(paneGroup(state.groups, id)).find((member) =>
      state.panes.some((item) => item.id === member && available(item)),
    )
    previews.delete(id)
    claims.delete(id)
    commandReviews.delete(id)
    state.groups = removePane(state.groups, id)
    state.panes = state.panes.filter((item) => item.id !== id)
    if (state.selected === id || state.zoom === id)
      select(remaining ?? state.panes.filter(available).at(-1)?.id ?? '')
  }
  function restore(
    id: string,
    directory: string,
    task: AgentSession,
    projects: readonly Pick<Project, 'id' | 'path'>[],
  ) {
    const index = state.panes.findIndex((item) => item.id === id)
    const pane = state.panes[index]
    if (!pane || pane.closing || task.id !== owner || task.boss_managed) return false
    const replacement = relaunchTerminal(
      {
        ...pane,
        owner,
        cwd,
        resume: pane.started,
        shell: { ...pane.shell, workingDirectory: directory },
      },
      [task],
      projects,
    )
    if (!replacement) return false
    commandReviews.delete(id)
    const next = replacement.id
    state.panes[index] = {
      ...pane,
      id: next,
      cwd: directory,
      scrollbackId: replacement.scrollbackId,
      shell: replacement.shell,
      started: false,
      error: null,
      title: 'Terminal',
    }
    state.groups = state.groups.map((tree) => replacePaneId(tree, id, next))
    if (state.selected === id) state.selected = next
    if (state.zoom === id) state.zoom = next
    return true
  }
  function disposed(id: string, confirmed: boolean) {
    const pane = state.panes.find((item) => item.id === id)
    if (!pane?.closing) return
    if (confirmed) close(id)
    else {
      pane.closing = false
      pane.error = 'The daemon did not confirm terminal closure.'
    }
  }
  function cycle() {
    if (!state.panes.length) {
      open()
      return false
    }
    const rows = terminalRows(
      state.panes.filter((pane) => !pane.closing),
      state.groups,
    )
    if (!rows.length) return false
    const index = rows.findIndex((row) => row.members.some((pane) => pane.id === state.selected))
    if (!state.visible) {
      select(index < 0 ? rows.at(-1)!.anchor.id : state.selected)
    } else if (index >= 0 && rows.length === 1) {
      return true
    } else {
      select(rows[index < 0 ? rows.length - 1 : (index + 1) % rows.length]!.anchor.id)
    }
    return false
  }
  return {
    owner,
    followers: new Map<string, () => boolean>(),
    key: crypto.randomUUID(),
    state,
    panelTabs,
    restoreTab,
    restoreLayout,
    saveLayout,
    open,
    newTerminal,
    runSavedCommand: (command: CustomCommand) => spawn(cwd, undefined, command, true),
    finishCommand,
    commandClaim: (id: string) => claims.get(id),
    commandPreview: (id: string) => previews.get(id),
    commandReviews,
    runCommand,
    reconcilePanel,
    select,
    close,
    restore,
    disposed,
    cycle,
  }
}

export type RemoteDock = ReturnType<typeof createDock>
const hosts = new WeakMap<object, Map<string, RemoteDock>>()

// Host identities survive reconnects but change when the transport is edited.
export function remoteDock(identity: object, task: string, cwd: string) {
  let docks = hosts.get(identity)
  if (!docks) hosts.set(identity, (docks = new Map()))
  const key = JSON.stringify([task, cwd])
  let dock = docks.get(key)
  if (!dock) docks.set(key, (dock = createDock(task, cwd)))
  return dock
}

export type RemoteTerminalCommand = {type: 'select' | 'close' | 'closeGroup'; id: string} | 'hide' | 'toggle' | 'new' | 'cycle' | 'split' | 'split-down' | 'maximize'

export function remoteTerminalUses(identity: object, ids: readonly string[], path: string) {
  const docks = hosts.get(identity)
  if (!docks) return false
  for (const { owner, state } of docks.values()) {
    if (
      state.panes.some(
        (pane) =>
          !pane.exited &&
          (ids.includes(owner) ||
            insideWorkspace(pane.cwd, path) ||
            insideWorkspace(pane.shell.workingDirectory, path)),
      )
    )
      return true
  }
  return false
}

/** Saved docks can own a remote checkout before they have been reopened. */
const standalone = new Set<readonly DesktopTerminal[]>()
export function trackStandaloneTerminals(rows: readonly DesktopTerminal[]) {
  standalone.add(rows)
  return () => { standalone.delete(rows) }
}

export function remoteSavedTerminalUses(
  storage: Storage,
  transport: string,
  ids: readonly string[],
  path: string,
) {
  for (const rows of standalone) {
    if (rows.some(row => row.remote?.transport === transport && !row.exited &&
        (insideWorkspace(row.cwd, path) || insideWorkspace(row.shell.workingDirectory, path)))) return true
  }
  for (const { scope, parts } of savedTerminalScopes(storage)) {
    if (Array.isArray(parts) && (parts[0] === 'local' || parts[0] === 'external')) {
      if (savedTerminalLayoutUses(storage, scope, ids, path, { transport })) return true
      continue
    }
    if (!Array.isArray(parts) || parts[0] !== transport) continue
    const [, owner, cwd] = parts
    if (parts.length !== 3 || typeof owner !== 'string' || !owner || typeof cwd !== 'string')
      throw new Error('Invalid remote terminal scope')
    // Restoration skips invalid and duplicate pane IDs. Cleanup must still
    // honor the owner and working directory of every saved pane.
    if (savedTerminalLayoutUses(storage, scope, ids, path, { owner, cwd })) return true
  }
  return false
}

export function* savedTerminalScopes(storage: Storage) {
  const prefix = 'goddard.one.terminal-layout.v1:'
  for (let index = 0; index < storage.length; index++) {
    const key = storage.key(index)
    if (!key?.startsWith(prefix)) continue
    let scope: string
    let parts: unknown
    try {
      scope = decodeURIComponent(key.slice(prefix.length))
      parts = JSON.parse(scope)
    } catch {
      continue
    }
    yield { scope, parts }
  }
}

export function hasRemoteDock(identity: object, task: string, cwd: string) {
  return hosts.get(identity)?.has(JSON.stringify([task, cwd])) ?? false
}
