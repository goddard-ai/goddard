import styles from './follow-up-list.style'
import type { QueuedMessage } from '@waku/client'
import { useState } from 'react'

export function FollowUpList({
  messages,
  error,
  remove,
  retry,
}: {
  messages: readonly QueuedMessage[]
  error?: string
  remove: (id: string) => Promise<void>
  retry: () => void
}) {
  const [pending, setPending] = useState<string | null>(null)
  const [localError, setLocalError] = useState<string | null>(null)
  if (!messages.length && !error && !localError) return null
  return (
    <section aria-label="Queued messages" className={styles.root}>
      {messages.map((message) => (
        <div key={message.id} className={styles.item}>
          <div className={styles.content}>{message.display_content ?? message.content}</div>
          <button
            className="retry-button"
            type="button"
            disabled={pending !== null}
            onClick={() => {
              setPending(message.id)
              setLocalError(null)
              void remove(message.id)
                .catch((cause) =>
                  setLocalError(
                    cause instanceof Error ? cause.message : 'Could not remove follow-up.',
                  ),
                )
                .finally(() => setPending(null))
            }}
          >
            Remove
          </button>
        </div>
      ))}
      {(error || localError) && (
        <div role="alert">
          {localError ?? error}
          <button className="retry-button" type="button" onClick={retry}>
            Retry
          </button>
        </div>
      )}
    </section>
  )
}
