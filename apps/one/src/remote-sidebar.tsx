import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useEffect, useState } from 'react'
import type { WorkspaceCatalogs } from './remote-host-settings'
import type { remoteProjectGroups } from './remote-sidebar-groups'
import { One } from 'one'
import type { AgentSession } from '@waku/client'
import { TaskRow } from './task-row'
import styles from './desktop-home.style'

export function RemoteProjectSidebar({
  catalogs,
  groups,
  collapsed,
  heading,
  onReconnect,
  onSelect,
}: {
  catalogs: WorkspaceCatalogs
  groups: ReturnType<typeof remoteProjectGroups>
  collapsed: ReadonlySet<string>
  heading: (key: string, name: string) => React.ReactNode
  onReconnect: (hostId: string) => void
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
                    {...{ task, target, status, name, selected, onSelect }}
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
  row,
  onSelect,
}: {
  catalogs: WorkspaceCatalogs
  row: Row
  onSelect: (target: Row['target']) => void
}) {
  const selected = useSnapshot(catalogs.selection.state)
  return (
    <RemoteTaskRow
      key={catalogs.forks.key(row.target.identity, row.task.id)}
      catalogs={catalogs}
      {...row}
      name={row.hostName}
      selected={selected}
      onSelect={onSelect}
      showHost
    />
  )
}

function RemoteTaskRow({
  catalogs,
  task,
  target,
  status,
  name,
  selected,
  onSelect,
  showHost,
}: Pick<Row, 'task' | 'target' | 'status'> & {
  catalogs: WorkspaceCatalogs
  name: string
  selected: { hostId: string | null; sessionId: string | null }
  onSelect: (target: Row['target']) => void
  showHost?: boolean
}) {
  const [error, setError] = useState<string | null>(null)
  const [pinPending, setPinPending] = useState(false)
  async function togglePin() {
    if (status || pinPending) return
    setPinPending(true)
    setError(null)
    try {
      await catalogs.toggleRemotePin(target, task.metadata_revision ?? 0)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not update the task pin.')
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
        unread={false}
        allPinned={task.pinned_at != null}
        pinPending={pinPending || !!status}
        onShiftPin={() => void togglePin()}
        onTogglePin={() => void togglePin()}
        onSelect={() => onSelect(target)}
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
