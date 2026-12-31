import { terminalRows } from './terminal-sidebar'
import type { PanelTabs } from './panel-tabs'
import type { DesktopTerminal } from './terminal-layout'
import { paneGroup, paneIds, type PaneTree } from './terminal-panes'
import { initialTerminalShell } from './terminal-shell-state'

export type DetachedTerminalReason = 'workspace-changed' | 'task-removed'

type TerminalTask = { id: string; archived_at?: number | null; incognito?: boolean | null }

/** A pin belongs to the group's oldest pane, regardless of split direction.
 * Keep the bridge's original owner until unmount so detaching never reopens a PTY. */
export function detachPinnedTerminals(
  terminals: DesktopTerminal[],
  groups: PaneTree[],
  current: ReadonlyMap<string, TerminalTask>,
  previousPublic: ReadonlySet<string>,
) {
  if (!terminals.some((pane) => pane.pinned && pane.owner)) return terminals
  const detached = new Set<string>()
  for (const { anchor, members } of terminalRows(terminals, groups)) {
    if (!anchor.pinned || !anchor.owner || anchor.remote) continue
    const task = current.get(anchor.owner)
    if (task ? task.incognito || task.archived_at == null : !previousPublic.has(anchor.owner)) continue
    for (const pane of members) {
      if (!pane.owner || pane.remote) continue
      const owner = current.get(pane.owner)
      if (owner ? !owner.incognito : previousPublic.has(pane.owner)) detached.add(pane.id)
    }
  }
  if (!detached.size) return terminals
  return terminals.map((pane) =>
    detached.has(pane.id) ? { ...pane, bridgeOwner: pane.owner, owner: undefined } : pane,
  )
}

/** Keep a running shell at its spawn directory when its task moves or disappears. */
export function reconcileTerminalOwnership<
  T extends { owner?: string; cwd: string; detached?: DetachedTerminalReason },
>(terminals: T[], workspaces: ReadonlyMap<string, string | null>): T[] {
  let changed = false
  const next = terminals.map((terminal) => {
    if (!terminal.owner || terminal.detached) return terminal
    const exists = workspaces.has(terminal.owner)
    const workspace = workspaces.get(terminal.owner)
    const reason = !exists
      ? 'task-removed'
      : workspace && workspace !== terminal.cwd
        ? 'workspace-changed'
        : null
    if (!reason) return terminal
    changed = true
    return { ...terminal, detached: reason as DetachedTerminalReason }
  })
  return changed ? next : terminals
}

/** Only a local workspace-tracking shell known to be unused can be replaced.
 * Explicit launch directories, restored PTYs and command tabs stay put. */
export function movedTerminal(
  pane: DesktopTerminal,
  workspaces: ReadonlyMap<string, string | null>,
  unused: () => boolean,
): DesktopTerminal | undefined {
  const cwd = pane.owner && workspaces.get(pane.owner)
  if (
    !cwd ||
    cwd === pane.cwd ||
    pane.remote ||
    pane.detached ||
    pane.resume ||
    pane.deferred ||
    pane.exited ||
    pane.error ||
    pane.command ||
    pane.commandTerminal ||
    pane.backgroundCommand ||
    pane.commandStartedAt != null ||
    pane.shell.running ||
    pane.shell.initial ||
    pane.shell.lastExit != null ||
    (pane.launchDirectory && pane.launchDirectory !== pane.cwd) ||
    !unused()
  )
    return
  return {
    ...pane,
    id: crypto.randomUUID(),
    cwd,
    launchDirectory: cwd,
    title: 'Terminal',
    shell: initialTerminalShell(cwd, false),
    scrollbackId: undefined,
    legacyScrollbackId: undefined,
  }
}

// Keep the geometry of each set of siblings when used panes stay behind.
export function movePaneGroups(groups: PaneTree[], moved: ReadonlyMap<string, DesktopTerminal>) {
  const result: PaneTree[] = []
  function project(tree: PaneTree, destination?: string): PaneTree | null {
    if (typeof tree === 'string') {
      const replacement = moved.get(tree)
      return replacement?.cwd === destination ? (replacement?.id ?? tree) : null
    }
    const first = project(tree.first, destination)
    const second = project(tree.second, destination)
    return first && second ? { ...tree, first, second } : (first ?? second)
  }
  for (const group of groups) {
    const targets = new Set(paneIds(group).map((id) => moved.get(id)?.cwd))
    for (const target of targets) {
      const tree = project(group, target)
      if (tree && typeof tree !== 'string') result.push(tree)
    }
  }
  return result
}

export function moveTaskTerminalSelection(
  current: Record<string, string>,
  groups: PaneTree[],
  moved: ReadonlyMap<string, DesktopTerminal>,
) {
  const next = { ...current }
  // Sidebar anchors follow creation order, which can differ from split order.
  for (const [owner, id] of Object.entries(current)) {
    const members = paneIds(paneGroup(groups, id))
    for (const [old, replacement] of moved) {
      if (replacement.owner === owner && members.includes(old)) {
        next[owner] = replacement.id
        break
      }
    }
  }
  return next
}

export function moveTerminalTabs(
  current: PanelTabs,
  moved: ReadonlyMap<string, DesktopTerminal>,
): PanelTabs {
  const selected = { ...current.selected }
  const tabs = current.tabs.map((tab) => {
    if (tab.kind !== 'terminal') return tab
    const members = (tab.members ?? [tab.id]).flatMap((id) => {
      const replacement = moved.get(id)
      return replacement && tab.scope === 'task:' + replacement.owner ? [replacement.id] : []
    })
    const id = members[0]
    if (!id) return tab
    if (selected[tab.scope] === tab.id) selected[tab.scope] = id
    return { ...tab, id, members }
  })
  return { ...current, tabs, selected }
}
