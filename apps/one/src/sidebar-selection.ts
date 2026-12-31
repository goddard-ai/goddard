import type { AgentSession } from '@waku/client'

export type SidebarSelection = { ids: ReadonlySet<string>; anchor: string | null }
export const emptySelection: SidebarSelection = { ids: new Set(), anchor: null }

export function selectSidebarRow(
  selection: SidebarSelection,
  id: string,
  active: string | null,
  range?: readonly string[],
): SidebarSelection {
  const ids = new Set(selection.ids)
  if (range) {
    const end = range.indexOf(id)
    if (end < 0) return selection
    let start = ids.size && selection.anchor ? range.indexOf(selection.anchor) : -1
    if (start < 0 && active) start = range.indexOf(active)
    if (start < 0) start = end
    for (const member of range.slice(Math.min(start, end), Math.max(start, end) + 1))
      ids.add(member)
  } else if (!ids.delete(id) && active !== id) ids.add(id)
  return { ids, anchor: id }
}

/** Folded members stay in the batch, after the rows that are still visible. */
export function selectedSidebarTasks(
  ids: ReadonlySet<string>,
  visible: readonly string[],
  tasks: readonly AgentSession[],
) {
  const remaining = new Map(tasks.filter((task) => ids.has(task.id)).map((task) => [task.id, task]))
  const ordered: AgentSession[] = []
  for (const id of visible) {
    const task = remaining.get(id)
    if (!task) continue
    ordered.push(task)
    remaining.delete(id)
  }
  return [...ordered, ...remaining.values()]
}

/** Mixed selections pin only missing members. An entirely pinned batch unpins. */
export async function applySidebarPins(
  tasks: readonly AgentSession[],
  toggle: (task: AgentSession) => Promise<boolean | undefined>,
) {
  const pin = tasks.some((task) => task.pinned_at == null)
  let changed = 0
  for (const task of tasks) {
    if ((task.pinned_at == null) !== pin) continue
    if (await toggle(task)) changed++
  }
  return { pin, changed }
}

export function sidebarDormancyTargets(
  tasks: readonly AgentSession[],
  dormant: (task: AgentSession) => boolean,
  canSweep: (task: AgentSession) => boolean,
) {
  const sweep: AgentSession[] = []
  const restore: AgentSession[] = []
  for (const task of tasks) {
    if (dormant(task)) restore.push(task)
    else if (canSweep(task)) sweep.push(task)
  }
  return { sweep, restore }
}
