import styles from './follow-up-list.style'
import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { useContext, useState } from 'react'
import { canEditQueuedFollowUp } from './queued-follow-up-edit'

import { Menu, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { FollowUpIcon } from './follow-up-icon'
import { cancelAgentPrompt, queueCardRows, queuePreview } from './follow-up-card'
import type { SavedTranscript } from './transcript-data'
import hint from './goal-chip.style'

const Action = createButton(() => styles.action)
const Edit = createButton(() => styles.edit)

export function FollowUpList({
  client,
  taskId,
  live,
  saved,
  boss,
  employee,
  busy,
  stopped,
  messages,
  pendingWrites,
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
  client: WakuClient | null
  taskId: string
  live?: AgentSession
  saved: SavedTranscript | null
  busy: boolean
  stopped: boolean
  boss: boolean
  employee: boolean
  messages: readonly QueuedMessage[]
  pendingWrites?: readonly QueuedMessage[]
  error?: string
  remove: (id: string) => Promise<void>
  edit: (message: QueuedMessage) => Promise<void>
  canEditAnnotations: (message: QueuedMessage) => boolean
  steer: (id: string, sendNow?: QueuedMessage) => Promise<void>
  steering: Readonly<Record<string, boolean | undefined>>
  canSteer: boolean
  retry: () => void
  transcriptMessageIds: ReadonlySet<string>
}) {
  const [pending, setPending] = useState<string | null>(null)
  const [localError, setLocalError] = useState<string | null>(null)
  const locale = useContext(DesktopLanguage)
  const visible = queueCardRows(
    taskId,
    messages,
    live,
    saved,
    boss,
    transcriptMessageIds,
    pendingWrites,
  )
  if (!visible.length && !error && !localError) return null
  const removeLabel = desktopText(locale, 'composer.remove_followup')
  const editLabel = desktopText(locale, 'composer.edit_in_composer')
  return (
    <section aria-label="Queued messages" className={styles.root}>
      {visible.length > 0 && (
        <div className={styles.card}>
          {visible.map(({ message, daemon, continuation, saving }, index) => {
            const disabled = pending !== null || !!steering[message.id]
            const editable =
              !saving &&
              !daemon &&
              !continuation &&
              (canEditQueuedFollowUp(message) || canEditAnnotations(message))
            const steerable =
              !daemon && !continuation && (busy ? canSteer : message.durable || employee || stopped)
            const run = (action: () => Promise<void>, removing = false) => {
              if (disabled) return
              setPending(message.id)
              setLocalError(null)
              void action()
                .catch((cause) => {
                  const reason = cause instanceof Error ? cause.message : String(cause)
                  setLocalError(
                    removing
                      ? desktopText(locale, 'composer.remove_followup_failed', { error: reason })
                      : reason,
                  )
                })
                .finally(() => setPending(null))
            }
            const cancel = () =>
              run(
                () => (daemon ? cancelAgentPrompt(client, taskId, message) : remove(message.id)),
                true,
              )
            const restore = () => run(() => edit(message))
            const body = (
              <>
                <span
                  className={styles.icon}
                  aria-label={daemon ? desktopText(locale, 'transcript.sent_by_agent') : undefined}
                >
                  <FollowUpIcon name={continuation ? 'play' : daemon ? 'bot' : 'queue'} />
                </span>
                <span className={styles.content} data-continue={continuation}>
                  {continuation
                    ? desktopText(locale, 'composer.continue')
                    : queuePreview(message).map((part, i) =>
                        part.chip ? (
                          <span className={styles.chip} key={i}>
                            {part.text}
                          </span>
                        ) : (
                          part.text
                        ),
                      )}
                </span>
              </>
            )
            return (
              <div
                key={message.id}
                className={styles.item}
                data-first={index === 0}
                aria-busy={saving}
              >
                {editable ? (
                  <Edit type="button" disabled={disabled} aria-label={editLabel} onClick={restore}>
                    {body}
                  </Edit>
                ) : (
                  <div className={styles.readOnly}>{body}</div>
                )}
                {!saving && (
                  <div className={styles.controls}>
                    {steerable && (
                      <Tooltip.Root>
                        <Tooltip.Trigger
                          render={
                            <Action
                              type="button"
                              disabled={disabled}
                              onClick={() =>
                                run(() => steer(message.id, busy ? undefined : message))
                              }
                            />
                          }
                        >
                          <FollowUpIcon name="corner-down-right" size={11} />
                          {desktopText(locale, 'composer.steer')}
                        </Tooltip.Trigger>
                        <Tooltip.Popup className={hint.tooltip}>
                          {desktopText(
                            locale,
                            busy ? 'composer.steer_current' : 'composer.send_queued',
                          )}
                        </Tooltip.Popup>
                      </Tooltip.Root>
                    )}
                    <Tooltip.Root>
                      <Tooltip.Trigger
                        render={
                          <Action
                            type="button"
                            aria-label={removeLabel}
                            disabled={disabled}
                            onClick={cancel}
                          />
                        }
                      >
                        <FollowUpIcon name="trash" />
                      </Tooltip.Trigger>
                      <Tooltip.Popup className={hint.tooltip}>{removeLabel}</Tooltip.Popup>
                    </Tooltip.Root>
                    {!continuation && (
                      <Menu.Root>
                        <Menu.Trigger
                          className={styles.action}
                          disabled={disabled}
                          aria-label={desktopText(locale, 'composer.queued_message_actions')}
                        >
                          <FollowUpIcon name="ellipsis" size={12.5} />
                        </Menu.Trigger>
                        <Menu.Popup side="bottom" align="end" className={styles.menu}>
                          {editable && (
                            <Menu.Item
                              className={styles.option}
                              label={editLabel}
                              onClick={restore}
                            >
                              <FollowUpIcon name="pencil" />
                              {editLabel}
                            </Menu.Item>
                          )}
                          <Menu.Item className={styles.option} label={removeLabel} onClick={cancel}>
                            <FollowUpIcon name="trash" />
                            {removeLabel}
                          </Menu.Item>
                        </Menu.Popup>
                      </Menu.Root>
                    )}
                  </div>
                )}
              </div>
            )
          })}
        </div>
      )}
      {(error || localError) && (
        <div role="alert">
          {localError ?? error}
          <Action
            type="button"
            onClick={() => {
              setLocalError(null)
              retry()
            }}
          >
            {desktopText(locale, 'common.retry')}
          </Action>
        </div>
      )}
    </section>
  )
}
