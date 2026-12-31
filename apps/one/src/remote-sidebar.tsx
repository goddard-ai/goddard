import { reclaimCandidate } from './reclaim-space'
import { canMoveTaskToWorktree } from './move-task-worktree'
import { archivableTask } from './task-archive'
import { hasUnseenReply } from './unseen-replies'
import { sidebarTaskDormant } from './sidebar-tasks'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useEffect, useState, useSyncExternalStore } from 'react'
import type { WorkspaceCatalogs } from './remote-host-settings'
import type { remoteProjectWindows } from './remote-sidebar-groups'
import { One } from 'one'
import type { AgentSession } from '@waku/client'
import { TaskRow } from './task-row'
import { sidebarTaskDetail } from './sidebar-task-detail'
import { isProjectlessPath } from './projectless'
import { SidebarProjectBranch } from './sidebar-project-branch'
import styles from './desktop-home.style'
import { SidebarGroupHeading, SidebarOptionGroup } from './sidebar-option'
import { remoteDraftStore } from './remote-composer'

export function RemoteProjectSidebar({
  catalogs,
  now,
  days,
  groups,
  fold,
  collapsed,
  heading,
  onReconnect,
  onNewTask,
  onSelect,
  onArchive,
  onSweep,
  onMoveToWorktree,
  onReclaim,
  rushFor,
  showDraft,
  draftColor,
  showPullRequests,
}: {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  groups: ReturnType<typeof remoteProjectWindows>
  fold: (key: string, next: 'live' | 'dormant' | null) => React.ReactNode
  collapsed: ReadonlySet<string>
  heading: (key: string, name: string) => React.ReactNode
  onNewTask: (target: Pick<Row['target'], 'hostId' | 'projectId' | 'identity'>) => void
  onReconnect: (hostId: string) => void
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSweep?: (task: AgentSession, target: Row['target']) => void
  onMoveToWorktree?: (task: AgentSession, target: Row['target']) => void
  onReclaim?: () => void
  rushFor: RushFor
  showDraft: boolean
  draftColor: 'subtle' | 'accent' | 'loud'
  showPullRequests: boolean
  onSelect: (target: Parameters<WorkspaceCatalogs['selection']['select']>[0]) => void
}) {
  const selected = useSnapshot(catalogs.selection.state)
  return (
    <>
      {groups.map(({ key, name, rows, status, hostId, projectId, next }) => (
        <SidebarOptionGroup id={key} scope={catalogs.identityFor(hostId)} key={key}>
          <SidebarGroupHeading className={`project-name ${styles.projectHeading}`}>
            {heading(key, name)}
            {!status && (
              <button
                type="button"
                className={styles.newTaskButton}
                aria-label={`New task in ${name}`}
                onClick={() => {
                  const identity = catalogs.identityFor(hostId)
                  if (identity) onNewTask({ hostId, identity, projectId })
                }}
              >
                <svg width="12" height="12" viewBox="0 0 56 56" aria-hidden="true">
                  <path
                    fill="currentColor"
                    d="M27.988 47.734c1.149 0 2.11-.914 2.11-2.039V30.11h15.14c1.125 0 2.11-.96 2.11-2.109 0-1.148-.985-2.086-2.11-2.086h-15.14v-15.61c0-1.124-.961-2.038-2.11-2.038-1.148 0-2.086.914-2.086 2.039v15.61h-15.14c-1.125 0-2.11.937-2.11 2.085s.985 2.11 2.11 2.11h15.14v15.585c0 1.125.938 2.039 2.086 2.039"
                  />
                </svg>
              </button>
            )}
            {status && (
              <button
                type="button"
                aria-label={`Reconnect ${name}`}
                onClick={() => onReconnect(hostId)}
              >
                {status}
              </button>
            )}
          </SidebarGroupHeading>
          {!collapsed.has(key) && (
            <div className="task-list">
              <SidebarProjectBranch
                client={catalogs.clientFor(hostId)}
                scope={catalogs.identityFor(hostId)}
                path={
                  catalogs.hosts[hostId]?.catalog?.projects.find(
                    (project) => project.id === projectId,
                  )?.path ?? ''
                }
                tasks={rows.map((row) => row.task as AgentSession)}
              >
                {(branch) =>
                  rows.map(({ task, target }) => {
                    return (
                      <RemoteTaskRow
                        key={catalogs.forks.key(target.identity, task.id)}
                        catalogs={catalogs}
                        rushFor={rushFor}
                        branch={branch}
                        now={now}
                        days={days}
                        {...{
                          task,
                          target,
                          status,
                          name,
                          selected,
                          onSelect,
                          onArchive,
                          onSweep,
                          onMoveToWorktree,
                          onReclaim,
                          showDraft,
                          draftColor,
                          showPullRequests,
                        }}
                      />
                    )
                  })
                }
              </SidebarProjectBranch>
              {fold(key, next)}
            </div>
          )}
        </SidebarOptionGroup>
      ))}
    </>
  )
}

