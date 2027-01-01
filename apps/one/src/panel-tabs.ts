import type { SentPaste } from './sent-paste'
import type { Submission } from './boss-commits'
import { workId, type WorkItem } from './background-work'
import type { TaskPullRequestTab } from './task-pull-request-tab'
import type { PlanLocation } from './plan-links'
import type { AgentSession, CustomCommandIcon, MessageAttachment, WakuClient } from '@waku/client'
import type { WorkspaceReviewSource } from './workspace-review-data'
import type { FileEditorScope } from './git-file-editors'
import type { GitFileTarget } from './git-file-content'
import type { PanelChoice } from './task-panel'

export type SavedReviewSource = Exclude<WorkspaceReviewSource, object>
export type DraftPaste = { revision: string; text: string }
export type ComposerPaste = MessageAttachment | DraftPaste
export type PastedTextTab = {
  id: string
  scope: string
  kind: 'paste'
  client: WakuClient
  source: ComposerPaste | SentPaste
  current: () => boolean
  restoreFocus: () => void
}

export type GitTabDraft = { owner: string; branch: string; message: string }

// The daemon's branch can change independently of the task metadata. Keep
// the edit in memory, but only offer it on the checkout where it was typed.
export function gitTabMessage(draft: GitTabDraft, owner: string, branch: string | undefined) {
  return draft.owner === owner && draft.branch === branch ? draft.message : null
}

export type PanelTab = {
  id: string
  scope: string
  label?: string
  members?: string[]
  originalAnchor?: string
  commandIcon?: CustomCommandIcon
  reviewSource?: SavedReviewSource
  document?: boolean
  file?: { owner: string; target: GitFileTarget }
} & (
  | { kind: 'employeeFile'; checkout: string; editor: FileEditorScope; file: { owner: string; target: GitFileTarget } }
  | { kind: 'sideChat'; initial?: AgentSession; opening?: {version: number}; taskId: string; parent: Pick<AgentSession, 'id' | 'project_id' | 'incognito'>; daemon: string; visit: string; focus: boolean; messageId?: string }
  | { kind: 'employee'; taskId: string; messageId?: string; visit: string }
  | { kind: 'bossGoals' }
  | { kind: 'bossResources' }
  | { kind: 'bossCommits' }
  | { kind: 'submittedDiff'; row: Submission }
  | { kind: 'plan'; path: string; location?: PlanLocation }
  | { kind: 'planFile'; path: string; plan: string; location?: PlanLocation }
  | { kind: 'background'; workId: string; runtimeId: string }
  | TaskPullRequestTab
  | PastedTextTab
  | { kind: 'git'; draft: { current: GitTabDraft | null } }
  | { kind: 'browser'; url: string }
  | { kind: Exclude<PanelChoice, 'browser'> }
)

export type PanelTabs = { tabs: PanelTab[]; selected: Record<string, string> }

export function gitPanelTab(scope: string): Extract<PanelTab, { kind: 'git' }> {
  return { scope, id: 'git:' + scope, kind: 'git', draft: { current: null } }
}

export function openPanelTab(state: PanelTabs, tab: PanelTab): PanelTabs {
  const existing = state.tabs.find((item) => item.scope === tab.scope && item.id === tab.id)
  if (existing && state.selected[tab.scope] === tab.id) return state
  return {
    tabs: existing ? state.tabs : [...state.tabs, tab],
    selected: { ...state.selected, [tab.scope]: tab.id },
  }
}

function samePaste(a: PastedTextTab['source'], b: PastedTextTab['source']) {
  if ('revision' in a || 'revision' in b)
    return 'revision' in a && 'revision' in b && a.revision === b.revision
  if ('messageId' in a)
    return 'messageId' in b && a.messageId === b.messageId && a.index === b.index && a.text === b.text
  return !('messageId' in b) && a.path === b.path && a.blob_reference === b.blob_reference
}

export function openPastedTab(state: PanelTabs, tab: PastedTextTab): PanelTabs {
  if (!tab.current()) return state
  const match = state.tabs.find(
    (item) =>
      item.kind === 'paste' &&
      item.scope === tab.scope &&
      item.current() &&
      item.client === tab.client &&
      samePaste(item.source, tab.source),
  )
  if (match?.kind !== 'paste') return openPanelTab(state, tab)
  return {
    tabs: state.tabs.map((item) =>
      item === match ? { ...tab, id: match.id, source: match.source } : item,
    ),
    selected: { ...state.selected, [tab.scope]: match.id },
  }
}

export function dropStalePastes(state: PanelTabs): PanelTabs {
  return state.tabs.reduce(
    (result, tab) => (tab.kind === 'paste' && !tab.current() ? closePanelTab(result, tab) : result),
    state,
  )
}

