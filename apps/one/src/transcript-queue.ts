import type { QueuedMessage } from '@waku/client'
import type { SavedTranscript } from './transcript-data'

// Only suppress queue cards for previews that transcriptTail actually renders.
export function transcriptQueue(
  data: SavedTranscript | null | undefined,
  steers: readonly QueuedMessage[],
  employee: readonly QueuedMessage[] | undefined,
  historical: boolean,
) {
  const previews = employee && !historical ? [...steers, ...employee] : steers
  const visibleIds = new Set<string>()
  if (data?.kind === 'legacy') {
    for (const message of data.session.messages) visibleIds.add(message.id)
  } else if (data) {
    for (const { data: entry } of data.window.entries) {
      if (entry.kind === 'message') visibleIds.add(entry.message.id)
    }
  }
  if (data && (data.kind === 'legacy' || !data.window.hasMoreAfter)) {
    for (const message of previews) if (!message.hidden) visibleIds.add(message.id)
  }
  return { previews, visibleIds }
}