type RushFor = (
  task: AgentSession,
  target: Row['target'],
  status: Row['status'],
) => { label: string; enabled: boolean; toggle: () => void } | undefined

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]

export function useRemoteRows(catalogs?: WorkspaceCatalogs) {
  const [rows, setRows] = useState<Row[]>([])
  useEffect(() => {
    if (!catalogs) {
      setRows([])
      return
    }
    const update = () => setRows(catalogs.remoteSidebarTasks())
    update()
    return subscribe(catalogs.state, update)
  }, [catalogs])
  return rows
}

export function RemoteDateRow({
  catalogs,
  now,
  days,
  row,
  projectLabel,
  onSelect,
  onArchive,
  onSweep,
  onMoveToWorktree,
  onReclaim,
  rushFor,
  showDraft,
  draftColor,
  showPullRequests,
}: {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  row: Row
  projectLabel?: string
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSweep?: (task: AgentSession, target: Row['target']) => void
  onMoveToWorktree?: (task: AgentSession, target: Row['target']) => void
  onReclaim?: () => void
  rushFor: RushFor
  showDraft: boolean
  draftColor: 'subtle' | 'accent' | 'loud'
  showPullRequests: boolean
  onSelect: (target: Row['target']) => void
}) {
  const selected = useSnapshot(catalogs.selection.state)
  return (
    <RemoteTaskRow
      key={catalogs.forks.key(row.target.identity, row.task.id)}
      catalogs={catalogs}
      now={now}
      days={days}
      rushFor={rushFor}
      {...row}
      projectLabel={projectLabel}
      name={row.hostName}
      selected={selected}
      onArchive={onArchive}
      onSweep={onSweep}
      onMoveToWorktree={onMoveToWorktree}
      onReclaim={onReclaim}
      showDraft={showDraft}
      draftColor={draftColor}
      showPullRequests={showPullRequests}
      onSelect={onSelect}
      showHost
    />
  )
}

