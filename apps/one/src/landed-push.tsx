import { Tooltip } from 'one/ui'
import toolbar from './workspace-review-toolbar.style'
import type { WakuClient } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { createContext, useContext, useEffect, useRef, useState } from 'react'
import { ShowPushFailure } from './base-push-dialog'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { pendingGitOperation, requireClearGitJournal, watchGitCheckout } from './git-operation'
import { BasePushFailure, pushLandedBase } from './landed-push-action'
import { refreshLandedStatus, watchLandedStatus, type LandedStatus } from './landed-status'
import styles from './landed-push.style'

export const LandedActions = createContext<{
  autoFetch: boolean
  notify: (message: string) => void
  archive?: { client: WakuClient; taskId: string; run: () => void }
} | null>(null)

const Action = createButton(() => styles.action)

export function LandedPush({
  client,
  taskId,
  cwd,
  base,
  current,
  checkout,
}: {
  client: WakuClient
  taskId: string
  cwd: string
  base: string
  current: () => boolean
  checkout: string
}) {
  const locale = useContext(DesktopLanguage)
  const actions = useContext(LandedActions)
  const showFailure = useContext(ShowPushFailure)
  const [upstream, setUpstream] = useState<LandedStatus>(null)
  const [pushing, setPushing] = useState(false)
  const busy = useRef(false)
  const mounted = useRef(false)
  const scope = useRef(client)
  scope.current = client
  const latest = useRef(current)
  latest.current = current
  useEffect(() => {
    mounted.current = true
    const stop = watchLandedStatus(client, taskId, cwd, base, setUpstream, actions?.autoFetch)
    return () => {
      mounted.current = false
      stop()
    }
  }, [client, taskId, cwd, base, actions?.autoFetch])

  async function push() {
    if (busy.current || !upstream || upstream.ahead === 0 || !current()) return
    const origin = scope.current
    const visit = watchGitCheckout(
      client,
      () => mounted.current && scope.current === origin && current() && latest.current(),
    )
    busy.current = true
    setPushing(true)
    const refresh = () => refreshLandedStatus(client, cwd, base)
    try {
      const pushed = await pushLandedBase(
        client,
        cwd,
        base,
        upstream.name,
        () => {
          requireClearGitJournal(localStorage, checkout)
          return visit.current()
        },
        checkout,
        { storage: localStorage, origin: checkout },
      )
      if (visit.current())
        actions?.notify(
          desktopText(locale, pushed ? 'push_base.pushed' : 'push_base.up_to_date', {
            base,
            upstream: upstream.name,
          }),
        )
    } catch (cause) {
      if (!visit.current()) return
      if (cause instanceof BasePushFailure && showFailure?.(cause, refresh)) return
      actions?.notify(cause instanceof Error ? cause.message : 'Could not confirm the push.')
    } finally {
      visit.stop()
      busy.current = false
      if (mounted.current) setPushing(false)
    }
  }

  if (pushing || upstream?.pushing)
    return (
      <span role="status" className={styles.status}>
        <GitActionIcon size={11} name="loading" />
        {desktopText(locale, 'commit.pushing')}
      </span>
    )
  if (!upstream) return null
  if (upstream.ahead !== 0) {
    const title = desktopText(locale, 'push_base.tooltip', { base, upstream: upstream.name })
    return (
      <Tooltip.Root>
        <Tooltip.Trigger
          render={<Action type="button" aria-label={title} onClick={() => void push()} />}
        >
          <GitActionIcon size={11} name="push" />
          {desktopText(locale, 'push_base.button')}
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip}>{title}</Tooltip.Popup>
      </Tooltip.Root>
    )
  }
  const archive = actions?.archive
  return (
    <>
      <span className={styles.pushed}>
        <span className={styles.success}>
          <GitActionIcon size={11} name="circle-check" />
        </span>
        {desktopText(locale, 'push_base.pushed_chip')}
      </span>
      {archive?.client === client && archive.taskId === taskId && (
        <Action
          type="button"
          onClick={() => {
            if (current() && client.connected && !pendingGitOperation(checkout)) archive.run()
          }}
        >
          <GitActionIcon size={11} name="archive" />
          {desktopText(locale, 'session.archive')}
        </Action>
      )}
    </>
  )
}
