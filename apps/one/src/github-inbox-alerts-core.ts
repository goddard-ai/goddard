import type { NotificationReason, NotificationThread } from '@waku/client'

const bannerReasons = new Set<NotificationReason>([
  'reviewRequested',
  'mention',
  'teamMention',
  'assign',
  'ciActivity',
  'securityAlert',
])

/** Match the desktop inbox's first-poll priming and per-thread update deduplication. */
export function createGithubInboxAlerts(
  deliver: (thread: NotificationThread, current: () => boolean) => Promise<void>,
  isCurrent: (thread: NotificationThread) => boolean,
) {
  let running = false
  let generation = 0
  let primed = false
  let seen = new Map<string, Set<number>>()
  let latest = new Map<string, NotificationThread>()
  return {
    start() {
      running = true
      generation++
    },
    stop() {
      running = false
      generation++
      primed = false
      seen = new Map()
      latest = new Map()
    },
    observe(threads: readonly NotificationThread[]) {
      if (!running) return
      const next = new Map<string, NotificationThread>()
      const currentGeneration = generation
      for (const thread of threads) {
        next.set(thread.id, thread)
        const timestamps = seen.get(thread.id) ?? new Set<number>()
        if (
          primed &&
          thread.unread &&
          !timestamps.has(thread.updatedAt) &&
          bannerReasons.has(thread.reason)
        ) {
          const current = () => {
            const candidate = latest.get(thread.id)
            return (
              running &&
              generation === currentGeneration &&
              candidate?.unread === true &&
              candidate.updatedAt === thread.updatedAt &&
              isCurrent(thread)
            )
          }
          // Permission and delivery are asynchronous, so recheck the thread after each wait.
          void Promise.resolve()
            .then(() => deliver(thread, current))
            .catch(() => {})
        }
        timestamps.add(thread.updatedAt)
        seen.set(thread.id, timestamps)
      }
      latest = next
      for (const id of seen.keys()) if (!next.has(id)) seen.delete(id)
      primed = true
    },
  }
}