export function labelPanelTab(state: PanelTabs, id: string, label: string): PanelTabs {
  const current = state.tabs.find((tab) => tab.id === id)
  if (!current || current.label === label) return state
  return { ...state, tabs: state.tabs.map((tab) => (tab === current ? { ...tab, label } : tab)) }
}

export function openPlanFile(
  state: PanelTabs,
  scope: string,
  plan: string,
  path: string,
  location?: PlanLocation,
): PanelTabs {
  const pinned = state.tabs.find((tab) => tab.scope === scope && tab.kind === 'plan')
  if (pinned?.kind !== 'plan' || pinned.path !== plan) return state
  const tab: PanelTab =
    plan === path
      ? pinned
      : {
          scope,
          plan,
          path,
          kind: 'planFile',
          id: JSON.stringify(['planFile', scope, path]),
          label: path.split('/').pop() || path,
        }
  const next = openPanelTab(state, tab)
  return {
    ...next,
    tabs: next.tabs.map((item) => (item.id === tab.id ? { ...tab, location } : item)),
  }
}

// A plan belongs to the session. Only the owning session can remove it.
export function syncPlanTab(
  state: PanelTabs,
  scope: string,
  path: string | null,
  ready: boolean,
): PanelTabs {
  const current = state.tabs.find((tab) => tab.scope === scope && tab.kind === 'plan')
  if (current?.kind === 'plan' && current.path === path) return state
  for (const tab of state.tabs) {
    if (tab.scope === scope && tab.kind === 'planFile') state = removePanelTab(state, tab)
  }
  if (current) state = removePanelTab(state, current)
  if (!path || !ready) return state
  const tab: PanelTab = {
    scope,
    kind: 'plan',
    id: 'plan:' + scope,
    path,
    label: path.split('/').pop() || path,
  }
  return {
    tabs: [tab, ...state.tabs],
    selected: state.tabs.some((item) => item.scope === scope)
      ? state.selected
      : { ...state.selected, [scope]: tab.id },
  }
}

export function pinnedBossTab(tab: PanelTab) {
  return tab.kind === 'bossGoals' || tab.kind === 'bossResources' || tab.kind === 'bossCommits'
}

export function closePanelTab(state: PanelTabs, tab: PanelTab): PanelTabs {
  if (tab.kind === 'plan' || pinnedBossTab(tab)) return state
  return removePanelTab(state, tab)
}

