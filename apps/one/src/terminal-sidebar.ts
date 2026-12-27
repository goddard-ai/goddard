import { paneIds, type PaneTree } from './terminal-panes'

export function terminalSidebarAge(startedAt: number | undefined, now: number) {
  if (startedAt === undefined) return null
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000))
  if (seconds < 60) return 'just now'
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`
  return `${Math.floor(seconds / 86400)}d`
}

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
