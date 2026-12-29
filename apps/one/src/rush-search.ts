import type { WakuClient } from '@waku/client'
import type { SavedTranscript } from './transcript-data'
import type { FindMatch } from './live-transcript-find'
import { createTranscriptStore } from './transcript-store'

// Rush opens at the last visible prompt, independently of the covered task.
// A live prompt may be newer than the daemon's navigation index.
export function rushOpeningPrompt(data: SavedTranscript) {
  if (data.kind === 'legacy') {
    const prompt = data.session.messages.findLast(
      (message) => message.role === 'user' && !message.hidden,
    )
    return prompt && { id: prompt.id, around: false }
  }
  const page = data.window
  for (let i = page.entries.length - 1; i >= 0; i--) {
    const entry = page.entries[i]!.data
    if (entry.kind === 'message' && entry.message.role === 'user' && !entry.message.hidden)
      return { id: entry.message.id, around: false }
  }
  if (!page.hasMoreBefore) return
  const previous = page.navigation?.findLast((item) => item.messageIndex < page.messageBase)
  return previous && { id: previous.messageId, around: true }
}

type Key = Pick<
  KeyboardEvent,
  'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'isComposing' | 'defaultPrevented'
>

export function rushSearchKey(event: Key, searching: boolean) {
  if (event.defaultPrevented || event.isComposing) return
  if (event.key === 'Escape') return searching ? 'close-search' : 'dismiss'
  if (
    event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey &&
    event.key.toLowerCase() === 'f'
  )
    return 'find'
}

export type RushLiveMatch = NonNullable<FindMatch['live']> & { key: string }

// Historical windows must never replace the overlay's tail or its runtime
// subscription. Clearing this store also invalidates outstanding payload reads.
export function createRushSearch(client: WakuClient, taskId: string) {
  const history = createTranscriptStore()
  return {
    history,
    reveal(
      match: FindMatch,
      liveTask: string | undefined,
      current: () => boolean,
      publish: (match: RushLiveMatch | null) => void,
    ) {
      if (!current()) return
      if (match.live) {
        if (liveTask !== taskId) return
        history.clear()
        publish({ ...match.live, key: crypto.randomUUID() })
      } else {
        publish(null)
        void history.open(client, taskId, match)
      }
    },
  }
}
