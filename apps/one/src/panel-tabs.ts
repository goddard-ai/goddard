import type { WorkspaceReviewSource } from './workspace-review-data'
import type { GitFileTarget } from './git-file-content'
import type { PanelChoice } from './task-panel'

export type SavedReviewSource = Exclude<WorkspaceReviewSource, object>
export type PanelTab = {
  id: string
  scope: string
  label?: string
  members?: string[]
  reviewSource?: SavedReviewSource
  file?: { owner: string; target: GitFileTarget }
} & ({ kind: 'browser'; url: string } | { kind: Exclude<PanelChoice, 'browser'> })

export type PanelTabs = { tabs: PanelTab[]; selected: Record<string, string> }

export function openPanelTab(state: PanelTabs, tab: PanelTab): PanelTabs {
  const existing = state.tabs.find((item) => item.scope === tab.scope && item.id === tab.id)
  if (existing && state.selected[tab.scope] === tab.id) return state
  return {
    tabs: existing ? state.tabs : [...state.tabs, tab],
    selected: { ...state.selected, [tab.scope]: tab.id },
  }
}

export function labelPanelTab(state: PanelTabs, id: string, label: string): PanelTabs {
  const current = state.tabs.find((tab) => tab.id === id)
  if (!current || current.label === label) return state
  return { ...state, tabs: state.tabs.map((tab) => (tab === current ? { ...tab, label } : tab)) }
}

export function closePanelTab(state: PanelTabs, tab: PanelTab): PanelTabs {
  const siblings = state.tabs.filter((item) => item.scope === tab.scope)
  const index = siblings.findIndex((item) => item.id === tab.id)
  if (index < 0) return state
  const tabs = state.tabs.filter((item) => item !== siblings[index])
  if (state.selected[tab.scope] !== tab.id) return { ...state, tabs }
  const next = siblings[index - 1] ?? siblings[index + 1]
  const selected = { ...state.selected }
  if (next) selected[tab.scope] = next.id
  else delete selected[tab.scope]
  return { tabs, selected }
}

export function rememberPanelSource(
  state: PanelTabs,
  id: string,
  source: SavedReviewSource,
): PanelTabs {
  const tab = state.tabs.find((item) => item.kind === 'review' && item.id === id)
  if (!tab || tab.reviewSource === source) return state
  return {
    ...state,
    tabs: state.tabs.map((item) => (item === tab ? { ...item, reviewSource: source } : item)),
  }
}

export function rememberPanelFile(
  state: PanelTabs,
  id: string,
  owner: string,
  target: GitFileTarget | null,
): PanelTabs {
  const tab = state.tabs.find((item) => item.kind === 'files' && item.id === id)
  if (!tab || (!target && !tab.file) || (tab.file?.owner === owner && tab.file.target === target))
    return state
  const label = target?.path.split('/').pop() || 'Files'
  return {
    ...state,
    tabs: state.tabs.map((item) =>
      item === tab ? { ...item, label, file: target ? { owner, target } : undefined } : item,
    ),
  }
}

export function panelFile(tab: PanelTab | undefined, owner: string) {
  return tab?.kind === 'files' && tab.file?.owner === owner ? tab.file.target : null
}

export type TerminalTab = { id: string; label: string; members: string[] }

// A split group is one tab. The group anchor can change on close or reordering.
export function syncTerminalTabs(
  state: PanelTabs,
  scope: string,
  rows: TerminalTab[],
  selected: string | null,
) {
  const remaining = new Map(rows.map((row) => [row.id, row]))
  const previous = state.tabs.filter((tab) => tab.scope === scope && tab.kind === 'terminal')
  const anchors = new Set(previous.map((tab) => tab.id))
  let result = state
  let selectedGroup: string | undefined
  for (const tab of previous) {
    // Prefer an existing anchor on merge. If an anchor exits, keep its surviving
    // split in place instead of appending a new tab at the end of the strip.
    const row =
      remaining.get(tab.id) ??
      rows.find(
        (item) =>
          remaining.has(item.id) &&
          !anchors.has(item.id) &&
          item.members.some((id) => id === tab.id || tab.members?.includes(id)),
      )
    if (!row) {
      if (state.selected[scope] === tab.id)
        selectedGroup = rows.find((item) => item.members.includes(tab.id))?.id
      result = closePanelTab(result, tab)
      continue
    }
    remaining.delete(row.id)
    if (
      tab.id === row.id &&
      tab.label === row.label &&
      tab.members?.length === row.members.length &&
      tab.members.every((member, index) => member === row.members[index])
    )
      continue
    result = {
      tabs: result.tabs.map((item) => (item === tab ? { ...tab, ...row } : item)),
      selected:
        result.selected[scope] === tab.id
          ? { ...result.selected, [scope]: row.id }
          : result.selected,
    }
  }
  for (const row of remaining.values()) {
    result = { ...result, tabs: [...result.tabs, { ...row, scope, kind: 'terminal' }] }
  }
  const active =
    rows.find((item) => selected && item.members.includes(selected))?.id ?? selectedGroup
  if (active && result.selected[scope] !== active) {
    result = { ...result, selected: { ...result.selected, [scope]: active } }
  }
  return result
}
