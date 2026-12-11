import styles from './composer.style'
import type { AgentSession } from '@waku/client'
import { TextArea } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>

const SendButton = createButton(styles.sendButton)

export function Composer({
  task,
  store,
  send,
  stop,
  draftProjectId,
}: {
  task: AgentSession
  store: Store
  send: (task: AgentSession, text: string) => Promise<void>
  stop: (task: AgentSession) => Promise<void>
  draftProjectId?: string
}) {
  const state = useSnapshot(store)
  const [sending, setSending] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [stopping, setStopping] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const draftTarget = draftProjectId ? { id: `new:${draftProjectId}`, draftProjectId } : task
  const slot = state.drafts[draftTarget.id]
  const rich = Boolean(slot?.draft.attachments?.length || slot?.draft.annotations?.length)
  const editable = (state.status === 'ready' || state.status === 'disabled') && !rich
  const busy =
    task.status === 'connecting' ||
    task.status === 'working' ||
    task.status === 'waiting' ||
    task.status === 'background'
  useEffect(
    () => () => {
      if (timer.current !== undefined) clearTimeout(timer.current)
      void store.save(draftTarget).catch(() => {})
    },
    [store, task.id],
  )
  const message = rich
    ? 'This draft contains attachments or annotations that are not available here yet.'
    : state.status === 'error'
      ? state.error
      : slot?.error
        ? `Could not save draft: ${slot.error}`
        : state.status === 'disabled'
          ? 'Draft synchronization is disabled.'
          : null
  async function submit() {
    if (!slot || !slot.draft.text?.trim() || !editable || sending) return
    const version = slot.version
    const text = slot.draft.text
    setSending(true)
    setSendError(null)
    try {
      await send(task, text)
      store.clearSubmitted(draftTarget, version)
    } catch (cause) {
      setSendError(cause instanceof Error ? cause.message : 'Could not send the message.')
    } finally {
      setSending(false)
    }
  }
  return (
    <div className={styles.root}>
      <div className={styles.surface}>
        <TextArea
          aria-label="Message"
          value={slot?.draft.text ?? ''}
          readOnly={!editable}
          placeholder="Message…"
          onKeyDown={(event) => {
            if (
              event.key !== 'Enter' ||
              event.shiftKey ||
              event.metaKey ||
              event.ctrlKey ||
              event.nativeEvent.isComposing
            )
              return
            event.preventDefault()
            void submit()
          }}
          onValueChange={(text) => {
            store.edit(draftTarget, text)
            if (timer.current !== undefined) clearTimeout(timer.current)
            timer.current = setTimeout(() => {
              timer.current = undefined
              void store.save(draftTarget).catch(() => {})
            }, 500)
          }}
          className={styles.input}
        />
        {message && (
          <div className={styles.status} role="status">
            {message}
          </div>
        )}
        {sendError && (
          <div className={styles.error} role="alert">
            {sendError}
          </div>
        )}
        <div className={styles.actions}>
          {busy && (
            <SendButton
              type="button"
              aria-label="Stop"
              disabled={stopping}
              onClick={() => {
                setStopping(true)
                setSendError(null)
                void stop(task)
                  .catch((cause) =>
                    setSendError(
                      cause instanceof Error ? cause.message : 'Could not stop the task.',
                    ),
                  )
                  .finally(() => setStopping(false))
              }}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true">
                <rect x="6" y="6" width="12" height="12" rx="2.5" fill="currentColor" />
              </svg>
            </SendButton>
          )}
          <SendButton
            type="button"
            disabled={!editable || sending || !slot?.draft.text?.trim()}
            onClick={() => {
              void submit()
            }}
          >
            {sending ? 'Sending…' : 'Send'}
          </SendButton>
        </div>
        {(state.status === 'error' || slot?.error) && (
          <button
            className="retry-button"
            type="button"
            onClick={() => {
              if (state.status === 'error') void store.load()
              else void store.save(draftTarget).catch(() => {})
            }}
          >
            Retry
          </button>
        )}
      </div>
    </div>
  )
}
