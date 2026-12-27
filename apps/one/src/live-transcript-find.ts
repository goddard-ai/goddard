import { transcriptMatchLimit } from './transcript-find-pages'
import type { TranscriptPayloadField } from '@waku/client'
import type { LiveTranscript } from './live-transcript'
import { liveTranscriptRows } from './transcript-rows'
import { utf8Length } from './utf8'

export type FindMatch = {
  entryId: string
  field?: TranscriptPayloadField
  offset?: number
  len?: number
  seq?: number
  live?: { rowKey: string; activityId?: string }
}
type Coverage = { entryId: string; field: TranscriptPayloadField; bytes: number; complete: boolean }
export type LiveFindSnapshot = { matches: FindMatch[]; coverage: Coverage[]; complete: boolean }

const CHUNK = 64 * 1024
export function foldTranscriptAscii(text: string) {
  return text.replace(/[A-Z]/g, (letter) => letter.toLowerCase())
}

/** Search mutable and not-yet-persisted visible fields without blocking on long output. */
export async function findLiveTranscript(
  live: LiveTranscript,
  query: string,
  active: () => boolean,
): Promise<LiveFindSnapshot | null> {
  const needle = foldTranscriptAscii(query)
  const matches: FindMatch[] = []
  const coverage: Coverage[] = []
  if (!needle) return { matches, coverage, complete: true }
  const queryBytes = utf8Length(query)
  let complete = true
  let lastSeq = -1
  let pending = 0
  let work = 0
  const latestTurnId = live.session.turns.at(-1)?.id
  const latestActivities = new Set<string>()
  for (const block of live.session.transcript_blocks) {
    if (latestTurnId && block.turn_id === latestTurnId && block.content.kind === 'activities')
      for (const activity of block.content.data) latestActivities.add(activity.id)
  }
  const rows = liveTranscriptRows(live)
  for (const row of rows) {
    const fields =
      row.kind === 'message'
        ? [
            {
              id: row.message.id,
              field:
                row.message.display_content != null
                  ? ('displayContent' as const)
                  : ('content' as const),
              text: row.message.display_content ?? row.message.content,
              activityId: undefined,
              mutable:
                row.message.streaming ||
                (!!latestTurnId && row.message.turn_id === latestTurnId) ||
                !live.entrySequences.has(row.message.id),
            },
          ]
        : row.kind === 'activity-group'
          ? row.items.map(({ activity }) => ({
              id: activity.id,
              field: 'output' as const,
              text: activity.output ?? '',
              activityId: activity.id,
              mutable:
                !activity.complete ||
                latestActivities.has(activity.id) ||
                !live.entrySequences.has(activity.id),
            }))
          : []
    for (const field of fields) {
      if (!active()) return null
      const seq = live.entrySequences.get(field.id)
      if (seq !== undefined) {
        lastSeq = seq
        pending = 0
      }
      const order =
        seq ??
        (lastSeq < 0 ? Number.MAX_SAFE_INTEGER - 100000 + ++pending : lastSeq + ++pending / 1000000)
      if (!field.mutable) continue
      const descriptor = live.payloads.get(field.id)?.find((item) => item.field === field.field)
      let baseBytes = 0
      let next = 0
      for (let start = 0; start < field.text.length;) {
        let end = Math.min(field.text.length, start + CHUNK)
        if (
          end < field.text.length &&
          /[\uD800-\uDBFF]/.test(field.text[end - 1]!) &&
          /[\uDC00-\uDFFF]/.test(field.text[end]!)
        )
          end--
        const folded = foldTranscriptAscii(
          field.text.slice(start, Math.min(field.text.length, end + needle.length - 1)),
        )
        let offset = Math.max(0, next - start)
        let measuredChars = 0
        let measuredBytes = 0
        while (offset < folded.length) {
          const found = folded.indexOf(needle, offset)
          if (found < 0 || start + found >= end) break
          if (matches.length === transcriptMatchLimit) {
            complete = false
            break
          }
          if (matches.length && matches.length % 2048 === 0) {
            await new Promise<void>((resolve) => setTimeout(resolve, 0))
            if (!active()) return null
          }
          measuredBytes += utf8Length(field.text.slice(start + measuredChars, start + found))
          matches.push({
            entryId: field.id,
            field: field.field,
            offset: baseBytes + measuredBytes,
            len: queryBytes,
            seq: order,
            live: {
              rowKey: row.key,
              ...(field.activityId ? { activityId: field.activityId } : {}),
            },
          })
          measuredBytes += queryBytes
          measuredChars = found + needle.length
          next = start + found + needle.length
          offset = next - start
        }
        baseBytes += utf8Length(field.text.slice(start, end))
        if (!complete) break
        start = end
        if (++work % 8 === 0) {
          await new Promise<void>((resolve) => setTimeout(resolve, 0))
          if (!active()) return null
        }
      }
      coverage.push({
        entryId: field.id,
        field: field.field,
        bytes: baseBytes,
        complete:
          complete &&
          (!descriptor ||
            (descriptor.available && descriptor.bytes <= baseBytes && !descriptor.truncated)),
      })
      if (!complete) break
    }
    if (!complete) break
    if (++work % 128 === 0) {
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      if (!active()) return null
    }
  }
  return active() ? { matches, coverage, complete } : null
}

/** Replace only the observed live prefix; retain saved matches beyond a partial payload. */
export function mergeLiveTranscriptMatches(
  saved: readonly FindMatch[],
  live: LiveFindSnapshot | null,
) {
  if (!live) return [...saved]
  const coverage = new Map(live.coverage.map((item) => [`${item.entryId}\0${item.field}`, item]))
  const liveMessages = new Set(
    live.coverage
      .filter((item) => item.field === 'content' || item.field === 'displayContent')
      .map((item) => item.entryId),
  )
  const liveKeys = new Set(
    live.matches.map((item) => `${item.entryId}\0${item.field}\0${item.offset}`),
  )
  const retained = saved.filter((match) => {
    if (liveKeys.has(`${match.entryId}\0${match.field}\0${match.offset}`)) return false
    const seen = coverage.get(`${match.entryId}\0${match.field}`)
    // A display override replaces the raw message, including its byte coordinates.
    if (
      !seen &&
      (match.field === 'content' || match.field === 'displayContent') &&
      liveMessages.has(match.entryId)
    )
      return false
    if (!seen || match.offset === undefined) return true
    return !seen.complete && match.offset + (match.len ?? 0) > seen.bytes
  })
  return [...retained, ...live.matches].sort(
    (a, b) => (a.seq ?? Infinity) - (b.seq ?? Infinity) || (a.offset ?? 0) - (b.offset ?? 0),
  )
}
