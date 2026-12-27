import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useMemo, useRef, useState } from 'react'
import type { WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { LandingTasks } from './git-panel-toggle'
import { gitLandingQueue } from './git-landing-queue-state'
import styles from './git-landing-queue.style'

const Disclosure = createButton(() => styles.header)
const Action = createButton(() => styles.action)

export function GitLandingQueue({
  client,
  cwd,
  taskId,
  current,
}: {
  client: WakuClient
  cwd: string
  taskId: string
  current: () => boolean
}) {
  const locale = useContext(DesktopLanguage)
  const catalog = useContext(LandingTasks)
  const tasks = useRef(catalog)
  tasks.current = catalog
  const queue = useMemo(
    () => gitLandingQueue(client, cwd, taskId, locale, () => tasks.current(client)?.sessions ?? []),
    [client, cwd, taskId, locale],
  )
  useEffect(() => queue.start(), [queue])
  const { total, rows, error, unavailable } = useSnapshot(queue.state)
  const [expanded, setExpanded] = useState(true)
  if (!total && !error && !unavailable) return null
  return (
    <section className={styles.section}>
      {total > 0 && (
        <Disclosure
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded((value) => !value)}
        >
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d={expanded ? 'm6 9 6 6 6-6' : 'm9 6 6 6-6 6'} />
          </svg>
          {desktopText(locale, 'git_panel.land_queue')} ({total})
        </Disclosure>
      )}
      {expanded &&
        rows.map((row) => (
          <div key={row.id} className={styles.row}>
            <span className={styles.label}>{row.text}</span>
            {row.cancelable && !unavailable && (
              <Action
                type="button"
                aria-label={desktopText(locale, 'git_panel.land_cancel_queued') + ' · ' + row.text}
                onClick={() => {
                  if (current()) void queue.cancel(row.id)
                }}
              >
                {desktopText(locale, 'git_panel.land_cancel_queued')}
              </Action>
            )}
          </div>
        ))}
      {expanded && total > rows.length && (
        <span>
          {desktopText(locale, 'git_panel.land_queue_more', { count: total - rows.length })}
        </span>
      )}
      {(unavailable || error) && (
        <div className={styles.row} role="alert">
          <span className={styles.label}>
            {error ?? desktopText(locale, 'git_panel.land_status_unavailable')}
          </span>
          <Action
            type="button"
            onClick={() => {
              queue.state.error = null
              void queue.refresh()
            }}
          >
            {desktopText(locale, 'git_panel.land_refresh_status')}
          </Action>
        </div>
      )}
    </section>
  )
}
