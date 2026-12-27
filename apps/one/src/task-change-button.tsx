import type { AgentSession, WakuClient } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { Tooltip } from 'one/ui'
import { useContext, useEffect, useState } from 'react'
import { branchBusy } from './branch-choice'
import { DesktopLanguage, desktopText } from './desktop-language'
import type { TaskReviewRequest } from './workspace-review-data'
import { watchTaskChangeCounts, type ChangeCounts } from './task-change-counts'
import toolbar from './git-panel-toggle.style'
import styles from './task-change-button.style'

const Changes = createButton(() => styles.button)

export function TaskChangeButton({ client, task, cwd, onReview }: {
  client: WakuClient
  task: Pick<AgentSession, 'id' | 'status'>
  cwd: string
  onReview(request: TaskReviewRequest): void
}) {
  const locale = useContext(DesktopLanguage)
  const [result, setResult] = useState<{
    client: WakuClient; taskId: string; cwd: string; counts: ChangeCounts
  } | null>(null)
  const taskId = task.id
  const busy = branchBusy(task.status)
  useEffect(() => {
    const watcher = watchTaskChangeCounts(client, taskId, cwd, counts =>
      setResult(counts ? { client, taskId, cwd, counts } : null),
    )
    window.addEventListener('focus', watcher.refresh)
    return () => {
      window.removeEventListener('focus', watcher.refresh)
      watcher.dispose()
    }
  }, [client, taskId, cwd, busy])
  if (result?.client !== client || result.cwd !== cwd || result.taskId !== taskId) return null
  const { additions, deletions } = result.counts
  const label = desktopText(locale, 'environment.changes')
  const added = additions > 0 ? '+' + additions : ''
  const removed = deletions > 0 ? '-' + deletions : ''
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={
        <Changes type="button" aria-label={[label, added, removed].filter(Boolean).join(' ')}
          onClick={() => {
            if (client.connected)
              onReview({ id: crypto.randomUUID(), client, cwd, taskId, source: 'uncommitted' })
          }}
        />
      }>
        {added && <span className={styles.additions}>{added}</span>}
        {removed && <span className={styles.deletions}>{removed}</span>}
      </Tooltip.Trigger>
      <Tooltip.Popup className={toolbar.tip} side="bottom">{label}</Tooltip.Popup>
    </Tooltip.Root>
  )
}
