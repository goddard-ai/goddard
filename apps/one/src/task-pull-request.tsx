import type { AgentSession, WakuClient, PullRequestSummary } from '@waku/client'
import { Tooltip } from 'one/ui'
import { useEffect, useRef, useState, useContext } from 'react'
import { createButton } from 'onyxia/pandacss'
import { KeyboardMenuPopup } from './git-row-menu'
import { DesktopLanguage, desktopText } from './desktop-language'
import { usePullRequestUnread } from './github-inbox'
import rowStyles from './task-row.style'
import styles from './task-pull-request.style'
import { requestClass } from './sidebar-pull-request'
import {
  invalidateSidebarPullRequests,
  readSidebarPullRequest,
  sidebarPullRequestTooltip,
  type SidebarPullRequestBadge,
} from './sidebar-pull-request'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'

export function useTaskPullRequest(
  task: AgentSession,
  modelClient?: WakuClient | null,
  pullRequestPath?: string | null,
  showPullRequests?: boolean,
  pullRequestScope?: object | null,
) {
  const cwd =
    task.workspace?.kind === 'worktree'
      ? task.workspace.path
      : task.workspace?.kind === 'newWorktree'
        ? null
        : pullRequestPath
  const prScope = pullRequestScope ?? modelClient
  const [savedPullRequest, setSavedPullRequest] = useState<{
    taskId: string
    scope: object
    cwd: string
    badge: SidebarPullRequestBadge | null
  } | null>(null)
  const previousPullRequest = useRef<{
    client: WakuClient
    cwd: string
    status: AgentSession['status']
    lastReply: AgentSession['last_reply_at']
  } | null>(null)
  useEffect(() => {
    if (!showPullRequests || !cwd || !modelClient || !prScope || task.boss_managed) return
    const previous = previousPullRequest.current
    if (
      previous &&
      previous.client === modelClient &&
      previous.cwd === cwd &&
      (previous.status !== task.status || previous.lastReply !== task.last_reply_at)
    )
      invalidateSidebarPullRequests(modelClient, cwd)
    previousPullRequest.current = {
      client: modelClient,
      cwd,
      status: task.status,
      lastReply: task.last_reply_at,
    }
    let active = true
    let running = false
    let again = false
    async function refresh() {
      if (!active || !modelClient?.connected) return
      if (running) {
        again = true
        return
      }
      running = true
      try {
        const badge = await readSidebarPullRequest(modelClient, task, cwd!, () => active)
        if (active && modelClient.connected)
          setSavedPullRequest({
            taskId: task.id,
            scope: prScope!,
            cwd: cwd!,
            badge,
          })
      } catch {
        if (active && modelClient.connected)
          setSavedPullRequest({
            taskId: task.id,
            scope: prScope!,
            cwd: cwd!,
            badge: null,
          })
      } finally {
        running = false
        if (active && again) {
          again = false
          void refresh()
        }
      }
    }
    const invalidate = () => {
      invalidateSidebarPullRequests(modelClient, cwd!)
      // Let all rows sharing this checkout evict stale entries before starting one shared read.
      queueMicrotask(refresh)
    }
    const unsubscribe = subscribeWorkspaceInvalidation(modelClient, task.id, invalidate, cwd)
    const timer = setInterval(refresh, 300_000)
    window.addEventListener('focus', refresh)
    void refresh()
    return () => {
      active = false
      unsubscribe()
      clearInterval(timer)
      window.removeEventListener('focus', refresh)
    }
  }, [
    showPullRequests,
    cwd,
    modelClient,
    prScope,
    task.id,
    task.project_id,
    task.status,
    task.last_reply_at,
    task.history_generation,
    task.workspace?.kind === 'worktree' ? task.workspace.branch : null,
    task.boss_managed,
  ])
  return showPullRequests &&
    savedPullRequest &&
    savedPullRequest.taskId === task.id &&
    !task.boss_managed &&
    savedPullRequest.scope === prScope &&
    savedPullRequest.cwd === cwd
    ? savedPullRequest.badge
    : null
}

function badgeColor(badge: SidebarPullRequestBadge) {
  return badge.state === 'open'
    ? rowStyles.pullOpen
    : badge.state === 'draft'
      ? rowStyles.pullDraft
      : badge.state === 'merged'
        ? rowStyles.pullMerged
        : rowStyles.pullClosed
}

