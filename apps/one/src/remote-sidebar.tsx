import { useSnapshot } from 'onyxia/valtio'
import { useMemo } from 'react'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { remoteProjectGroups } from './remote-sidebar-groups'
import { TaskStatus, taskStatusLabel } from './task-status'
import styles from './desktop-home.style'

export function RemoteProjectSidebar({
  catalogs,
  ordering,
  collapsed,
  heading,
  onReconnect,
  onSelect,
}: {
  catalogs: WorkspaceCatalogs
  ordering: 'last_updated' | 'last_created'
  collapsed: ReadonlySet<string>
  heading: (key: string, name: string) => React.ReactNode
  onReconnect: (hostId: string) => void
  onSelect: (target: Parameters<WorkspaceCatalogs['selection']['select']>[0]) => void
}) {
  const hosts = useSnapshot(catalogs.state).hosts
  const selected = useSnapshot(catalogs.selection.state)
  const groups = useMemo(
    () => remoteProjectGroups(catalogs.remoteSidebarTasks(), hosts, ordering),
    [catalogs, hosts, ordering],
  )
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
                const title =
                  task.title.trim() && task.title.trim() !== 'New task'
                    ? task.title.trim()
                    : task.auto_title?.trim() || 'New Task'
                const landed = task.work_activity?.landed ?? false
                const conflict = task.work_activity?.land_conflict != null
                const label = status ?? taskStatusLabel(task.status, false, landed, conflict)
                return (
                  <button
                    key={task.id}
                    type="button"
                    className={`task-row ${styles.taskRow}`}
                    aria-current={
                      selected.hostId === target.hostId && selected.sessionId === task.id
                        ? 'true'
                        : undefined
                    }
                    aria-label={[title, name, label].filter(Boolean).join(', ')}
                    onClick={() => onSelect(target)}
                  >
                    <span className={styles.taskTitle}>{title}</span>
                    <TaskStatus
                      status={task.status}
                      unread={false}
                      landed={landed}
                      landConflict={conflict}
                    />
                  </button>
                )
              })}
            </div>
          )}
        </section>
      ))}
    </>
  )
}
