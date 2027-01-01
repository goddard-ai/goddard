import type { GitFileTarget } from './git-file-content'
import { panelDocument, pinnedBossTab, type PanelTab, type PanelTabs } from './panel-tabs'
import type { TaskPanel } from './task-panel'

export type PanelOwner = {
  scope: string
  storageScope: string
  treeScope: string
  task: string
  cwd: string
  local: boolean
}

export function panelTaskEligible(task: {
  incognito?: boolean | null
  boss_managed?: boolean | null
  friend_peer_id?: string | null
  archived_at?: number | null
}) {
  return !task.incognito && !task.boss_managed && !task.friend_peer_id && task.archived_at == null
}

type Entry = 'files' | 'diff' | { side_chat: string } | { terminal: string } | { document: GitFileTarget }
type Layout = {
  visible: boolean
  git_panel_open: boolean
  fullscreen?: { surface: Entry; detail: string | null }
  surfaces: Entry[]
  active_surface?: number
  file?: GitFileTarget
  diff_source?: PanelTab['reviewSource']
}
type Restored = { maximized?: string; tabs: PanelTab[]; selected?: string; mode: TaskPanel | null | undefined }

export function panelLayoutKey(owner: PanelOwner) {
  return 'goddard.one.task-panel.v1:' + JSON.stringify([owner.storageScope, owner.task, owner.cwd])
}

export function panelFileOwner(scope: string, task: string, cwd: string, privateTask: boolean) {
  return JSON.stringify([scope, task, cwd, privateTask])
}

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

// Keep only workspace-relative targets. Never persist arbitrary external
// locations, file contents, caret selections or temporary linked previews.
function fileTarget(value: unknown, cwd: string): GitFileTarget | undefined {
  if (!record(value) || value.linked || (value.root != null && value.root !== cwd)) return
  const { path, source, ref } = value
  if (
    typeof path !== 'string' ||
    /[\\\0]/.test(path) ||
    path.split('/').some((segment) => !segment || segment === '.' || segment === '..')
  )
    return
  if (source === 'worktree') return value.root ? { path, source, root: cwd } : { path, source }
  if (source === 'head') return { path, source }
  if (
    source === 'base' &&
    typeof ref === 'string' &&
    ref &&
    !ref.startsWith('-') &&
    !ref.includes('\0')
  )
    return { path, source, ref }
}

export function encodePanelLayout(
  owner: PanelOwner,
  tabs: PanelTab[],
  selected: string | undefined,
  mode: TaskPanel | null | undefined,
  maximized = false,
) {
  const layout: Layout = {
    visible: mode === 'chooser' || (mode === undefined && !!selected),
    git_panel_open: mode === 'git',
    surfaces: [],
  }
  for (const tab of tabs) {
    if (
      tab.scope !== owner.scope ||
      tab.kind === 'browser' ||
      tab.kind === 'git' ||
      tab.kind === 'employee' ||
      tab.kind === 'employeeFile' ||
      pinnedBossTab(tab) ||
      tab.kind === 'submittedDiff' ||
      tab.kind === 'paste' ||
      tab.kind === 'pullRequest' ||
      tab.kind === 'background' ||
      tab.kind === 'planFile' ||
      tab.kind === 'plan'
    )
      continue
    if (tab.kind === 'sideChat') {
      if (tab.initial || tab.parent.id !== owner.task || tab.parent.incognito) continue
      if (tab.id === selected) layout.active_surface = layout.surfaces.length
      layout.surfaces.push({ side_chat: tab.taskId })
      continue
    }
    if (tab.document) {
      if (tab.file?.owner !== panelFileOwner(owner.treeScope, owner.task, owner.cwd, false))
        continue
      const document = fileTarget(tab.file.target, owner.cwd)
      if (!document) continue
      if (tab.id === selected) layout.active_surface = layout.surfaces.length
      layout.surfaces.push({ document })
      continue
    }
    if (tab.id === selected) layout.active_surface = layout.surfaces.length
    if (tab.kind === 'terminal') layout.surfaces.push({ terminal: tab.id })
    else if (tab.kind === 'review') {
      layout.surfaces.push('diff')
      layout.diff_source = tab.reviewSource
    } else {
      layout.surfaces.push('files')
      if (tab.file?.owner === panelFileOwner(owner.treeScope, owner.task, owner.cwd, false))
        layout.file = fileTarget(tab.file.target, owner.cwd)
    }
  }
  if (maximized && mode === undefined && layout.active_surface !== undefined) {
    const surface = layout.surfaces[layout.active_surface]
    const detail = surface === 'files' ? layout.file?.path
      : record(surface) && 'document' in surface && surface.document.source === 'worktree'
        ? surface.document.path : undefined
    layout.fullscreen = { surface, detail: detail ?? null }
  }
  return JSON.stringify(layout)
}

