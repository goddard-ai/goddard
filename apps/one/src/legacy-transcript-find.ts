import type { AgentSession } from '@waku/client'
import { transcriptRows } from './transcript-rows'

const CHUNK_SIZE = 64 * 1024
const MAX_MATCHES = 500

// The daemon uses ASCII case folding for literal transcript search.
function foldAscii(text: string): string {
  return text.replace(/[A-Z]/g, (letter) => letter.toLowerCase())
}

/** Search an already hydrated legacy transcript without monopolizing the UI thread. */
export async function findLegacyTranscript(
  session: AgentSession,
  query: string,
  active: () => boolean,
): Promise<{ matches: { entryId: string }[]; complete: boolean } | null> {
  const needle = foldAscii(query)
  if (!needle) return { matches: [], complete: true }
  const matches: { entryId: string }[] = []
  const rows = transcriptRows({ kind: 'legacy', session })
  let work = 0
  for (const row of rows) {
    const fields =
      row.kind === 'message'
        ? [{ entryId: row.message.id, text: row.message.content }]
        : row.kind === 'activity-group'
          ? row.items.map(({ activity }) => ({ entryId: activity.id, text: activity.output ?? '' }))
          : []
    for (const { entryId, text } of fields) {
      let next = 0
      for (let start = 0; start < text.length; start += CHUNK_SIZE) {
        const end = Math.min(text.length, start + CHUNK_SIZE)
        const folded = foldAscii(text.slice(start, Math.min(text.length, end + needle.length - 1)))
        let offset = Math.max(0, next - start)
        while (offset < folded.length) {
          const found = folded.indexOf(needle, offset)
          if (found < 0 || start + found >= end) break
          if (matches.length === MAX_MATCHES) return { matches, complete: false }
          matches.push({ entryId })
          next = start + found + needle.length
          offset = next - start
        }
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
