import { paneIds, taskPaneLimit, type PaneTree } from './terminal-panes'

export { sidebarAge as terminalSidebarAge } from './sidebar-age'

type Member = {
  id: string
  pinned?: boolean
  unreadCompletion?: boolean
  shell: { running: boolean; lastExit: number | null }
}

// Creation order determines the anchor even if a newer pane splits the
// leftmost cell, placing it before an older sibling in the layout tree.
export function terminalRows<T extends Member>(items: T[], groups: PaneTree[]) {
  const membership = new Map<string, string>()
  for (const group of groups) {
    const ids = paneIds(group)
    for (const id of ids) membership.set(id, ids[0])
  }
  const grouped = new Map<string, T[]>()
  for (const item of items) {
    const key = membership.get(item.id) ?? item.id
    const row = grouped.get(key)
    if (row) row.push(item)
    else grouped.set(key, [item])
  }
  return [...grouped.values()]
    .map((members) => {
      const anchor = members[0]
      const failed = members.find(
        (item) => item.shell.lastExit != null && item.shell.lastExit !== 0,
      )
      return {
        anchor,
        members,
        running: members.some((item) => item.shell.running),
        lastExit: failed?.shell.lastExit ?? anchor.shell.lastExit,
        unread:
          members.some((item) => item.unreadCompletion) &&
          members.some((item) => item.shell.lastExit === 0),
      }
    })
    .sort((a, b) => Number(!!b.anchor.pinned) - Number(!!a.anchor.pinned))
}

type TaskPane = {
  id: string
  owner?: string
  cwd: string
  detached?: unknown
  exited?: boolean
  legacyScrollbackId?: string
}

export function terminalSelection<T extends TaskPane>(
  groups: readonly { anchor: T; members: T[] }[],
  pane: T,
) {
  const group = groups.find(({ members }) => members.some((item) => item.id === pane.id))
  const anchor = group?.anchor ?? pane
  const task =
    !anchor.detached && (group?.members.length ?? 1) <= taskPaneLimit ? anchor.owner : undefined
  return { anchor, task, focus: pane.id }
}

// Merging panes preserves each PTY's owner. Only the destination anchor
// decides which task can display the group as a tab.
export function taskTerminalPanel<T extends TaskPane>(
  groups: readonly { anchor: T; members: T[] }[],
  task: string | null | undefined,
  cwd: string | null | undefined,
) {
  const owned = groups.filter(
    ({ anchor }) => task && anchor.owner === task && !anchor.detached && anchor.cwd === cwd,
  )
  const rows = owned.filter(({ members }) => members.length <= taskPaneLimit)
  const anchors = new Map(owned.map(({ anchor }) => [anchor.id, anchor]))
  const tabs = new Map(rows.map(({ anchor }) => [anchor.id, anchor]))
  function restore(id: string, legacy: boolean) {
    return rows.find(
      ({ anchor, members }) =>
        !anchor.exited &&
        members.some(
          (member) => !member.exited && (legacy ? member.legacyScrollbackId : member.id) === id,
        ),
    )?.anchor.id
  }
  return { rows, anchors, tabs, restore }
}

/** Preserve the destination anchor even when the incoming group is older. */
export function moveTerminalGroupAfter<T extends Member>(
  items: T[],
  incoming: readonly string[],
  target: readonly string[],
) {
  const moved = new Set(incoming)
  const targetIds = new Set(target)
  const selected = items.filter((item) => moved.has(item.id))
  const rest = items.filter((item) => !moved.has(item.id))
  const lastTarget = rest.findLastIndex((item) => targetIds.has(item.id))
  if (selected.length !== moved.size || lastTarget < 0) return items
  return [...rest.slice(0, lastTarget + 1), ...selected, ...rest.slice(lastTarget + 1)]
}

export function withoutTerminal<T extends Member>(
  items: T[],
  members: T[],
  removed: readonly string[],
) {
  const remaining = items.filter((item) => !removed.includes(item.id))
  const anchor = members[0]
  const next = members.find((item) => !removed.includes(item.id))
  if (!anchor || !next || anchor === next) return remaining
  const promoted = remaining.filter((item) => item !== next)
  promoted.splice(items.indexOf(anchor), 0, anchor.pinned ? { ...next, pinned: true } : next)
  return promoted
}

// A single-pane close follows its PTY. A group confirmation covers only the
// exact members listed when the confirmation opened.
export function confirmedTerminalRow<T extends Member>(
  rows: readonly { members: T[] }[],
  ids: readonly string[],
) {
  const row = rows.find((entry) => entry.members.some((item) => item.id === ids[0]))
  if (!row) return
  if (ids.length === 1) return row
  if (row.members.length === ids.length && row.members.every((item) => ids.includes(item.id)))
    return row
}

export function confirmedClosingPanes<T extends Member & { closing?: boolean }>(
  panes: T[],
  groups: PaneTree[],
  ids: string[],
) {
  const row = confirmedTerminalRow(terminalRows(panes, groups), ids)
  if (!row) return
  const targets = row.members.filter((pane) => ids.includes(pane.id))
  if (targets.some((pane) => pane.closing)) return
  return targets
}

type DragRow = { anchor: { id: string }; members: readonly { id: string }[] }

export function sameDragGroup(row: DragRow | undefined, ids: readonly string[]) {
  return !!row && row.members.length === ids.length &&
    row.members.every((member, index) => member.id === ids[index])
}

// Keep pane IDs in the snapshot, never the shell objects. A shell may exit
// while a drag is previewing a different terminal.
export function captureTerminalPreview(
  rows: readonly DragRow[],
  state: { selected: string | null; dock: string | null; zoom: string | null; focus: string | null },
) {
  function group(id: string | null) {
    const row = id && rows.find(row => row.members.some(member => member.id === id))
    return row ? row.members.map(member => member.id) : []
  }
  return { ...state, selectedGroup: group(state.selected), dockGroup: group(state.dock) }
}

export function restoreTerminalPreview(
  rows: readonly DragRow[],
  snapshot: ReturnType<typeof captureTerminalPreview>,
) {
  const live = new Map(rows.flatMap(row => row.members.map(member => [member.id, row] as const)))
  function survivor(id: string | null, group: string[]) {
    if (id && live.has(id)) return id
    return group.find(member => live.has(member)) ?? null
  }
  const selected = survivor(snapshot.selected, snapshot.selectedGroup)
  const dock = survivor(snapshot.dock, snapshot.dockGroup)
  const active = selected ?? dock
  const row = active ? live.get(active) : undefined
  const { zoom, focus } = snapshot
  return {
    selected,
    dock,
    zoom: selected && row && row.members.length > 1 && zoom && live.get(zoom) === row ? zoom : null,
    focus: focus && live.has(focus) && (!row || live.get(focus) === row) ? focus : active,
  }
}
