import type { AgentSession } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import {
  sidebarDateGroup,
  sidebarOrderRelated,
  sidebarTaskDormant,
  sidebarTaskTimestamp,
} from './sidebar-tasks'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]

// Scoped IDs exist only for sorting and React keys. Actions always receive the original target.
export function remoteDateGroups(
  rows: Row[],
  now: number,
  hour: number,
  dormantDays: number | null,
  related: boolean,
  managed?: ReadonlySet<string>,
  rushed?: ReadonlySet<string>,
) {
  const targets = new Map<string, Row>()
  const groups = new Map<string, AgentSession[]>()
  const roots = new Map<string, number>()
  const ordinary: AgentSession[] = []
  const date = new Date(now)
  function add(key: string, task: AgentSession) {
    const group = groups.get(key) ?? []
    group.push(task)
    groups.set(key, group)
  }
  for (const row of rows) {
    const scope = (id: string) => JSON.stringify([row.target.hostId, id])
    const task = {
      ...row.task,
      id: scope(row.task.id),
      spawn_group_root: row.task.spawn_group_root ? scope(row.task.spawn_group_root) : null,
    } as AgentSession
    targets.set(task.id, row)
    if (managed?.has(task.id)) continue
    if (rushed?.has(task.id)) add('rushed', task)
    else if (task.pinned_at != null) add('pinned', task)
    else if (sidebarTaskDormant(task, Math.floor(now / 1000), dormantDays)) add('dormant', task)
    else {
      const root = related ? (task.spawn_group_root ?? task.id) : task.id
      const group = sidebarDateGroup(task, date, hour)
      roots.set(root, Math.min(group, roots.get(root) ?? group))
      ordinary.push(task)
    }
  }
  for (const task of ordinary) {
    const root = related ? (task.spawn_group_root ?? task.id) : task.id
    add('date:' + roots.get(root), task)
  }
  return {
    targets,
    merge(key: string, local: AgentSession[], ordering: 'last_created' | 'last_updated') {
      const remote = groups.get(key)
      if (!remote) return local
      const order = key === 'pinned' ? 'last_updated' : ordering
      const merged = [...local, ...remote].sort(
        (a, b) => sidebarTaskTimestamp(b, order) - sidebarTaskTimestamp(a, order),
      )
      // Pinned and dormant rows are grouped only after applying the age cutoff.
      return key.startsWith('date:') ? sidebarOrderRelated(merged, related) : merged
    },
  }
}
