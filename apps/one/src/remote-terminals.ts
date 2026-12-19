import { proxy } from 'onyxia/valtio'
import {
  paneGroup,
  paneIds,
  paneLimit,
  removePane,
  splitPane,
  type PaneTree,
} from './terminal-panes'
import type { TerminalShellState } from './terminal-shell-state'

type Pane = {
  id: string
  cwd: string
  title: string
  closing: boolean
  started: boolean
  exited: boolean
  error: string | null
  shell: TerminalShellState
}

function createDock(cwd: string) {
  const state = proxy({
    panes: [] as Pane[],
    groups: [] as PaneTree[],
    selected: '',
    zoom: '',
    visible: false,
    focus: 0,
  })
  function select(id: string) {
    state.selected = id
    state.zoom = ''
    state.visible = !!id
    state.focus++
  }
  function open(source?: string, down = false) {
    const parent = state.panes.find((item) => item.id === source)
    if (source && (!parent || paneIds(paneGroup(state.groups, source)).length >= paneLimit)) return
    const directory = parent?.shell.workingDirectory || cwd
    const id = crypto.randomUUID()
    state.panes.push({
      id,
      cwd: directory,
      title: 'Terminal',
      closing: false,
      started: false,
      exited: false,
      error: null,
      shell: { workingDirectory: directory, running: false, lastExit: null },
    })
    if (source) state.groups = splitPane(state.groups, source, id, down)
    select(id)
  }
  function close(id: string) {
    const remaining = paneIds(paneGroup(state.groups, id)).find((item) => item !== id)
    state.groups = removePane(state.groups, id)
    state.panes = state.panes.filter((item) => item.id !== id)
    if (state.selected === id || state.zoom === id)
      select(remaining ?? state.panes.at(-1)?.id ?? '')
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
    if (!state.panes.length) return open()
    const index = state.panes.findIndex((item) => item.id === state.selected)
    select(state.panes[(index + 1) % state.panes.length]!.id)
  }
  return { key: crypto.randomUUID(), state, open, select, close, disposed, cycle }
}

export type RemoteDock = ReturnType<typeof createDock>
const hosts = new WeakMap<object, Map<string, RemoteDock>>()

// Host identities survive reconnects but change when the transport is edited.
export function remoteDock(identity: object, task: string, cwd: string) {
  let docks = hosts.get(identity)
  if (!docks) hosts.set(identity, (docks = new Map()))
  const key = JSON.stringify([task, cwd])
  let dock = docks.get(key)
  if (!dock) docks.set(key, (dock = createDock(cwd)))
  return dock
}

export type RemoteTerminalCommand = 'toggle' | 'new' | 'cycle'
