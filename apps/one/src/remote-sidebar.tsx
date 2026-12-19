import { archivableTask } from './task-archive'
import { hasUnseenReply } from './unseen-replies'
import { sidebarTaskDormant } from './sidebar-tasks'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useEffect, useState, useSyncExternalStore } from 'react'
import type { WorkspaceCatalogs } from './remote-host-settings'
import type { remoteProjectGroups } from './remote-sidebar-groups'
import { One } from 'one'
import type { AgentSession } from '@waku/client'
import { TaskRow } from './task-row'
import styles from './desktop-home.style'

export function RemoteProjectSidebar({
  catalogs,
  now,
  days,
  groups,
  collapsed,
  heading,
  onReconnect,
  onSelect,
  onArchive,
}: {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  groups: ReturnType<typeof remoteProjectGroups>
  collapsed: ReadonlySet<string>
  heading: (key: string, name: string) => React.ReactNode
  onReconnect: (hostId: string) => void
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSelect: (target: Parameters<WorkspaceCatalogs['selection']['select']>[0]) => void
}) {
  const selected = useSnapshot(catalogs.selection.state)
  return (
    <>
      {groups.map(({ key, name, rows, status }) => (
        <section className="project-group" key={key}>
          <div className={`project-name ${styles.projectHeading}`}>
            {heading(key, name)}
            {status && (
              <button
                type="button"
                aria-label={`Reconnect ${name}`}
                onClick={() => onReconnect(rows[0]!.target.hostId)}
              >
                {status}
              </button>
            )}
          </div>
          {!collapsed.has(key) && (
            <div className="task-list">
              {rows.map(({ task, target }) => {
                return (
                  <RemoteTaskRow
                    key={catalogs.forks.key(target.identity, task.id)}
                    catalogs={catalogs}
                    now={now}
                    days={days}
                    {...{ task, target, status, name, selected, onSelect, onArchive }}
                  />
                )
              })}
            </div>
          )}
        </section>
      ))}
    </>
  )
}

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
  onSelect,
  onArchive,
}: {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  row: Row
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSelect: (target: Row['target']) => void
}) {
  const selected = useSnapshot(catalogs.selection.state)
  return (
    <RemoteTaskRow
      key={catalogs.forks.key(row.target.identity, row.task.id)}
      catalogs={catalogs}
      now={now}
      days={days}
      {...row}
      name={row.hostName}
      selected={selected}
      onArchive={onArchive}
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
  name,
  selected,
  onSelect,
  onArchive,
  showHost,
}: Pick<Row, 'task' | 'target' | 'status'> & {
  catalogs: WorkspaceCatalogs
  now: number
  days: number | null
  name: string
  selected: { hostId: string | null; sessionId: string | null }
  onArchive?: (task: AgentSession, target: Row['target']) => void
  onSelect: (target: Row['target']) => void
  showHost?: boolean
}) {
  const replies = catalogs.repliesFor(target.identity)
  const unread = useSyncExternalStore(
    (change) => (replies ? subscribe(replies, change) : () => {}),
    () => !!replies && hasUnseenReply(task as AgentSession, replies.watermarks),
  )
  const [error, setError] = useState<string | null>(null)
  const [pinPending, setPinPending] = useState(false)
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
        task={task as AgentSession}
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
        onSelect={() => onSelect(target)}
        onArchive={
          !status && onArchive && archivableTask(task as AgentSession)
            ? () => onArchive(task as AgentSession, target)
            : undefined
        }
        onRename={(title) => catalogs.renameRemoteTask(target, title)}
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
