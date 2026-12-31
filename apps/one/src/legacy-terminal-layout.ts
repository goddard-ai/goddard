import type { ResponsePayload } from '@waku/client'
import type { DesktopTerminal, Layout } from './terminal-layout'
import { paneLimit, type PaneTree } from './terminal-panes'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
type RecordFields = Record<string, unknown>
const object = (item: unknown): item is RecordFields =>
  !!item && typeof item === 'object' && !Array.isArray(item)
const path = (value: unknown): value is string =>
  typeof value === 'string' &&
  value.startsWith('/') &&
  !value.includes('\0') &&
  !value.split('/').includes('..')
const uuid = (id: unknown): id is string =>
  typeof id === 'string' && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(id)

function pair(first: PaneTree, second: PaneTree, down: boolean): PaneTree {
  return { first, second, down }
}
function restoreTree(saved: unknown, ids: Map<string, string>): PaneTree {
  const remaining = new Map(ids)
  function read(node: unknown, depth: number): PaneTree | null {
    if (!object(node) || depth >= paneLimit) return null
    if (typeof node.Pane === 'string') {
      const id = remaining.get(node.Pane)
      remaining.delete(node.Pane)
      return id ?? null
    }
    const split = node.Split
    if (!object(split) || typeof split.down !== 'boolean') return null
    const first = read(split.first, depth + 1)
    const second = read(split.second, depth + 1)
    return first && second ? pair(first, second, split.down) : (first ?? second)
  }
  const values = [...ids.values()]
  const across = (first: PaneTree, second: PaneTree) => pair(first, second, false)
  if (saved == null) {
    const columns = Math.ceil(values.length / Math.ceil(values.length / 3))
    const rows: PaneTree[] = []
    for (let i = 0; i < values.length; i += columns)
      rows.push(values.slice(i + 1, i + columns).reduce<PaneTree>(across, values[i]))
    return rows.reduce((first, second) => pair(first, second, true))
  }
  const tree = read(saved, 0)
  const nodes: PaneTree[] = tree ? [tree, ...remaining.values()] : values
  return nodes.reduce(across)
}

// Local GPUI terminals are process-local. Do not claim their runtime IDs or
// launch paths belonging to a remote catalog against the local daemon.
export function importLegacyTerminals(
  state: unknown,
  catalog: Catalog,
  hasRemoteHosts: boolean,
): Layout {
  if (
    !object(state) ||
    state.app_state_version !== 1 ||
    (state.terminals != null && !Array.isArray(state.terminals))
  )
    throw new Error('Invalid desktop terminal layout')
  const projects = new Map(catalog.projects.map((project) => [project.id, project.path]))
  const sessions = new Map(catalog.sessions.map((task) => [task.id, task]))
  const archived = new Set<string>()
  const records = new Map<string, { record: RecordFields; item: DesktopTerminal }>()
  for (const record of state.terminals ?? []) {
    if (!object(record) || !uuid(record.id) || records.has(record.id)) continue
    const owner = typeof record.session === 'string' ? record.session : undefined
    const task = owner ? sessions.get(owner) : undefined
    if (record.session != null && (!task || task.incognito || task.friend_peer_id)) continue
    const workspace = task?.workspace
    const root =
      workspace?.kind === 'worktree'
        ? workspace.adoptedBy
          ? null
          : workspace.path
        : workspace?.kind === 'newWorktree'
          ? null
          : task
            ? projects.get(task.project_id)
            : null
    const cwd = task ? root : record.working_directory
    if (!path(cwd)) continue
    const directory = record.last_working_directory ?? record.working_directory ?? cwd
    if (!path(directory)) continue
    const localRoot =
      root ??
      [...projects.values()].find((project) => cwd === project || cwd.startsWith(project + '/'))
    if (
      hasRemoteHosts &&
      (!localRoot || (directory !== localRoot && !directory.startsWith(localRoot + '/')))
    )
      continue
    const item: DesktopTerminal = {
      id: crypto.randomUUID(),
      owner,
      cwd,
      title: 'Terminal',
      openedAt:
        typeof record.opened_at === 'number' &&
        Number.isFinite(record.opened_at) &&
        record.opened_at >= 0
          ? record.opened_at * 1000
          : undefined,
      customTitle:
        typeof record.custom_title === 'string'
          ? record.custom_title.trim() || undefined
          : undefined,
      pinned: record.pinned === true,
      exited: false,
      error: null,
      resume: true,
      deferred: true,
      legacyScrollbackId: record.id,
      shell: { workingDirectory: directory, running: false, lastExit: null },
    }
    if (task?.archived_at != null) archived.add(record.id)
    records.set(record.id, { record, item })
  }
  const groups: PaneTree[] = []
  const groupedMembers = new Map<string, string[]>()
  const claimed = new Set<string>()
  for (const [id, { record, item }] of records) {
    if (record.pane_of != null) continue
    // An archived task may still own a pinned group in an older snapshot.
    // Only release children when both sides agree on their membership.
    const release = archived.has(id) && item.pinned
    if (archived.has(id) && !release) continue
    if (release) item.owner = undefined
    if (!Array.isArray(record.panes)) continue
    const members = new Map([[id, item.id]])
    for (const child of record.panes) {
      const pane = records.get(child)
      if (!pane || pane.record.pane_of !== id || claimed.has(child) || members.size >= paneLimit)
        continue
      if (archived.has(child) && !release) continue
      if (release) pane.item.owner = undefined
      members.set(child, pane.item.id)
      claimed.add(child)
    }
    if (members.size > 1) {
      groups.push(restoreTree(record.pane_layout, members))
      groupedMembers.set(item.id, [...members.values()].slice(1))
    }
  }
  for (const id of archived) {
    if (records.get(id)?.item.owner) records.delete(id)
  }
  // A dragged terminal may have been created before its new anchor. Keep the
  // anchor first in the One list so the sidebar and close actions retain it.
  const all = [...records.values()].map((entry) => entry.item)
  const byId = new Map(all.map((item) => [item.id, item]))
  const children = new Set([...groupedMembers.values()].flat())
  const terminals = all.flatMap((item) =>
    children.has(item.id)
      ? []
      : [item, ...(groupedMembers.get(item.id) ?? []).flatMap((id) => byId.get(id) ?? [])],
  )
  const selected =
    typeof state.selected_terminal === 'string'
      ? records.get(state.selected_terminal)?.item.id
      : null
  const expanded = !(
    Array.isArray(state.sidebar_collapsed_groups) &&
    state.sidebar_collapsed_groups.includes('terminals')
  )
  return {
    terminals,
    groups,
    selected: selected ?? null,
    expanded: expanded && records.size > 0,
  }
}
