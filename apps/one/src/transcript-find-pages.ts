import type { TranscriptFindCursor, WakuClient } from '@waku/client'
import type { FindMatch } from './live-transcript-find'

// Match MAX_TRANSCRIPT_SEARCH_MATCHES in src/app/transcript_search.rs.
export const transcriptMatchLimit = 20_000

export async function findRetainedTranscript(
  client: Pick<WakuClient, 'request'>,
  sessionId: string,
  query: string,
  active: () => boolean,
  progress?: (matches: FindMatch[]) => void,
) {
  const matches: FindMatch[] = []
  const cursors = new Set<string>()
  let cursor: TranscriptFindCursor | null = null
  let revision: number | undefined
  let nextPublish = 1
  while (active()) {
    const response = await client.request({
      type: 'findTranscript',
      request: {
        sessionId,
        query,
        cursor,
        ...(revision == null ? {} : { knownRevision: revision }),
      },
    })
    if (!active()) return null
    if (response.type !== 'transcriptFind' || response.result.sessionId !== sessionId)
      throw new Error('Could not search this transcript.')
    const result = response.result
    if (revision != null && result.revision !== revision)
      throw new Error('The transcript changed. Search again.')
    revision = result.revision
    // The daemon also sends a snippet per hit. Only retain reveal coordinates.
    for (const { entryId, field, seq, offset, len } of result.matches) {
      if (matches.length === transcriptMatchLimit) return { matches, complete: false }
      matches.push({ entryId, field, seq, offset, len })
    }
    // A full 200-hit daemon page always carries a cursor, even on the
    // last hit. Only another occurrence proves overflow at exactly 20,000.
    if (result.complete || !result.cursor) {
      const complete = result.complete && result.indexComplete
      if (!complete && !matches.length)
        throw new Error('Transcript search is incomplete. Search again.')
      return { matches, complete }
    }
    const key = JSON.stringify(result.cursor)
    if (cursors.has(key)) throw new Error('The transcript search could not continue.')
    cursors.add(key)
    cursor = result.cursor
    // Reveal the first hit promptly, then avoid remerging the entire list on every page.
    if (progress && matches.length >= nextPublish) {
      progress(matches.slice())
      nextPublish = matches.length * 2
    }
  }
  return null
}
