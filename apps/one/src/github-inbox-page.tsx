import type { AgentSession, NotificationThread, Project, PullRequestSummary, WakuClient } from '@waku/client'
import { NSWorkspace } from 'one/macos/AppKit'
import { AlertDialog, Input } from 'one/ui'
import { useEffect, useMemo, useRef, useState } from 'react'
import { gitFilterKey } from './git-shortcuts'
import { useGitShortcuts } from './use-git-shortcuts'
import { useGithubInbox } from './github-inbox'
import styles from './github-inbox-page.style'
import dialog from './archive-dialog.style'
import { InboxIcon as Icon } from './github-inbox-icons'
import { githubNotificationReasons as reasons } from './github-inbox-reasons'
import { loadInboxDetail, readInboxDetail, resolveInboxProjects, type InboxDetail } from './github-inbox-detail-data'
import { GithubInboxDetail } from './github-inbox-detail'
import { discoverInboxOwnedPullRequests, findInboxPullRequestOwner } from './github-inbox-owner'

function subjectIcon(type: NotificationThread['subjectType']) {
  switch (type) {
    case 'pullRequest':
      return 'pull'
    case 'issue':
      return 'issue'
    case 'discussion':
      return 'discussion'
    case 'release':
      return 'release'
    case 'commit':
      return 'commit'
    case 'checkSuite':
    case 'workflowRun':
      return 'workflow'
    case 'repositoryInvitation':
      return 'invitation'
    case 'repositoryVulnerabilityAlert':
      return 'security'
    default:
      return 'bell'
  }
}
function age(updated: number) {
  const seconds = Math.max(0, Math.floor(Date.now() / 1000 - updated))
  if (seconds < 60) return 'now'
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`
  return `${Math.floor(seconds / 86400)}d`
}
export function inboxGroups(threads: readonly NotificationThread[], query: string) {
  const needle = query.trim().toLowerCase()
  const groups = new Map<string, NotificationThread[]>()
  for (const thread of threads) {
    if (
      needle &&
      ![thread.repo, thread.title, reasons[thread.reason] ?? 'Activity'].some((value) =>
        value.toLowerCase().includes(needle),
      )
    )
      continue
    const group = groups.get(thread.repo) ?? []
    group.push(thread)
    groups.set(thread.repo, group)
  }
  return [...groups].sort(
    (a, b) =>
      b[1].reduce((max, t) => Math.max(max, t.updatedAt), 0) -
      a[1].reduce((max, t) => Math.max(max, t.updatedAt), 0),
  )
}

export function GithubInboxSidebar({ open, toggle }: { open: boolean; toggle(): void }) {
  const { snapshot } = useGithubInbox()
  const unread = snapshot.threads.filter((thread) => thread.unread).length
  return (
    <button
      type="button"
      className={`${styles.sidebar} ${open ? styles.selected : ''}`}
      onClick={toggle}
      aria-current={open ? 'page' : undefined}
    >
      <Icon name="inbox" /> Inbox <span className={styles.spacer} />
      {unread > 0 && (
        <span className={styles.sidebarCount} aria-label={`${unread} unread notifications`}>
          {unread}
        </span>
      )}
    </button>
  )
}

export function GithubInboxPage({ openRun, close, client, projects, tasks, owner, startTask, fixTask, fixOwnedTask }: {
  openRun?(item: InboxDetail, run: number): void
  close(): void
  client: WakuClient | null
  projects: readonly Project[]
  tasks: readonly AgentSession[]
  owner: string | null
  startTask(item: InboxDetail, fixChecks: boolean): void
  fixTask(item: InboxDetail, repo: string, current: () => boolean): Promise<void>
  fixOwnedTask(task: AgentSession, summary: PullRequestSummary, projectPath: string): void
}) {
  const { store, snapshot } = useGithubInbox()
  const keys = useGitShortcuts('InboxPage', store)
  useEffect(() => {
    store?.refresh()
  }, [store])
  const [query, setQuery] = useState('')
  const [confirmDone, setConfirmDone] = useState<NotificationThread | null>(null)
  const rows = useRef(new Map<string, HTMLButtonElement>())
  const filter = useRef<HTMLInputElement>(null)
  const returnFocus = useRef<string | null>(null)
  const request = useRef(0)
  const [detail, setDetail] = useState<{ thread: NotificationThread; result: InboxDetail | null; error: string | null } | null>(null)
  const [refreshError, setRefreshError] = useState<string | null>(null)
  const [repoState, setRepoState] = useState<{
    client: WakuClient; projectKey: string; repos: Map<string, Project[]>
  } | null>(null)
  const [ownedState, setOwnedState] = useState<{
    client: WakuClient | null; scope: string; keys: Set<string>
  }>(() => ({ client: null, scope: '', keys: new Set() }))
  const [fixing, setFixing] = useState<string | null>(null)
  const fixingRef = useRef<number | null>(null)
  const [fixError, setFixError] = useState<string | null>(null)
  const projectKey = JSON.stringify(projects.map((project) => [project.id, project.path, project.kind]))
  const repoProjects =
    repoState?.client === client && repoState.projectKey === projectKey ? repoState.repos : null
  const taskKey = JSON.stringify(
    tasks.map((task) => [
      task.id, task.project_id, task.workspace, task.archived_at, task.boss_managed, task.incognito,
      task.status, task.last_reply_at, task.history_generation, task.detail_loaded,
      task.turns[0]?.started_at, task.turns.at(-1)?.completed_at,
    ]),
  )
  const currentKeys = useRef({ projectKey, taskKey })
  currentKeys.current = { projectKey, taskKey }
  useEffect(() => {
    setDetail(null)
    setFixing(null)
    fixingRef.current = null
    return () => { request.current++ }
  }, [client, projectKey])
  const unmatchedKeys = JSON.stringify(
    [...new Set(snapshot.threads.flatMap((thread) =>
      thread.subjectType === 'pullRequest' && thread.number != null &&
      repoProjects && !repoProjects.has(thread.repo.toLowerCase())
        ? [`${thread.repo.toLowerCase()}#${thread.number}`] : [],
    ))].sort(),
  )
  const discoveryScope = JSON.stringify([projectKey, taskKey, unmatchedKeys])
  const ownedPullRequests =
    ownedState.client === client && ownedState.scope === discoveryScope
      ? ownedState.keys : new Set<string>()
  useEffect(() => {
    let active = true
    setOwnedState({ client, scope: discoveryScope, keys: new Set() })
    const wanted = new Set<string>(JSON.parse(unmatchedKeys))
    if (client && wanted.size)
      void discoverInboxOwnedPullRequests(
        client, tasks, projects, wanted,
        () => active && client.connected && currentKeys.current.projectKey === projectKey &&
          currentKeys.current.taskKey === taskKey,
        (key) => setOwnedState((current) =>
          current.client === client && current.scope === discoveryScope
            ? { client, scope: discoveryScope, keys: new Set([...current.keys, key]) }
            : current,
        ),
      )
    return () => { active = false }
  }, [client, projectKey, taskKey, unmatchedKeys])
  useEffect(() => {
    let active = true
    setRepoState(null)
    if (client) void resolveInboxProjects(client, projects, () => active && client.connected)
      .then((repos) => { if (active && client.connected) setRepoState({ client, projectKey, repos }) })
    return () => { active = false }
  }, [client, projectKey])
  useEffect(() => {
    if (!detail && returnFocus.current) {
      const target = rows.current.get(returnFocus.current) ?? filter.current
      target?.focus()
      returnFocus.current = null
    }
  }, [detail])
  const groups = useMemo(() => inboxGroups(snapshot.threads, query), [snapshot.threads, query])
  const ids = groups.flatMap(([, threads]) => threads.map((thread) => thread.id))
  const unread = snapshot.threads.filter((thread) => thread.unread).length
  const fixNotification = (thread: NotificationThread) => {
    const matches = repoProjects?.get(thread.repo.toLowerCase())
    const key = `${thread.repo.toLowerCase()}#${thread.number}`
    if (
      !client || (!matches?.length && !ownedPullRequests.has(key)) ||
      thread.number == null || fixingRef.current !== null
    ) return
    setFixing(thread.id)
    setFixError(null)
    const visit = ++request.current
    fixingRef.current = visit
    const current = () => request.current === visit && client.connected &&
      currentKeys.current.projectKey === projectKey && currentKeys.current.taskKey === taskKey
    void (async () => {
      const owned = await findInboxPullRequestOwner(client, tasks, projects, thread, current)
      if (!current()) return
      if (owned) {
        fixOwnedTask(owned.task, owned.summary, owned.projectPath)
        return
      }
      if (!matches?.length) throw new Error('The task no longer owns this pull request.')
      const item = await readInboxDetail(client, matches[matches.length - 1]!, 'pullRequest', thread.number!, current)
      if (item && current()) await fixTask(item, thread.repo, current)
    })().catch((cause) => {
      if (current()) setFixError(cause instanceof Error ? cause.message : 'Could not prepare the task.')
    }).finally(() => {
      if (fixingRef.current === visit) {
        fixingRef.current = null
        setFixing(null)
      }
    })
  }
  const open = (thread: NotificationThread) => {
    fixingRef.current = null
    setFixing(null)
    const current = ++request.current
    if (thread.unread) void store?.markRead(thread.id)
    const url = thread.url ?? thread.repoUrl
    if (!client || thread.number == null || !['issue', 'pullRequest'].includes(thread.subjectType)) {
      if (url) NSWorkspace.shared.open(url)
      return
    }
    returnFocus.current = thread.id
    setRefreshError(null)
    setDetail({ thread, result: null, error: null })
    void loadInboxDetail(client, projects, thread, () => request.current === current).then((result) => {
      if (request.current !== current) return
      if (!result) {
        setDetail(null)
        if (url) NSWorkspace.shared.open(url)
      } else setDetail({ thread, result, error: null })
    }).catch(() => {
      if (request.current === current)
        setDetail({ thread, result: null, error: 'Could not load GitHub detail.' })
    })
  }
  if (detail) {
    const visit = request.current
    const current = () => request.current === visit && !!client?.connected
    return (
      <GithubInboxDetail
        {...detail}
        openRun={openRun}
        client={client}
        owner={owner}
        current={current}
        startTask={startTask}
        fixTask={(item) => fixTask(item, detail.thread.repo, current)}
        refreshError={refreshError}
        refresh={(item) => {
          if (!client) return
          setRefreshError(null)
          void readInboxDetail(
            client,
            { id: item.projectId, path: item.cwd },
            item.kind,
            item.detail.summary.number,
            current,
          )
            .then((result) => {
              if (result && current())
                setDetail((previous) => (previous ? { ...previous, result } : previous))
            })
            .catch(() => {
              if (current()) setRefreshError('Comment posted, but the detail could not refresh.')
            })
        }}
        back={() => {
          request.current++
          setDetail(null)
        }}
      />
    )
  }
  return (
    <section
      className={styles.page}
      aria-label="GitHub inbox"
      onBlur={keys.reset}
      onKeyDown={(event) => {
        if (confirmDone) return
        const action = gitFilterKey(
          keys, event, event.nativeEvent.isComposing, event.target === filter.current, !!query,
        )
        if (!action) return
        event.preventDefault()
        event.stopPropagation()
        if (action === 'clearFilter') setQuery('')
        if (action === 'dismissInbox') close()
      }}
    >
      <header className={styles.header}>
        Inbox {unread > 0 && <span className={styles.count}>{unread}</span>}
        <span className={styles.spacer} />
        {unread > 0 && (
          <button
            type="button"
            className={styles.action}
            disabled={snapshot.mutating}
            onClick={() => void store?.markAllRead()}
          >
            <Icon name="check" /> Mark all read
          </button>
        )}
      </header>
      <div className={styles.content}>
        <div className={styles.toolbar}>
          <Input
            ref={filter}
            className={styles.filter}
            autoFocus
            aria-label="Filter notifications"
            placeholder="Filter notifications"
            value={query}
            onValueChange={setQuery}
          />
          <span className={styles.spacer} />
          <button
            type="button"
            className={`${styles.action} ${snapshot.showRead ? styles.selected : ''}`}
            aria-pressed={snapshot.showRead}
            onClick={() => store?.setShowRead(!snapshot.showRead)}
          >
            <Icon name="eye" /> Show read
          </button>
          <button
            type="button"
            className={styles.action}
            aria-label="Refresh notifications"
            onClick={() => store?.refresh()}
          >
            <Icon name="refresh" />
          </button>
        </div>
        {snapshot.error && (
          <div role="alert" className={styles.error}>
            {snapshot.error}
          </div>
        )}
        {fixError && <div role="alert" className={styles.error}>{fixError}</div>}
        {groups.length === 0 ? (
          <div className={styles.empty}>
            {snapshot.availability === 'missingCli'
              ? 'Install GitHub CLI to view notifications.'
              : snapshot.availability === 'unauthenticated'
                ? 'Sign in to GitHub CLI to view notifications.'
                : snapshot.availability === 'unavailable'
                  ? 'GitHub notifications are unavailable.'
                  : !snapshot.loaded
                    ? 'Loading notifications…'
                    : query.trim()
                      ? 'No matching notifications.'
                      : 'No notifications.'}
          </div>
        ) : (
          <div className={styles.list}>
            {groups.map(([repo, threads]) => (
              <div key={repo}>
                <div className={`group ${styles.group}`}>
                  <span>{repo}</span>
                  {snapshot.threads.some((thread) => thread.repo === repo && thread.unread) && (
                    <span className={styles.count}>
                      {
                        snapshot.threads.filter((thread) => thread.repo === repo && thread.unread)
                          .length
                      }
                    </span>
                  )}
                  <span className={styles.spacer} />
                  <span className={styles.groupActions}>
                    {snapshot.threads.some((thread) => thread.repo === repo && thread.unread) && (
                      <button
                        type="button"
                        className={styles.action}
                        disabled={snapshot.mutating}
                        onClick={() => void store?.markRepoRead(repo)}
                      >
                        <Icon name="check" /> Mark read
                      </button>
                    )}
                  </span>
                </div>
                {threads.map((thread) => (
                  <div
                    key={thread.id}
                    className={`group ${styles.row} ${thread.unread ? '' : styles.read}`}
                    onClick={(event) => {
                      if (!(event.target as HTMLElement).closest('button')) open(thread)
                    }}
                  >
                    <span
                      className={thread.unread ? styles.dot : styles.dotEmpty}
                      aria-hidden="true"
                    />
                    <Icon name={subjectIcon(thread.subjectType)} />
                    {thread.number != null && (
                      <span className={styles.number}>#{thread.number}</span>
                    )}
                    <button
                      ref={(node) => {
                        if (node) rows.current.set(thread.id, node)
                        else rows.current.delete(thread.id)
                      }}
                      type="button"
                      className={styles.title}
                      aria-label={`${thread.unread ? 'Unread, ' : ''}${thread.title}, ${reasons[thread.reason] ?? 'Activity'}`}
                      onClick={() => open(thread)}
                      onKeyDown={(event) => {
                        const index = ids.indexOf(thread.id)
                        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                          event.preventDefault()
                          event.stopPropagation()
                          rows.current
                            .get(ids[index + (event.key === 'ArrowDown' ? 1 : -1)] ?? '')
                            ?.focus()
                        } else if (event.key === 'r' && thread.unread) {
                          event.preventDefault()
                          event.stopPropagation()
                          void store?.markRead(thread.id)
                        } else if (event.key === 'x') {
                          event.preventDefault()
                          event.stopPropagation()
                          setConfirmDone(thread)
                        }
                      }}
                    >
                      {thread.title}
                    </button>
                    <span className={styles.reason}>{reasons[thread.reason] ?? 'Activity'}</span>
                    <span className={styles.age}>{age(thread.updatedAt)}</span>
                    <span className={styles.actions}>
                      {thread.subjectType === 'pullRequest' && thread.number != null &&
                        (!!repoProjects?.get(thread.repo.toLowerCase())?.length ||
                          ownedPullRequests.has(`${thread.repo.toLowerCase()}#${thread.number}`)) && (
                        <button type="button" className={styles.action} disabled={fixing !== null}
                          aria-label={`Fix ${thread.title}`} onClick={() => fixNotification(thread)}>
                          <Icon name="wrench" /> {fixing === thread.id ? 'Preparing…' : 'Fix'}
                        </button>
                      )}
                      <button
                        type="button"
                        className={styles.action}
                        aria-label={`Open ${thread.title} in browser`}
                        onClick={() => NSWorkspace.shared.open(thread.url ?? thread.repoUrl)}
                      >
                        <Icon name="external" />
                      </button>
                      {thread.unread && (
                        <button
                          type="button"
                          className={styles.action}
                          disabled={snapshot.mutating}
                          aria-label={`Mark ${thread.title} read`}
                          onClick={() => void store?.markRead(thread.id)}
                        >
                          <Icon name="check" />
                        </button>
                      )}
                      <button
                        type="button"
                        className={styles.action}
                        disabled={snapshot.mutating}
                        aria-label={`Mark ${thread.title} done`}
                        onClick={() => setConfirmDone(thread)}
                      >
                        <Icon name="close" />
                      </button>
                    </span>
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}
      </div>
      {confirmDone && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) setConfirmDone(null)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={dialog.dialog}>
              <div className={dialog.header}>
                <AlertDialog.Title className={dialog.title}>
                  Mark “{confirmDone.title}” done?
                </AlertDialog.Title>
                <AlertDialog.Description className={dialog.description}>
                  This removes the notification from your GitHub inbox.
                </AlertDialog.Description>
              </div>
              <div className={dialog.buttons}>
                <button
                  type="button"
                  className={dialog.row}
                  onClick={() => {
                    void store?.markDone(confirmDone.id)
                    setConfirmDone(null)
                  }}
                >
                  Mark done
                </button>
                <AlertDialog.Close className={dialog.row}>Cancel</AlertDialog.Close>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </section>
  )
}
