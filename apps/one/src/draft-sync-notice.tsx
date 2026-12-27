import type { CustomCommand } from '@waku/client'
import { Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState } from 'react'
import { checkoutJournalsClear } from './branch-choice'
import { DesktopLanguage, desktopText } from './desktop-language'
import {
  draftSyncScript,
  draftSyncSummary,
  watchDraftSync,
  type Divergence,
  type DraftTarget,
} from './draft-sync'
import { GitActionIcon } from './git-action-icon'
import { gitPanelFor, pendingGitOperation } from './git-operation'
import toolbar from './workspace-review-toolbar.style'
import styles from './draft-sync-notice.style'

const Action = createButton(() => styles.action)
type Props = DraftTarget & {
  taskId: string
  daemon: string
  merge: boolean
  autoFetch: boolean
  running: boolean
  current: () => boolean
  notify: (message: string) => void
  run: (command: CustomCommand) => void
}

export function DraftSyncNotice(props: Props) {
  const { client, cwd, planned, taskId, daemon, merge, autoFetch, running } = props
  const locale = useContext(DesktopLanguage)
  const [status, setStatus] = useState<Divergence | null | 'refreshing'>(null)
  const watcher = useRef<ReturnType<typeof watchDraftSync> | null>(null)
  const checking = useRef(false)
  const latest = useRef(props)
  latest.current = props
  useEffect(() => {
    setStatus(null)
    const subscription = watchDraftSync({ client, cwd, planned }, taskId, autoFetch, setStatus)
    watcher.current = subscription
    return () => {
      subscription.stop()
      watcher.current = null
    }
  }, [client, cwd, planned, taskId, autoFetch])

  const info = status === 'refreshing' ? null : status
  const script = info && draftSyncScript(info, merge)
  const name = desktopText(locale, info?.behind ? 'sync.pull' : 'sync.push')
  const hint = script && desktopText(locale, 'sync.command_hint', { command: script })
  async function sync() {
    const subscription = watcher.current
    if (!subscription || !script || !info || checking.current || running || !props.current()) return
    checking.current = true
    try {
      if (
        !(await subscription.confirm(info)) ||
        subscription !== watcher.current ||
        !props.current() ||
        !client.connected ||
        latest.current.running ||
        latest.current.merge !== merge
      )
        return
      const checkout = JSON.stringify([daemon, cwd])
      const panel = gitPanelFor(checkout)
      if (
        pendingGitOperation(checkout) ||
        (panel && !panel.available()) ||
        !checkoutJournalsClear(client, taskId, cwd, daemon, localStorage)
      ) {
        props.notify('Another Git operation needs attention.')
        return
      }
      props.run({
        id: crypto.randomUUID(),
        name,
        script,
        icon: info.behind ? 'refresh' : 'cloud_upload',
        close_on_success: true,
      })
    } catch {
      props.notify('Could not start Git sync.')
    } finally {
      checking.current = false
    }
  }

  return (
    <div className={styles.slot}>
      {status && (
        <div className={styles.strip}>
          <GitActionIcon size={12} name={!info ? 'loading' : info.behind ? 'download' : 'push'} />
          <span className={styles.summary}>
            {info ? draftSyncSummary(locale, info) : desktopText(locale, 'sync.refreshing')}
          </span>
          {info && hint && (
            <Tooltip.Root>
              <Tooltip.Trigger
                render={<Action type="button" disabled={running} onClick={() => void sync()} />}
              >
                <GitActionIcon size={11} name={info.behind ? 'sync' : 'push'} />
                {name}
              </Tooltip.Trigger>
              <Tooltip.Popup className={toolbar.tip}>{hint}</Tooltip.Popup>
            </Tooltip.Root>
          )}
        </div>
      )}
    </div>
  )
}
