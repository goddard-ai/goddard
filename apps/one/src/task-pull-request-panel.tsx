import type { WakuClient } from '@waku/client'
import { useContext, useLayoutEffect, useState } from 'react'
import { DesktopSidePanel } from './desktop-side-panel'
import { DesktopLanguage, desktopText } from './desktop-language'
import type { InboxDetail } from './github-inbox-detail-data'
import { GithubInboxDetail } from './github-inbox-detail'
import { SurfaceStrip } from './surface-chooser'
import { readTaskPullRequest, type TaskPullRequestTab } from './task-pull-request-tab'
import styles from './pasted-text-attachment.style'

export function TaskPullRequestPanel({
  client,
  tab,
  valid,
  openRun,
  startTask,
  fixTask,
}: {
  client?: WakuClient | null
  tab: TaskPullRequestTab
  valid(): boolean
  openRun?(item: InboxDetail, run: number): void
  startTask(item: InboxDetail, fixChecks: boolean): void
  fixTask(item: InboxDetail, repo: string, current: () => boolean): Promise<void>
}) {
  const unavailable = desktopText(useContext(DesktopLanguage), 'github.unavailable')
  const [view, setView] = useState<{
    result?: NonNullable<Awaited<ReturnType<typeof readTaskPullRequest>>>
    current: () => boolean
    refresh: () => void
    failed?: boolean
  }>()
  useLayoutEffect(() => {
    if (!client) {
      setView(undefined)
      return
    }
    let active = true
    const current = () => active && client.connected && valid()
    let revision = 0
    const refresh = () => {
      if (!current()) return
      const request = ++revision
      const latest = () => request === revision && current()
      void readTaskPullRequest(client, tab, latest)
        .then((result) => {
          if (result && latest()) setView({ result, current, refresh })
        })
        .catch(() => {
          if (latest())
            setView((previous) => ({
              ...previous,
              current,
              refresh,
              failed: true,
            }))
        })
    }
    setView({ current, refresh })
    refresh()
    return () => {
      active = false
    }
  }, [client, tab])
  return (
    <DesktopSidePanel surface="pullRequest" aria-label={tab.label} className={styles.panel}>
      <SurfaceStrip focusActive />
      {!client?.connected || !view?.current() || (!view.result && view.failed) ? (
        <div role="alert" className={styles.status}>
          {unavailable}
        </div>
      ) : (
        <GithubInboxDetail
          openRun={openRun}
          panelComment={tab.comment}
          startTask={startTask}
          fixTask={(item) => fixTask(item, view.result!.repo, view.current)}
          result={view.result?.detail ?? null}
          error={null}
          client={client}
          current={view.current}
          refresh={view.refresh}
          refreshError={view.failed ? unavailable : null}
          thread={{
            repo: view.result?.repo ?? '',
            url: tab.url,
            repoUrl: tab.url,
          }}
          owner={null}
        />
      )}
    </DesktopSidePanel>
  )
}
