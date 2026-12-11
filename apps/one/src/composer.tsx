import type { AgentSession } from '@waku/client'
import { TextArea } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { cva } from '../styled-system/css/index.mjs'
import { css } from '../styled-system/css/index.mjs'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>

const SendButton = createButton(
  cva({
    base: {
      border: '1px solid var(--hairline)',
      borderRadius: '9px',
      padding: '5px 12px',
      background: 'var(--raised)',
      color: 'var(--text)',
      cursor: 'default',
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
)

export function Composer({
  task,
  store,
  send,
  stop,
}: {
  task: AgentSession
  store: Store
  send: (task: AgentSession, text: string) => Promise<void>
  stop: (task: AgentSession) => Promise<void>
}) {
  const state = useSnapshot(store)
  const [sending, setSending] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [stopping, setStopping] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const slot = state.drafts[task.id]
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
      void store.save(task).catch(() => {})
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
      store.clearSubmitted(task, version)
    } catch (cause) {
      setSendError(cause instanceof Error ? cause.message : 'Could not send the message.')
    } finally {
      setSending(false)
    }
  }
  return (
    <div
      className={css({
        width: '100%',
        maxWidth: '800px',
        marginInline: 'auto',
        padding: '0 20px 16px',
      })}
    >
      <div
        className={css({
          borderRadius: '18px',
          border: '1px solid var(--hairline)',
          background: 'var(--composer)',
          padding: '10px 14px',
        })}
      >
        <TextArea
          aria-label="Message"
          value={slot?.draft.text ?? ''}
          readOnly={!editable}
          placeholder="Message…"
          onValueChange={(text) => {
            store.edit(task, text)
            if (timer.current !== undefined) clearTimeout(timer.current)
            timer.current = setTimeout(() => {
              timer.current = undefined
              void store.save(task).catch(() => {})
            }, 500)
          }}
          className={css({
            width: '100%',
            minHeight: '56px',
            background: 'transparent',
            border: '0',
            color: 'var(--text)',
            font: 'inherit',
          })}
        />
        {message && (
          <div
            className={css({ color: 'var(--text-secondary)', fontSize: '12px', marginTop: '8px' })}
            role="status"
          >
            {message}
          </div>
        )}
        {sendError && (
          <div
            className={css({ color: 'var(--text-secondary)', fontSize: '12px', marginTop: '8px' })}
            role="alert"
          >
            {sendError}
          </div>
        )}
        <div
          className={css({
            display: 'flex',
            justifyContent: 'flex-end',
            gap: '8px',
            marginTop: '8px',
          })}
        >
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
              else void store.save(task).catch(() => {})
            }}
          >
            Retry
          </button>
        )}
      </div>
    </div>
  )
}