export function legacyPanelSessions(state: unknown) {
  if (record(state) && state.app_state_version === 1 && record(state.right_panel_sessions))
    return state.right_panel_sessions
}

export function readPanelLayout(
  storage: Pick<Storage, 'getItem'>,
  owner: PanelOwner,
  legacy: Record<string, unknown> | undefined,
  terminalId: (id: string, legacy: boolean) => string | undefined,
  gitEnabled: boolean,
  restoreSideChat?: (id: string) => Extract<PanelTab, { kind: 'sideChat' }> | undefined,
): Restored | null {
  const raw = storage.getItem(panelLayoutKey(owner))
  const value: unknown =
    raw === null ? (owner.local ? legacy?.[owner.task] : undefined) : JSON.parse(raw)
  if (value === undefined) return null
  if (
    !record(value) ||
    (value.surfaces != null && !Array.isArray(value.surfaces)) ||
    (raw !== null &&
      (!Array.isArray(value.surfaces) ||
        typeof value.visible !== 'boolean' ||
        typeof value.git_panel_open !== 'boolean'))
  )
    throw new Error('Invalid saved right panel layout.')
  const tabs: PanelTab[] = []
  const scope = owner.scope
  const seen = new Set<string>()
  let selected: string | undefined
  let maximized: string | undefined
  const target = fileTarget(
    raw === null
      ? { path: value.files_selected_path, source: 'worktree', root: owner.cwd }
      : value.file,
    owner.cwd,
  )
  const surfaces = Array.isArray(value.surfaces) ? value.surfaces : []
  for (const [index, item] of surfaces.entries()) {
    let tab: PanelTab
    if (item === 'diff') {
      tab = { scope, kind: 'review', id: 'review:' + scope }
      const source = value.diff_source
      if (
        source === 'uncommitted' ||
        source === 'staged' ||
        source === 'unstaged' ||
        source === 'branch' ||
        source === 'committed'
      )
        tab.reviewSource = source
    } else if (record(item) && typeof item.side_chat === 'string') {
      const child = restoreSideChat?.(item.side_chat)
      if (!child || child.parent.id !== owner.task || child.parent.incognito ||
        child.taskId !== item.side_chat || child.scope !== scope) continue
      tab = child
    } else if (record(item) && typeof item.terminal === 'string') {
      const id = terminalId(item.terminal, raw === null)
      if (!id || !/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id)) continue
      tab = { scope, kind: 'terminal', id }
    } else if (item === 'files') {
      tab = { scope, kind: 'files', id: 'files:' + scope }
    } else if (
      record(item) &&
      (raw === null ? 'file' in item || 'file_at_ref' in item : 'document' in item)
    ) {
      const entry =
        raw !== null
          ? item.document
          : record(item.file_at_ref)
            ? { path: item.file_at_ref.path, source: 'base', ref: item.file_at_ref.git_ref }
            : { path: item.file, source: 'worktree', root: owner.cwd }
      const file = fileTarget(entry, owner.cwd)
      if (!file) continue
      tab = panelDocument(
        scope,
        panelFileOwner(owner.treeScope, owner.task, owner.cwd, false),
        file,
      )
    } else {
      if (raw !== null) throw new Error('Unknown saved panel surface.')
      continue
    }
    if (index === value.active_surface) {
      selected = tab.id
      const saved = value.fullscreen
      const detail = item === 'files' ? target?.path :
        tab.file?.target.source === 'worktree' ? tab.file.target.path : undefined
      if (value.visible && !value.git_panel_open && record(saved) &&
          JSON.stringify(saved.surface) === JSON.stringify(item) && (saved.detail ?? null) === (detail ?? null))
        maximized = tab.id
    }
    if (seen.has(tab.id)) continue
    seen.add(tab.id)
    tabs.push(tab)
  }
  const files = tabs.find((tab) => tab.kind === 'files' && !tab.document)
  if (files && target) {
    files.label = target.path.split('/').at(-1)
    files.file = { owner: panelFileOwner(owner.treeScope, owner.task, owner.cwd, false), target }
  }
  return {
    tabs,
    selected: selected ?? tabs[0]?.id,
    ...(maximized && { maximized }),
    mode:
      gitEnabled && value.git_panel_open === true
        ? 'git'
        : value.visible !== true
          ? null
          : tabs.length
            ? undefined
            : 'chooser',
  }
}

// An action taken while the host identity was resolving has priority over disk.
export function restorePanelTabs(state: PanelTabs, scope: string, saved: Restored): PanelTabs {
  if (state.tabs.some((tab) => tab.scope === scope)) return state
  return {
    tabs: [...state.tabs, ...saved.tabs],
    selected: saved.selected ? { ...state.selected, [scope]: saved.selected } : state.selected,
  }
}
