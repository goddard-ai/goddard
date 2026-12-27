import { transcriptMatchLimit } from './transcript-find-pages'
import type { AgentSession } from '@waku/client'
import type { SavedTranscript } from './transcript-data'
import { transcriptRows } from './transcript-rows'
import type { FindMatch } from './live-transcript-find'
import { utf8Length } from './utf8'

const CHUNK_SIZE = 64 * 1024

// The daemon uses ASCII case folding for literal transcript search.
function foldAscii(text: string): string {
  return text.replace(/[A-Z]/g, (letter) => letter.toLowerCase())
}

/** Search an already hydrated legacy transcript without monopolizing the UI thread. */
export async function findLegacyTranscript(
  session: AgentSession,
  query: string,
  active: () => boolean,
): Promise<{ matches: FindMatch[]; complete: boolean } | null> {
  return findLoadedTranscript({ kind: 'legacy', session }, query, active)
}

export async function findLoadedTranscript(
  data: SavedTranscript,
  query: string,
  active: () => boolean,
) {
  const needle = foldAscii(query)
  if (!needle) return { matches: [], complete: true }
  const queryBytes = utf8Length(query)
  const matches: FindMatch[] = []
  const rows = transcriptRows(data)
  const sequences = new Map<string, number>()
  if (data.kind === 'window') {
    for (const entry of data.window.entries) {
      if (entry.data.kind === 'message') sequences.set(entry.data.message.id, entry.seq)
    }
  }
  let work = 0
  let seq = 0
  for (const row of rows) {
    const fields =
      row.kind === 'message'
        ? [
            {
              entryId: row.message.id,
              text: row.message.display_content ?? row.message.content,
              field:
                row.message.display_content != null
                  ? ('displayContent' as const)
                  : ('content' as const),
            },
          ]
        : data.kind === 'legacy' && row.kind === 'activity-group'
          ? row.items.map(({ activity }) => ({
              entryId: activity.id,
              text: activity.output ?? '',
              field: 'output' as const,
            }))
          : []
    for (const { entryId, text, field } of fields) {
      const entrySeq = sequences.get(entryId) ?? seq++
      let next = 0
      let baseBytes = 0
      for (let start = 0; start < text.length;) {
        let end = Math.min(text.length, start + CHUNK_SIZE)
        if (
          end < text.length &&
          /[\uD800-\uDBFF]/.test(text[end - 1]!) &&
          /[\uDC00-\uDFFF]/.test(text[end]!)
        )
          end--
        const folded = foldAscii(text.slice(start, Math.min(text.length, end + needle.length - 1)))
        let offset = Math.max(0, next - start)
        let measuredChars = 0
        let measuredBytes = 0
        while (offset < folded.length) {
          const found = folded.indexOf(needle, offset)
          if (found < 0 || start + found >= end) break
          if (matches.length === transcriptMatchLimit) return { matches, complete: false }
          if (matches.length && matches.length % 2048 === 0) {
            await new Promise<void>((resolve) => setTimeout(resolve, 0))
            if (!active()) return null
          }
          measuredBytes += utf8Length(text.slice(start + measuredChars, start + found))
          matches.push({
            entryId,
            field,
            seq: entrySeq,
            offset: baseBytes + measuredBytes,
            len: queryBytes,
          })
          measuredBytes += queryBytes
          measuredChars = found + needle.length
          next = start + found + needle.length
          offset = next - start
        }
        baseBytes += utf8Length(text.slice(start, end))
        start = end
        if (++work % 8 === 0) {
          await new Promise<void>((resolve) => setTimeout(resolve, 0))
          if (!active()) return null
        }
      }
    }
    if (++work % 128 === 0) {
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      if (!active()) return null
    }
  }
  return active() ? { matches, complete: true } : null
}