function RemoteTaskRow({
  catalogs,
  now,
  days,
  task,
  target,
  status,
  projectLabel,
  name,
  selected,
  onSelect,
  onArchive,
  onSweep,
  onMoveToWorktree,
  onReclaim,
  rushFor,
  showDraft,
  draftColor,
  showPullRequests,
  showHost,
  branch,
}: Pick<Row, 'task' | 'target' | 'status'> & {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  name: string
  projectLabel?: string
  selected: { hostId: string | null; sessionId: string | null }
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSweep?: (task: AgentSession, target: Row['target']) => void
  onMoveToWorktree?: (task: AgentSession, target: Row['target']) => void
  onReclaim?: () => void
  rushFor: RushFor
  showDraft: boolean
  draftColor: 'subtle' | 'accent' | 'loud'
  showPullRequests: boolean
  onSelect: (target: Row['target']) => void
  showHost?: boolean
  branch?: string | null
}) {
  const replies = catalogs.repliesFor(target.identity)
  const unread = useSyncExternalStore(
    (change) => (replies ? subscribe(replies, change) : () => {}),
    () => !!replies && hasUnseenReply(task as AgentSession, replies.watermarks),
  )
  const [error, setError] = useState<string | null>(null)
  const [pinPending, setPinPending] = useState(false)
  const catalog = catalogs.hosts[target.hostId]?.catalog
  const project = catalog?.projects.find((item) => item.id === target.projectId)
  const projectless = !!project && isProjectlessPath(project.path, catalog?.projectlessRoot)
  const detail = sidebarTaskDetail(
    task as AgentSession,
    project
      ? {
          name: projectLabel ?? project.name,
          branch,
          projectless,
        }
      : null,
    !showHost,
    { name, status, showHost },
  )
  async function changePlacement(kind: 'pin' | 'restore') {
    if (status || pinPending) return
    setPinPending(true)
    setError(null)
    try {
      await catalogs.changeRemotePlacement(
        target,
        task.metadata_revision ?? 0,
        kind === 'pin' ? { kind } : { kind, days },
      )
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not update task placement.')
    } finally {
      setPinPending(false)
    }
  }
  async function copyDirectory() {
    setError(null)
    const path = catalogs.remoteTaskDirectory(target)
    if (!path) return setError('The task working directory is unavailable.')
    try {
      if (await One.Clipboard.setString(path)) return
    } catch {}
    setError('Could not copy the task working directory.')
  }
  return (
    <>
      <TaskRow
        shortcutId={JSON.stringify([target.hostId, target.sessionId])}
        task={task as AgentSession}
        rush={rushFor(task as AgentSession, target, status)}
        detail={detail}
        modelClient={
          catalogs.identityFor(target.hostId) === target.identity
            ? catalogs.clientFor(target.hostId)
            : null
        }
        draftStore={showDraft ? remoteDraftStore(target.identity) : null}
        showDraft={showDraft}
        draftColor={draftColor}
        pullRequestScope={target.identity}
        pullRequestPath={
          project &&
          project.kind !== 'friends' &&
          !isProjectlessPath(
            project.path,
            catalog && 'type' in catalog ? catalog.projectlessRoot : null,
          )
            ? project.path
            : null
        }
        showPullRequests={showPullRequests}
        remote={{ name, status, showHost }}
        selected={selected.hostId === target.hostId && selected.sessionId === task.id}
        unread={unread}
        onMarkUnread={() => {
          if (catalogs.identityFor(target.hostId) === target.identity)
            replies?.markUnread(task as AgentSession)
        }}
        dormant={sidebarTaskDormant(task as AgentSession, Math.floor(now / 1000), days)}
        onRestore={() => void changePlacement('restore')}
        allPinned={task.pinned_at != null}
        pinPending={pinPending || !!status}
        onShiftPin={() => void changePlacement('pin')}
        onTogglePin={() => void changePlacement('pin')}
        onRowPin={() => void changePlacement('pin')}
        onSweep={
          !status && onSweep && archivableTask(task as AgentSession)
            ? () => onSweep(task as AgentSession, target)
            : undefined
        }
        onRowArchive={
          !status && onArchive && archivableTask(task as AgentSession)
            ? () => onArchive(task as AgentSession, target)
            : undefined
        }
        onSelect={() => onSelect(target)}
        onArchive={
          !status && onArchive && archivableTask(task as AgentSession)
            ? () => onArchive(task as AgentSession, target)
            : undefined
        }
        onRename={(title) => catalogs.renameRemoteTask(target, title)}
        onReclaim={!status && reclaimCandidate(task as AgentSession,
          selected.hostId === target.hostId ? selected.sessionId : null, Math.floor(now / 1000)) ? onReclaim : undefined}
        moveCount={project && !projectless && canMoveTaskToWorktree(task as AgentSession) ? 1 : 0}
        onMoveToWorktree={!status && onMoveToWorktree ? () => onMoveToWorktree(task as AgentSession, target) : undefined}
        onCopyDirectory={() => void copyDirectory()}
      />
      {error && (
        <div className="error-message" role="alert">
          {error}
        </div>
      )}
    </>
  )
}
