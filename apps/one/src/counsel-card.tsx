import { useContext } from 'react'
import { Menu } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import type { ComposerPromptHandle } from './composer'
import type { createAdvice, Recommendation } from './counsel'
import { DesktopLanguage, desktopText } from './desktop-language'
import { taskTitle } from './task-row'
import styles from './counsel-card.style'

const Action = createButton(() => styles.action)
const labels = {
  proposed: 'counsel.recommendation',
  later: 'counsel.saved_later',
  dismissed: 'counsel.dismissed',
  approved: 'counsel.approved',
  deliveryPending: 'counsel.delivery_pending',
  deliveryFailed: 'counsel.delivery_failed',
  sent: 'counsel.sent',
  completed: 'counsel.completed',
} as const

export type CounselCards = {
  advice: ReturnType<typeof createAdvice>
  prompt: { current: ComposerPromptHandle | null }
  openBoss: () => void
  inspectSource?: (id: string) => void
}

export function CounselCard({
  cards,
  session,
  record,
  tasks,
  visit,
}: {
  cards: CounselCards
  session: string
  record: Recommendation
  tasks?: readonly { id: string; title?: string; auto_title?: string | null }[]
  visit?: (target: string) => void
}) {
  const { advice, prompt, openBoss } = cards
  const { id, status, approvedRevision } = record
  const state = useSnapshot(advice.state)
  const locale = useContext(DesktopLanguage)
  const text = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const expanded = state.expanded[id] === record.revision
  const actionable = status === 'proposed' || status === 'later'
  const historical = status === 'dismissed' || status === 'completed'
  const failed = status === 'deliveryFailed'
  const toggle = () => advice.toggle(session, record)
  const stage = (value: string) => {
    const field = prompt.current
    if (
      field?.client === advice.client &&
      field.taskId === session &&
      advice.current(session, record)
    )
      field.prepend(value)
  }
  return (
    <div className={styles.wrap}>
      <div className={styles.card} data-history={historical} data-highlight={actionable || failed}>
        {historical ? (
          <Action type="button" aria-expanded={expanded} data-history="true" onClick={toggle}>
            <svg
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
            >
              <path d={expanded ? 'M6 9l6 6 6-6' : 'M9 6l6 6-6 6'} />
            </svg>
            <span className={styles.historyTitle}>{record.title}</span>
            <span className={styles.status}>{text(labels[status])}</span>
          </Action>
        ) : (
          <div className={styles.header}>
            <span>{text(labels[status])}</span>
            {actionable && (
              <Menu.Root>
                <Menu.Trigger className={styles.action} disabled={!!state.pending}>
                  {text('counsel.more')}
                </Menu.Trigger>
                <Menu.Popup className={styles.menu} side="bottom" align="end">
                  {status === 'proposed' && (
                    <Menu.Item
                      className={styles.action}
                      onClick={() => void advice.decide(session, record, 'later')}
                    >
                      {text('counsel.later')}
                    </Menu.Item>
                  )}
                  <Menu.Item
                    className={styles.action}
                    onClick={() => void advice.decide(session, record, 'dismiss')}
                  >
                    {text('counsel.dismiss')}
                  </Menu.Item>
                </Menu.Popup>
              </Menu.Root>
            )}
          </div>
        )}
        {!historical && <span className={styles.title}>{record.title}</span>}
        {(actionable || expanded) && <span>{record.reason}</span>}
        {status === 'approved' && <span>{text('counsel.awaiting_delivery')}</span>}
        {failed && record.deliveryError && (
          <span className={styles.error}>{record.deliveryError}</span>
        )}
        {failed && approvedRevision != null && <span>{text('counsel.approval_saved')}</span>}
        {expanded && (
          <div className={styles.detail}>
            <span className={styles.label}>{text('counsel.message_to_boss')}</span>
            <span className={styles.instruction}>{record.instruction}</span>
          </div>
        )}
        {expanded && !!record.sources.length && (
          <div className={styles.sources}>
            <span className={styles.label}>{text('counsel.sources')}</span>
            {record.sources.map((source) => {
              const task = tasks?.find((t) => t.id === source.sessionId)
              return (
                <Action
                  key={source.sessionId}
                  type="button"
                  data-link="true"
                  disabled={!cards.inspectSource && !visit}
                  onClick={() => {
                    if (!advice.current(session, record)) return
                    if (cards.inspectSource) cards.inspectSource(source.sessionId)
                    else visit?.('goddard://task/' + source.sessionId)
                  }}
                >
                  <span className={styles.historyTitle}>
                    {task?.title != null
                      ? taskTitle(task.title, task.auto_title)
                      : text('counsel.source')}
                  </span>
                </Action>
              )
            })}
          </div>
        )}
        {expanded && record.completionEvidence && <span>{record.completionEvidence}</span>}
        {state.error?.id === id && (
          <span className={styles.error} role="alert">
            {state.error.message}
          </span>
        )}
        {(!historical || (expanded && record.bossSessionId)) && (
          <div className={styles.footer} data-review={actionable && expanded}>
            {!historical && (
              <Action
                type="button"
                aria-expanded={expanded}
                data-primary={actionable && !expanded}
                onClick={toggle}
              >
                {text(
                  expanded
                    ? 'counsel.collapse'
                    : actionable
                      ? 'counsel.review'
                      : 'counsel.show_details',
                )}
              </Action>
            )}
            {actionable && expanded && (
              <div className={styles.actions}>
                <Action
                  type="button"
                  disabled={!!state.pending}
                  onClick={() =>
                    stage(desktopText(locale, 'counsel.revise_prompt', { id, title: record.title }))
                  }
                >
                  {text('counsel.revise')}
                </Action>
                <Action
                  type="button"
                  data-primary="true"
                  disabled={!!state.pending}
                  onClick={() => void advice.decide(session, record, 'approve')}
                >
                  {text('counsel.approve')}
                </Action>
              </div>
            )}
            {failed && approvedRevision != null && (
              <Action
                type="button"
                data-primary="true"
                onClick={() =>
                  stage(
                    desktopText(locale, 'counsel.retry_prompt', { id, revision: approvedRevision }),
                  )
                }
              >
                {text('counsel.retry')}
              </Action>
            )}
            {record.bossSessionId && (status === 'sent' || expanded) && (
              <Action type="button" data-link="true" onClick={openBoss}>
                {text('counsel.open_boss')}
              </Action>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