function PullIcon({ state, size }: { state: SidebarPullRequestBadge['state']; size: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="18" cy="18" r="3" />
      <circle cx="6" cy="6" r="3" />
      {state === 'open' ? (
        <>
          <path d="M13 6h3a2 2 0 0 1 2 2v7" />
          <path d="M6 9v12" />
        </>
      ) : state === 'draft' ? (
        <>
          <path d="M18 6V5M18 11v-1M6 9v12" />
        </>
      ) : state === 'merged' ? (
        <path d="M6 21V9a9 9 0 0 0 9 9" />
      ) : (
        <>
          <path d="m15.5 3.5 5 5m-5 0 5-5M18 11.62V15M6 9v12" />
        </>
      )}
    </svg>
  )
}
function BadgeContent({
  badge,
  unread,
  header,
}: {
  badge: SidebarPullRequestBadge
  unread: boolean
  header?: boolean
}) {
  const mark = (
    kind: 'check' | 'pending' | 'failure' | 'changes' | 'review',
    className: string,
  ) => (
    <svg
      className={className}
      width="11.5"
      height="11.5"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {kind === 'check' ? (
        <path d="M20 6 9 17l-5-5" />
      ) : kind === 'pending' ? (
        <>
          <path d="M5 22h14M5 2h14" />
          <path d="M17 22v-4.172a2 2 0 0 0-.586-1.414L12 12l-4.414 4.414A2 2 0 0 0 7 17.828V22M7 2v4.172a2 2 0 0 0 .586 1.414L12 12l4.414-4.414A2 2 0 0 0 17 6.172V2" />
        </>
      ) : kind === 'failure' ? (
        <path d="m6 6 12 12M18 6 6 18" />
      ) : kind === 'changes' ? (
        <>
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z" />
          <path d="M14 2v6h6M9 13h6M12 10v6M9 19h6" />
        </>
      ) : (
        <>
          <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
          <circle cx="12" cy="12" r="3" />
        </>
      )}
    </svg>
  )
  return (
    <>
      {unread && <span className={rowStyles.pullUnread} />}
      <PullIcon state={badge.state} size={header ? 12.5 : 12} />
      <span>
        #{badge.number}
        {!header && badge.others ? ` +${badge.others}` : ''}
      </span>
      {badge.checkStatus &&
        mark(
          badge.checkStatus === 'passing'
            ? 'check'
            : badge.checkStatus === 'pending'
              ? 'pending'
              : 'failure',
          badge.checkStatus === 'passing'
            ? rowStyles.checkPassing
            : badge.checkStatus === 'pending'
              ? rowStyles.checkPending
              : rowStyles.checkFailing,
        )}
      {badge.reviewDecision &&
        mark(
          badge.reviewDecision === 'approved'
            ? 'check'
            : badge.reviewDecision === 'changesRequested'
              ? 'changes'
              : 'review',
          badge.reviewDecision === 'approved'
            ? rowStyles.checkPassing
            : badge.reviewDecision === 'changesRequested'
              ? rowStyles.checkFailing
              : rowStyles.checkPending,
        )}
    </>
  )
}
export function PullRequestBadge({ badge }: { badge: SidebarPullRequestBadge }) {
  const unread = usePullRequestUnread(badge.urls)
  const color = badgeColor(badge)
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        render={<span />}
        className={`${rowStyles.pullRequest} ${color}`}
        aria-hidden="true"
      >
        <BadgeContent badge={badge} unread={unread} />
      </Tooltip.Trigger>
      <Tooltip.Popup className={rowStyles.pullTooltip} side="bottom" sideOffset={6}>
        {sidebarPullRequestTooltip(badge, unread)}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

const Primary = createButton(() => styles.primary)
const Choose = createButton(() => styles.choose)

export function TaskPullRequest({
  client,
  task,
  cwd,
  open,
}: {
  client: WakuClient
  task: AgentSession
  cwd: string
  open(entry: PullRequestSummary): void
}) {
  const badge = useTaskPullRequest(task, client, cwd, true)
  const unread = usePullRequestUnread(badge?.urls)
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const choose = desktopText(useContext(DesktopLanguage), 'github.more_pull_requests')
  if (!badge) return null
  const label = sidebarPullRequestTooltip(badge, unread)
  return (
    <div className={styles.group}>
      <Tooltip.Root>
        <Tooltip.Trigger
          render={<Primary type="button" aria-label={label} onClick={() => open(badge.primary)} />}
        >
          <span className={badgeColor(badge)}>
            <span className={styles.content}>
              <BadgeContent badge={badge} unread={unread} header />
            </span>
          </span>
        </Tooltip.Trigger>
        <Tooltip.Popup className={rowStyles.pullTooltip} side="bottom" sideOffset={6}>
          {label}
        </Tooltip.Popup>
      </Tooltip.Root>
      {!!badge.additional.length && (
        <>
          <Tooltip.Root>
            <Tooltip.Trigger
              render={
                <Choose
                  type="button"
                  aria-label={choose}
                  aria-haspopup="menu"
                  aria-expanded={!!anchor}
                  onClick={(event) => setAnchor(anchor ? null : event.currentTarget)}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing || event.key !== 'ArrowDown') return
                    event.preventDefault()
                    event.stopPropagation()
                    setAnchor(event.currentTarget)
                  }}
                />
              }
            >
              +{badge.additional.length}
              <svg
                width="10"
                height="10"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="m6 9 6 6 6-6" />
              </svg>
            </Tooltip.Trigger>
            <Tooltip.Popup className={rowStyles.pullTooltip} side="bottom">
              {choose}
            </Tooltip.Popup>
          </Tooltip.Root>
          {anchor && (
            <KeyboardMenuPopup
              anchor={anchor}
              label={choose}
              align="end"
              actions={badge.additional.map((entry) => ({
                label: '#' + entry.number + ' — ' + entry.title,
                icon: <PullIcon size={14} state={requestClass(entry)} />,
                run: () => open(entry),
              }))}
              close={(restore) => {
                setAnchor(null)
                if (restore && document.body?.contains(anchor)) anchor.focus()
              }}
            />
          )}
        </>
      )}
    </div>
  )
}
