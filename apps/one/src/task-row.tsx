import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import { ContextMenu, Input, Tooltip } from 'one/ui'
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { subscribe } from 'onyxia/valtio'
import type { createComposerDraftStore } from './composer-draft-store'
import { TaskStatus, taskStatusLabel } from './task-status'
import { sidebarDraftPreview, type SidebarTaskDetail } from './sidebar-task-detail'
import styles from './desktop-home.style'
import rowStyles from './task-row.style'
import { useSidebarOption } from './sidebar-option'
import { sidebarModelDetail, sidebarProviderModels } from './sidebar-model-detail'
import { providerMarks } from './provider-marks'
import {
  invalidateSidebarPullRequests,
  readSidebarPullRequest,
  sidebarPullRequestTooltip,
  type SidebarPullRequestBadge,
} from './sidebar-pull-request'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { usePullRequestUnread } from './github-inbox'

const marks: Record<
  string,
  {
    viewBox: string
    paths: readonly {
      d: string
      fillRule?: 'nonzero' | 'evenodd'
      clipRule?: 'nonzero' | 'evenodd'
      fillOpacity?: string
    }[]
  }
> = providerMarks

function ProviderMark({ name }: { name: keyof typeof providerMarks }) {
  const mark = marks[name]!
  return (
    <svg
      className={rowStyles.providerIcon}
      viewBox={mark.viewBox}
      fill="currentColor"
      aria-hidden="true"
    >
      {mark.paths.map((path, index) => (
        <path key={index} {...path} />
      ))}
    </svg>
  )
}

function DetailIcon({ icon }: { icon: SidebarTaskDetail['icon'] | 'fork' }) {
  if (icon === 'folder')
    return (
      <svg
        className={rowStyles.detailIcon}
        width="12"
        height="12"
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeWidth="1"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g transform="translate(1 1.5)">
          <path d="M10 6.85000818V3.35494282C10 2.33048619 9.16951381 1.5 8.14505718 1.5H6.05C5.7101663 1.50333179 5.39190119 1.33384149 5.205 1.05L4.8.45C4.61503877.169139834 4.30129316 0 3.965 0H1.71665232C.768571421 0 0 .768571421 0 1.71665232V6.90140835C0 7.78428614.715713862 8.5 1.59859165 8.5H8.35000818C9.2612735 8.5 10 7.7612735 10 6.85000818Z" />
          <path d="M2.5 4H8.2C9.19411255 4 10 4.80588745 10 5.8V6.16435612" />
        </g>
      </svg>
    )
  return (
    <svg
      className={rowStyles.detailIcon}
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
      {icon === 'branch' ? (
        <>
          <path d="M6 3v12" />
          <circle cx="18" cy="6" r="3" />
          <circle cx="6" cy="18" r="3" />
          <path d="M18 9a9 9 0 0 1-9 9" />
        </>
      ) : icon === 'server' ? (
        <>
          <rect x="3" y="4" width="18" height="6" rx="2" />
          <rect x="3" y="14" width="18" height="6" rx="2" />
          <path d="M7 7h.01M7 17h.01" />
        </>
      ) : icon === 'chat' ? (
        <path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z" />
      ) : icon === 'user' ? (
        <>
          <circle cx="12" cy="8" r="5" />
          <path d="M20 21a8 8 0 0 0-16 0" />
        </>
      ) : icon === 'fork' ? (
        <>
          <path d="M2 12h9L21 2M13 2h8v8M13 14l8 8M13 22h8v-8" />
        </>
      ) : null}
    </svg>
  )
}

function TaskDetail({
  detail,
  worktree,
  model,
  pullRequest,
}: {
  detail?: SidebarTaskDetail | null
  worktree: boolean
  model?: { label: string; icon: keyof typeof providerMarks }
  pullRequest?: SidebarPullRequestBadge | null
}) {
  return (
    <span className={rowStyles.detail}>
      {model ? (
        <>
          <ProviderMark name={model.icon} />
          <span className={rowStyles.detailText}>{model.label}</span>
        </>
      ) : (
        detail && (
          <>
            <DetailIcon icon={detail.icon} />
            <span className={rowStyles.detailText}>{detail.label}</span>
          </>
        )
      )}
      <span className={rowStyles.spacer} />
      {worktree && <DetailIcon icon="fork" />}
      {pullRequest && <PullRequestBadge badge={pullRequest} />}
    </span>
  )
}

