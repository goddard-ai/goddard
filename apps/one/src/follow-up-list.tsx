import styles from './follow-up-list.style'
import { atomVisibleText, type QueuedMessage } from '@waku/client'
import { useState } from 'react'
import { canEditQueuedFollowUp } from './queued-follow-up-edit'

export function FollowUpList({
  messages,
  error,
  remove,
  edit,
  canEditAnnotations,
  steer,
  steering,
  canSteer,
  retry,
  transcriptMessageIds,
}: {
  messages: readonly QueuedMessage[]
  error?: string
  remove: (id: string) => Promise<void>
  edit: (message: QueuedMessage) => Promise<void>
  canEditAnnotations: (message: QueuedMessage) => boolean
  steer: (id: string) => Promise<void>
  steering: Readonly<Record<string, boolean | undefined>>
  canSteer: boolean
  retry: () => void
  transcriptMessageIds: ReadonlySet<string>
}) {
  const [pending, setPending] = useState<string | null>(null)
  const [localError, setLocalError] = useState<string | null>(null)
  const visible = messages.filter(
    (message) => !message.hidden && !transcriptMessageIds.has(message.id),
  )
  if (!visible.length && !error && !localError) return null
  return (
    <section aria-label="Queued messages" className={styles.root}>
      {visible.map((message) => (
        <div key={message.id} className={styles.item}>
          <div className={styles.content}>
            {atomVisibleText(message.display_content ?? message.content) ||
              message.attachments?.map((attachment) => attachment.name).join(', ')}
          </div>
          {(canEditQueuedFollowUp(message) || canEditAnnotations(message)) && (
            <button
              className="retry-button"
              type="button"
              disabled={pending !== null || !!steering[message.id]}
              onClick={() => {
                setPending(message.id)
                setLocalError(null)
                void edit(message)
                  .catch((cause) =>
                    setLocalError(
                      cause instanceof Error ? cause.message : 'Could not edit follow-up.',
                    ),
                  )
                  .finally(() => setPending(null))
              }}
            >
              Edit
            </button>
          )}
          {canSteer && (
            <button
              className="retry-button"
              type="button"
              disabled={pending !== null || !!steering[message.id]}
              onClick={() => {
                setPending(message.id)
                setLocalError(null)
                void steer(message.id)
                  .catch((cause) =>
                    setLocalError(cause instanceof Error ? cause.message : 'Could not steer.'),
                  )
                  .finally(() => setPending(null))
              }}
            >
              {steering[message.id] ? 'Steering…' : 'Steer'}
            </button>
          )}
          <button
            className="retry-button"
            type="button"
            disabled={pending !== null || !!steering[message.id]}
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
          <button
            className="retry-button"
            type="button"
            onClick={() => {
              setLocalError(null)
              retry()
            }}
          >
            Retry
          </button>
        </div>
      )}
    </section>
  )
}