export function removePanelTab(state: PanelTabs, tab: PanelTab): PanelTabs {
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

export function panelDocument(scope: string, owner: string, target: GitFileTarget): PanelTab {
  const name = target.path.split('/').pop() || target.path
  const ref = target.source === 'head' ? 'HEAD' : target.ref
  return {
    scope,
    kind: 'files',
    document: true,
    id:
      'file:' +
      JSON.stringify([
        scope,
        owner,
        target.path,
        target.source,
        target.root,
        target.ref,
        !!target.linked,
      ]),
    label: ref ? name + ' (' + ref + ')' : name,
    file: { owner, target },
  }
}

// Finder results go first. A matching Files selection owns its existing spot.
export function openPanelDocument(
  state: PanelTabs,
  scope: string,
  owner: string,
  target: GitFileTarget,
  finder: boolean,
): PanelTabs {
  const next = panelDocument(scope, owner, target)
  const match =
    (finder &&
      state.tabs.find(
        (tab) =>
          tab.scope === scope &&
          !tab.document &&
          tab.file?.owner === owner &&
          panelDocument(scope, owner, tab.file.target).id === next.id,
      )) ||
    state.tabs.find((tab) => tab.id === next.id)
  if (match) {
    return {
      tabs: state.tabs.map((tab) => (tab.kind === 'files' && tab === match ? { ...tab, file: next.file } : tab)),
      selected: { ...state.selected, [scope]: match.id },
    }
  }
  return {
    tabs: finder ? [next, ...state.tabs] : [...state.tabs, next],
    selected: { ...state.selected, [scope]: next.id },
  }
}

export function rememberPanelFile(
  state: PanelTabs,
  id: string,
  owner: string,
  target: GitFileTarget | null,
  dirty = false,
): PanelTabs {
  const tab = state.tabs.find((item) => item.kind === 'files' && item.id === id)
  if (!tab || (!target && !tab.file) || (tab.file?.owner === owner && tab.file.target === target))
    return state
  const protect =
    dirty &&
    target &&
    tab.file &&
    panelDocument(tab.scope, tab.file.owner, tab.file.target).id !==
      panelDocument(tab.scope, owner, target).id
  if (target && (tab.document || protect || target.source !== 'worktree')) {
    if (state.selected[tab.scope] !== id) return state
    const next = panelDocument(tab.scope, owner, target)
    const replace =
      tab.document &&
      tab.file?.target.source === 'worktree' &&
      !dirty &&
      target.source === 'worktree' &&
      tab.file.owner === owner
    if (!replace) return openPanelDocument(state, tab.scope, owner, target, false)
    const existing = state.tabs.find((item) => item.id === next.id)
    const tabs = existing
      ? state.tabs
          .filter((item) => item !== tab || item === existing)
          .map((item) => (item === existing ? next : item))
      : state.tabs.map((item) => (item === tab ? next : item))
    return { tabs, selected: { ...state.selected, [tab.scope]: next.id } }
  }
  const label = target?.path.split('/').pop() || 'Files'
  return {
    ...state,
    tabs: state.tabs.map((item) =>
      item.kind === 'files' && item === tab ? { ...item, label, file: target ? { owner, target } : undefined } : item,
    ),
  }
}

export function panelFile(tab: PanelTab | undefined, owner: string) {
  return tab?.kind === 'files' && tab.file?.owner === owner ? tab.file.target : null
}

export type TerminalTab = { id: string; label: string; members: string[]; commandIcon?: CustomCommandIcon }

// The shell used to address a split can change while the tab stays mounted.
// Only the live anchor belongs in terminal commands and persisted layouts.
export function panelTabKey(tab: PanelTab) {
  return tab.kind === 'terminal' ? tab.originalAnchor ?? tab.id : tab.id
}

export function syncTerminalTabs(
  state: PanelTabs,
  scope: string,
  rows: TerminalTab[],
  selected: string | null,
  restoring = false,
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
      // Saved tabs have only an ID until their remote transport resolves.
      // A tab that already had live members can still be closed during recovery.
      if (restoring && !tab.members) continue
      if (state.selected[scope] === tab.id)
        selectedGroup = rows.find((item) => item.members.includes(tab.id))?.id
      result = closePanelTab(result, tab)
      continue
    }
    remaining.delete(row.id)
    if (
      tab.id === row.id &&
      tab.label === row.label &&
      tab.commandIcon === row.commandIcon &&
      tab.members?.length === row.members.length &&
      tab.members.every((member, index) => member === row.members[index])
    )
      continue
    const replacement = { ...tab, commandIcon: undefined, ...row }
    if (row.id !== tab.id) {
      // A merge keeps its destination's identity. Only a surviving pane
      // taking over after its anchor exits continues the old tab.
      replacement.originalAnchor = tab.members?.includes(row.id) && !row.members.includes(tab.id)
        ? panelTabKey(tab) : undefined
    }
    result = {
      tabs: result.tabs.map(item => item === tab ? replacement : item),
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

export function backgroundTab(scope: string, runtimeId: string, item: WorkItem): PanelTab {
  const key = workId(item.key)
  return {
    kind: 'background',
    scope,
    id: JSON.stringify(['background', scope, runtimeId, key]),
    label: item.title,
    workId: key,
    runtimeId,
  }
}

export function expandBackgroundTab(state: PanelTabs, active: PanelTab, item: WorkItem): PanelTabs {
  if (active.kind !== 'background' || state.selected[active.scope] !== active.id) return state
  const next = backgroundTab(active.scope, active.runtimeId, item)
  if (state.tabs.some((tab) => tab.id === next.id)) return openPanelTab(state, next)
  return {
    tabs: state.tabs.map((tab) => (tab.id === active.id ? next : tab)),
    selected: { ...state.selected, [active.scope]: next.id },
  }
}

export function ensureBossTabs(
  state: PanelTabs,
  scope: string,
  goals: string,
  resources: string,
  commits: string,
): PanelTabs {
  const pinned: PanelTab[] = [
    { kind: 'bossGoals', id: 'bossGoals:' + scope, scope, label: goals },
    { kind: 'bossResources', id: 'bossResources:' + scope, scope, label: resources },
    { kind: 'bossCommits', id: 'bossCommits:' + scope, scope, label: commits },
  ]
  const current = state.tabs.filter((tab) => tab.scope === scope)
  if (
    pinned.every(
      (tab, index) => current[index]?.kind === tab.kind && current[index]?.label === tab.label,
    )
  )
    return state
  const other = state.tabs.filter(
    (tab) => tab.scope !== scope || !pinnedBossTab(tab),
  )
  return { ...state, tabs: [...pinned, ...other] }
}

export function openSubmittedDiff(state: PanelTabs, scope: string, row: Submission): PanelTabs {
  if (!row.owner.current() || !state.tabs.some(tab => tab.scope === scope && tab.kind === 'bossCommits'))
    return state
  const id = 'submittedDiff:' + scope
  const tab: PanelTab = { id, scope, kind: 'submittedDiff', label: 'Review', row }
  const tabs = state.tabs.some(item => item.id === id)
    ? state.tabs.map(item => item.id === id ? tab : item)
    : [...state.tabs, tab]
  return { tabs, selected: { ...state.selected, [scope]: id } }
}