function PullRequestBadge({ badge }: { badge: SidebarPullRequestBadge }) {
  const unread = usePullRequestUnread(badge.urls)
  const color =
    badge.state === 'open'
      ? rowStyles.pullOpen
      : badge.state === 'draft'
        ? rowStyles.pullDraft
        : badge.state === 'merged'
          ? rowStyles.pullMerged
          : rowStyles.pullClosed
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
    <Tooltip.Root>
      <Tooltip.Trigger
        render={<span />}
        className={`${rowStyles.pullRequest} ${color}`}
        aria-hidden="true"
      >
        {unread && <span className={rowStyles.pullUnread} />}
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
          <circle cx="18" cy="18" r="3" />
          <circle cx="6" cy="6" r="3" />
          {badge.state === 'open' ? (
            <>
              <path d="M13 6h3a2 2 0 0 1 2 2v7" />
              <path d="M6 9v12" />
            </>
          ) : badge.state === 'draft' ? (
            <>
              <path d="M18 6V5M18 11v-1M6 9v12" />
            </>
          ) : badge.state === 'merged' ? (
            <path d="M6 21V9a9 9 0 0 0 9 9" />
          ) : (
            <>
              <path d="m15.5 3.5 5 5m-5 0 5-5M18 11.62V15M6 9v12" />
            </>
          )}
        </svg>
        <span>
          #{badge.number}
          {badge.others ? ` +${badge.others}` : ''}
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
      </Tooltip.Trigger>
      <Tooltip.Popup className={rowStyles.pullTooltip} side="bottom" sideOffset={6}>
        {sidebarPullRequestTooltip(badge, unread)}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

function DraftPreview({ text, color }: { text: string; color: 'subtle' | 'accent' | 'loud' }) {
  return (
    <span
      className={`${rowStyles.draft} ${color === 'accent' ? rowStyles.draftAccent : color === 'loud' ? rowStyles.draftLoud : rowStyles.draftSubtle}`}
    >
      <svg
        className={rowStyles.detailIcon}
        width="12"
        height="12"
        viewBox="0 0 14 14"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <g transform="translate(1.7999 1.7996)">
          <path d="M9.97067244,2.50249341 C10.5431945,1.93011496 10.5433109,1.00198974 9.97093243,0.4294677 C9.39855399,-0.14305434 8.47042877,-0.143170755 7.89790672,0.429207679 L0.957833635,7.3708408 C0.837097052,7.49122357 0.747808099,7.63944323 0.6978279,7.80245032 L0.010892747,10.0655402 C-0.0164882603,10.1571638 0.00863515559,10.2564227 0.0763082152,10.3239872 C0.143981275,10.3915516 0.243280439,10.4165155 0.334859893,10.3889874 L2.59846982,9.70257223 C2.76132138,9.65304179 2.90952676,9.56429712 3.03007935,9.44412653 L9.97067244,2.50249341 Z" />
          <line x1="6.76012162" y1="1.56023263" x2="8.84016751" y2="3.64027851" />
        </g>
      </svg>
      <span className={rowStyles.detailText}>{text}</span>
    </span>
  )
}

export function taskTitle(title: string, automaticTitle: string | null | undefined) {
  const explicitTitle = title.trim()
  if (explicitTitle && explicitTitle !== 'New task') return explicitTitle
  return automaticTitle?.trim() || 'New Task'
}

export function TaskRow({
  task,
  selected,
  batchSelected,
  remote,
  detail,
  modelClient,
  draftStore,
  showDraft = false,
  draftColor = 'subtle',
  pullRequestPath,
  pullRequestScope,
  showPullRequests = false,
  targetCount = 1,
  allPinned,
  onBatchSelect,
  onShiftPin,
  unread,
  onSelect,
  onRename,
  onCopyDirectory,
  onMoveToWorktree,
  moveCount = 0,
  onReclaim,
  onArchive,
  onMarkUnread,
  onTogglePin,
  onRowPin,
  onRowArchive,
  onSweep,
  pinPending,
  dormant,
  onRestore,
  relatedAbove = false,
  relatedBelow = false,
}: {
  task: AgentSession
  selected: boolean
  remote?: { name: string; status: string | null; showHost?: boolean }
  detail?: SidebarTaskDetail | null
  modelClient?: WakuClient | null
  draftStore?: ReturnType<typeof createComposerDraftStore> | null
  showDraft?: boolean
  draftColor?: 'subtle' | 'accent' | 'loud'
  pullRequestPath?: string | null
  pullRequestScope?: object | null
  showPullRequests?: boolean
  batchSelected?: boolean
  targetCount?: number
  allPinned?: boolean
  onBatchSelect?: (range: boolean) => void
  onShiftPin?: () => void
  unread: boolean
  onSelect: () => void
  onRename: (title: string) => Promise<void>
  onCopyDirectory: () => void
  onMoveToWorktree?: () => void
  moveCount?: number
  onReclaim?: () => void
  onArchive?: () => void
  onMarkUnread?: () => void
  onTogglePin?: () => void
  onRowPin?: () => void
  onRowArchive?: () => void
  onSweep?: () => void
  pinPending?: boolean
  dormant?: boolean
  onRestore?: () => void
  relatedAbove?: boolean
  relatedBelow?: boolean
}) {
  const title = taskTitle(task.title, task.auto_title)
  const landed = task.work_activity?.landed ?? false
  const landConflict = task.work_activity?.land_conflict != null
  const status = taskStatusLabel(task.status, unread, landed, landConflict)
  const option = useSidebarOption()
  const cwd =
    task.workspace?.kind === 'worktree'
      ? task.workspace.path
      : task.workspace?.kind === 'newWorktree'
        ? null
        : pullRequestPath
  const prScope = pullRequestScope ?? modelClient
  const [savedPullRequest, setSavedPullRequest] = useState<{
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
          setSavedPullRequest({ scope: prScope!, cwd: cwd!, badge })
      } catch {
        if (active && modelClient.connected)
          setSavedPullRequest({ scope: prScope!, cwd: cwd!, badge: null })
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
      void refresh()
    }
    const unsubscribe = subscribeWorkspaceInvalidation(modelClient, task.id, invalidate)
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
  const pullRequest =
    showPullRequests &&
    savedPullRequest &&
    savedPullRequest.scope === prScope &&
    savedPullRequest.cwd === cwd
      ? savedPullRequest.badge
      : null
  const pullRequestUnread = usePullRequestUnread(pullRequest?.urls)
  const draftText = useSyncExternalStore(
    (changed) => (draftStore && showDraft ? subscribe(draftStore, changed) : () => {}),
    () => (showDraft && !selected ? (draftStore?.drafts[task.id]?.draft.text ?? '') : ''),
  )
  const draft = sidebarDraftPreview(draftText, selected, showDraft)
  const [hovered, setHovered] = useState(false)
  const [catalog, setCatalog] = useState<{
    client: WakuClient
    provider: AgentSession['provider']
    models: ProviderModel[]
  } | null>(null)
  useEffect(() => {
    if (!option || !modelClient) return
    let active = true
    void sidebarProviderModels(modelClient, task.provider, () => active)
      .then((models) => {
        if (active) setCatalog({ client: modelClient, provider: task.provider, models })
      })
      .catch(() => {})
    return () => {
      active = false
    }
  }, [option, modelClient, task.provider])
  const model = option
    ? sidebarModelDetail(
        task,
        catalog && catalog.client === modelClient && catalog.provider === task.provider
          ? catalog.models
          : [],
      )
    : undefined
  const [editing, setEditing] = useState(false)
  const [value, setValue] = useState('')
  const [saving, setSaving] = useState(false)
  const [renameError, setRenameError] = useState<string | null>(null)
  const savingRef = useRef(false)
  const cancelledRef = useRef(false)
  function beginRename() {
    if (task.boss_managed || remote?.status) return
    cancelledRef.current = false
    setValue(title)
    setRenameError(null)
    setEditing(true)
  }
  async function commitRename() {
    if (savingRef.current || cancelledRef.current) return
    const next = value.trim()
    if (!next || next === task.title) {
      setEditing(false)
      return
    }
    savingRef.current = true
    setSaving(true)
    setRenameError(null)
    try {
      await onRename(next)
      setEditing(false)
    } catch (cause) {
      setRenameError(cause instanceof Error ? cause.message : 'Could not rename the task.')
    } finally {
      savingRef.current = false
      setSaving(false)
    }
  }
  if (editing)
    return (
      <div className={`task-row ${rowStyles.row}`}>
        <span className={rowStyles.title}>
          <Input
            className={styles.renameInput}
            aria-label="Task title"
            autoFocus
            value={value}
            disabled={saving}
            onValueChange={setValue}
            onBlur={() => void commitRename()}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.stopPropagation()
                cancelledRef.current = true
                setEditing(false)
              } else if (event.key === 'Enter') {
                event.preventDefault()
                void commitRename()
              }
            }}
          />
          <TaskStatus
            status={task.status}
            unread={unread}
            landed={landed}
            landConflict={landConflict}
          />
        </span>
        {!!draft && <DraftPreview text={draft} color={draftColor} />}
        <TaskDetail
          detail={detail}
          model={model}
          worktree={task.workspace?.kind === 'worktree'}
          pullRequest={pullRequest}
        />
        {renameError && <span role="alert">{renameError}</span>}
      </div>
    )
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger>
        <div
          className={rowStyles.container}
          data-sidebar-row-pressed={batchSelected ? 'true' : 'false'}
          onPointerEnter={() => setHovered(true)}
          onPointerLeave={() => setHovered(false)}
        >
          <button
            type="button"
            className={`task-row ${rowStyles.row}`}
            data-testid="task-row"
            aria-pressed={batchSelected}
            aria-current={selected ? 'true' : undefined}
            aria-label={[
              title,
              draft ? `Draft: ${draft}` : null,
              model?.label ?? detail?.label,
              pullRequest
                ? `Pull request ${pullRequest.number}, ${pullRequest.state}, ${pullRequest.title}${pullRequest.others ? ` and ${pullRequest.others} more` : ''}${pullRequest.checkStatus ? `, checks ${pullRequest.checkStatus}` : ''}${pullRequest.reviewDecision ? `, review ${pullRequest.reviewDecision === 'changesRequested' ? 'changes requested' : pullRequest.reviewDecision === 'reviewRequired' ? 'required' : 'approved'}` : ''}`
                : null,
              pullRequestUnread ? 'Pull request has new activity' : null,
              remote?.status ?? status,
            ]
              .filter(Boolean)
              .join(', ')}
            onClick={(event) => {
              if (event.metaKey && onBatchSelect) return onBatchSelect(event.shiftKey)
              if (event.shiftKey && onShiftPin) return onShiftPin()
              onSelect()
              if (event.detail === 2) beginRename()
            }}
            onKeyDown={(event) => {
              if (onBatchSelect && event.metaKey && (event.key === 'Enter' || event.key === ' ')) {
                event.preventDefault()
                onBatchSelect(event.shiftKey)
              } else if (event.key === 'F2') {
                event.preventDefault()
                beginRename()
              }
            }}
          >
            {(relatedAbove || relatedBelow) && (
              <span
                aria-hidden="true"
                className={`${styles.relatedLine} ${relatedAbove ? styles.relatedAbove : styles.relatedTopEnd} ${relatedBelow ? styles.relatedBelow : styles.relatedBottomEnd}`}
              />
            )}
            <span className={`${rowStyles.title} ${hovered ? rowStyles.titleWithActions : ''}`}>
              <span className={styles.taskTitle}>{title}</span>
              {!hovered && (
                <TaskStatus
                  status={task.status}
                  unread={unread}
                  landed={landed}
                  landConflict={landConflict}
                />
              )}
            </span>
            {!!draft && <DraftPreview text={draft} color={draftColor} />}
            <TaskDetail
              detail={detail}
              model={model}
              pullRequest={pullRequest}
              worktree={task.workspace?.kind === 'worktree'}
            />
          </button>
          <span className={rowStyles.actions}>
            {onRowPin && (
              <button
                type="button"
                className={`${rowStyles.action} ${hovered ? rowStyles.actionVisible : ''}`}
                aria-label={
                  option
                    ? dormant
                      ? 'Restore task'
                      : onSweep
                        ? 'Sweep task'
                        : 'Sweep unavailable'
                    : task.pinned_at != null
                      ? 'Unpin task'
                      : 'Pin task'
                }
                disabled={pinPending || (option && !dormant && !onSweep)}
                onClick={(event) => {
                  event.stopPropagation()
                  if (event.detail === 0) return onRowPin()
                  if (event.altKey || option) {
                    if (dormant) onRestore?.()
                    else onSweep?.()
                  } else onRowPin()
                }}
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
                  {option ? (
                    dormant ? (
                      <>
                        <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
                        <path d="M21 3v5h-5" />
                      </>
                    ) : (
                      <>
                        <path d="m13 11 8.5-8.5" />
                        <path d="M14.734 13.841a2 2 0 0 0-.314-2.42L12.58 9.58a2 2 0 0 0-2.421-.314l-7.657 4.461A1 1 0 0 0 2.3 15.3l6.403 6.403a1 1 0 0 0 1.571-.204z" />
                        <path d="m5 18 2-2" />
                        <path d="m7.699 10.7 5.602 5.601" />
                      </>
                    )
                  ) : (
                    <>
                      <path d="M12 17v5" />
                      <path
                        fill={task.pinned_at != null ? 'currentColor' : 'none'}
                        d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"
                      />
                    </>
                  )}
                </svg>
              </button>
            )}
            {onRowArchive && (
              <button
                type="button"
                className={`${rowStyles.action} ${hovered ? rowStyles.actionVisible : ''}`}
                aria-label="Archive task"
                onClick={(event) => {
                  event.stopPropagation()
                  onRowArchive()
                }}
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
                  <rect width="20" height="5" x="2" y="3" rx="1" />
                  <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8" />
                  <path d="M10 12h4" />
                </svg>
              </button>
            )}
          </span>
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Popup className={styles.taskMenu}>
        <ContextMenu.Item
          className={styles.taskMenuItem}
          onClick={beginRename}
          disabled={!!task.boss_managed || !!remote?.status}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 14 14"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <g transform="translate(1.7999 1.7996)">
              <path d="M9.97067244,2.50249341 C10.5431945,1.93011496 10.5433109,1.00198974 9.97093243,0.4294677 C9.39855399,-0.14305434 8.47042877,-0.143170755 7.89790672,0.429207679 L0.957833635,7.3708408 C0.837097052,7.49122357 0.747808099,7.63944323 0.6978279,7.80245032 L0.010892747,10.0655402 C-0.0164882603,10.1571638 0.00863515559,10.2564227 0.0763082152,10.3239872 C0.143981275,10.3915516 0.243280439,10.4165155 0.334859893,10.3889874 L2.59846982,9.70257223 C2.76132138,9.65304179 2.90952676,9.56429712 3.03007935,9.44412653 L9.97067244,2.50249341 Z" />
              <line x1="6.76012162" y1="1.56023263" x2="8.84016751" y2="3.64027851" />
            </g>
          </svg>
          Rename
        </ContextMenu.Item>
        {onTogglePin && (
          <ContextMenu.Item
            className={styles.taskMenuItem}
            onClick={onTogglePin}
            disabled={pinPending}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M12 17v5" />
              {allPinned ? (
                <>
                  <path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89" />
                  <path d="m2 2 20 20" />
                  <path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11" />
                </>
              ) : (
                <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
              )}
            </svg>
            {allPinned ? 'Unpin' : 'Pin'}
            {targetCount > 1 ? ` ${targetCount} tasks` : ''}
          </ContextMenu.Item>
        )}
        {dormant && (
          <ContextMenu.Item
            className={styles.taskMenuItem}
            onClick={onRestore}
            disabled={pinPending}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
              <path d="M21 3v5h-5" />
            </svg>
            Restore
          </ContextMenu.Item>
        )}
        {onMarkUnread && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onMarkUnread}>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="m2 2 20 20" />
              <path d="M6.71 6.71C4.83 7.85 3.34 9.67 2.5 12c1.73 4.39 5.42 7 9.5 7 1.66 0 3.24-.43 4.62-1.21" />
              <path d="M10.73 5.08A9.72 9.72 0 0 1 12 5c4.08 0 7.77 2.61 9.5 7a11.2 11.2 0 0 1-1.8 3.06" />
              <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
            </svg>
            {targetCount > 1 ? `Mark ${targetCount} tasks as unread` : 'Mark as unread'}
          </ContextMenu.Item>
        )}
        <ContextMenu.Item className={styles.taskMenuItem} onClick={onCopyDirectory}>
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            aria-hidden="true"
          >
            <rect width="14" height="14" x="8" y="8" rx="2" />
            <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
          </svg>
          Copy working directory
        </ContextMenu.Item>
        {moveCount > 0 && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onMoveToWorktree} disabled={!onMoveToWorktree}>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor"
              strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M2 12h9L21 2M13 2h8v8m-8 4 8 8m-8 0h8v-8" />
            </svg>
            {moveCount > 1 ? `Move ${moveCount} tasks to worktree` : 'Move to worktree'}
          </ContextMenu.Item>
        )}
        {onReclaim && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onReclaim}>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor"
              strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M4 7h16v13H4zM3 4h18v3H3zM9 12h6" />
            </svg>
            Reclaim space
          </ContextMenu.Item>
        )}
        {onArchive && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onArchive}>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="3" y="3" width="18" height="5" rx="1" />
              <path d="M5 8v11a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8M10 12h4" />
            </svg>
            {targetCount > 1 ? `Archive ${targetCount} tasks` : 'Archive'}
          </ContextMenu.Item>
        )}
      </ContextMenu.Popup>
    </ContextMenu.Root>
  )
}
