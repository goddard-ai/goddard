import type { QueuedMessage } from '@waku/client'
import { useState } from 'react'
import { css } from '../styled-system/css/index.mjs'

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
    <section
      aria-label="Queued messages"
      className={css({
        width: '100%',
        maxWidth: '800px',
        marginInline: 'auto',
        padding: '0 20px 8px',
      })}
    >
      {messages.map((message) => (
        <div
          key={message.id}
          className={css({
            display: 'flex',
            gap: '8px',
            alignItems: 'center',
            padding: '8px 12px',
            border: '1px solid var(--hairline)',
            borderRadius: '10px',
            background: 'var(--raised)',
          })}
        >
          <div className={css({ flex: 1, whiteSpace: 'pre-wrap', overflow: 'hidden' })}>
            {message.display_content ?? message.content}
          </div>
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
