export type DesktopLocation =
  | { kind: 'task' | 'terminal'; id: string }
  | { kind: 'remote'; id: string; hostId: string; identity: object }

export function sameDesktopLocation(first: DesktopLocation, second: DesktopLocation) {
  return first.kind === second.kind && first.id === second.id &&
    (first.kind !== 'remote' || (second.kind === 'remote' &&
      first.hostId === second.hostId && first.identity === second.identity))
}

export function createDesktopNavigationHistory(limit = 100) {
  let entries: DesktopLocation[] = []
  let index = -1
  let pending: number | null = null

  function target(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
    for (let next = index + direction; next >= 0 && next < entries.length; next += direction) {
      if (exists(entries[next]!)) return next
    }
    return null
  }

  return {
    visit(entry: DesktopLocation) {
      const expected = pending
      pending = null
      if (expected !== null && sameDesktopLocation(entry, entries[expected]!)) {
        index = expected
        return
      }
      if (index >= 0 && sameDesktopLocation(entry, entries[index]!)) return
      entries = [...entries.slice(0, index + 1), entry].slice(-limit)
      index = entries.length - 1
    },
    canMove(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
      return pending === null && target(direction, exists) !== null
    },
    begin(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
      if (pending !== null) return null
      pending = target(direction, exists)
      return pending === null ? null : entries[pending]!
    },
    cancel(entry: DesktopLocation) {
      if (pending !== null && entries[pending] === entry) pending = null
    },
  }
}
