import type { TranscriptWindow } from '@waku/client'
import type { PresentedRow } from './transcript-tail'
import type { TranscriptRow } from './transcript-rows'

export type TurnDirection = 'previous-turn' | 'next-turn'
export type TurnNavigation = {
  owner: string
  handle: {
    current: {
      owner: string
      move: (direction: TurnDirection) => void
      findStart: (matches: readonly SearchHit[]) => number
    } | null
  }
}

type SearchHit = { entryId: string }

// Compare display positions only on the first reveal. Persisted positions
// collapse to "tail" while following new output and lose the first row.
export function firstTranscriptMatch(
  matches: readonly SearchHit[],
  rows: readonly PresentedRow[],
  source: readonly TranscriptRow[],
  owners: ReadonlyMap<string, string>,
  first: number,
) {
  if (first <= 0 || first >= rows.length || matches.length < 2) return 0
  const visible = new Map(rows.map((row, index) => [row.key, index]))
  const candidates = new Set<string>()
  for (const row of source) {
    const owner = owners.get(row.key)
    const index = visible.get(row.key) ?? (owner ? visible.get('fold-' + owner) : undefined)
    if (index == null || index < first) continue
    if (row.kind === 'message') candidates.add(row.message.id)
    if (row.kind === 'activity-group')
      for (const item of row.items) candidates.add(item.activity.id)
  }
  return Math.max(
    0,
    matches.findIndex((match) => candidates.has(match.entryId)),
  )
}

export function transcriptFindStart(
  navigation: TurnNavigation | undefined,
  matches: readonly SearchHit[],
) {
  const binding = navigation?.handle.current
  return binding && binding.owner === navigation?.owner ? binding.findStart(matches) : 0
}

type Target =
  { kind: 'row'; index: number } | { kind: 'around'; messageId: string } | { kind: 'tail' }

// Resolve only on a key press. Prompt IDs, unlike row indices, survive folding
// and paging. Multiple user prompts in one provider turn are separate stops.
export function turnDestination(
  direction: TurnDirection,
  rows: readonly PresentedRow[],
  source: readonly TranscriptRow[],
  page: TranscriptWindow | undefined,
  first: number,
  offset: number,
): Target | null {
  const previous = direction === 'previous-turn'
  if (page && (page.hasMoreBefore || page.hasMoreAfter) && !page.navigation)
    return previous ? null : { kind: 'tail' }

  const prompts = new Set<string>()
  for (const row of source)
    if (row.kind === 'message' && row.message.role === 'user' && !row.message.hidden)
      prompts.add(row.message.id)

  let earliest: number | undefined
  let before: number | undefined
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index]!
    if (row.kind !== 'message' || !prompts.has(row.message.id)) continue
    earliest ??= index
    if (index > first) {
      if (!previous) return { kind: 'row', index }
      break
    }
    if (index < first || offset > 0) before = index
  }
  if (previous && before !== undefined) return { kind: 'row', index: before }

  if (page?.navigation) {
    // The window can start or end inside a reply, with no prompt in view.
    // messageBase counts hidden messages too. Never infer it from visible rows.
    if (previous && page.hasMoreBefore) {
      const entry = page.navigation.findLast((item) => item.messageIndex < page.messageBase)
      if (entry) return { kind: 'around', messageId: entry.messageId }
    } else if (!previous && page.hasMoreAfter) {
      let end = page.messageBase
      for (const entry of page.entries) if (entry.data.kind === 'message') end++
      const entry = page.navigation.find((item) => item.messageIndex >= end)
      if (entry) return { kind: 'around', messageId: entry.messageId }
    }
  }
  if (!previous) return { kind: 'tail' }
  return earliest === undefined ? null : { kind: 'row', index: earliest }
}
