import type { AgentSession, ReclaimablePath, WakuClient } from '@waku/client'
import { hasTaskStarted } from './git-base'
import { retireWorkspace } from './workspace-use'

const idleSeconds = 48 * 60 * 60
export type ReclaimRow = {
  taskId: string
  title: string
  cwd: string | null
  paths: ReclaimablePath[]
  scratch: { path: string; bytes: number } | null
}

function family(tasks: readonly AgentSession[], id: string) {
  const parents = new Map(tasks.map((task) => [task.id, task.side_chat_of]))
  return tasks.filter((task) => {
    let ancestor: string | null | undefined = task.id
    for (let depth = 0; ancestor && depth < 32; depth++, ancestor = parents.get(ancestor))
      if (ancestor === id) return true
    return false
  })
}

function idle(task: AgentSession, selected: string | null) {
  return task.id !== selected && (task.status === 'idle' || task.status === 'failed')
}

export function reclaimCandidate(task: AgentSession, selected: string | null, now: number) {
  return !task.incognito && !task.archived_at && idle(task, selected) && hasTaskStarted(task) &&
    now - task.updated_at >= idleSeconds
}

function reclaimScope(tasks: readonly AgentSession[], task: AgentSession, selected: string | null) {
  const workspace = task.workspace
  const cwd = workspace?.kind === 'worktree' && !workspace.adoptedBy ? workspace.path : null
  const siblings = cwd ? tasks.filter((row) => row.workspace?.kind === 'worktree' && row.workspace.path === cwd) : []
  const descendants = family(tasks, task.id)
  return {
    cwd: siblings.every((row) => idle(row, selected)) ? cwd : null,
    scratch: !task.side_chat_of && descendants.every((row) => idle(row, selected)),
    owners: [...new Set([...siblings, ...descendants].map((row) => row.id))],
  }
}

export async function inspectReclaimSpace(
  client: WakuClient, tasks: readonly AgentSession[], selected: string | null, current: () => boolean,
) {
  const seen = new Set<string>()
  const rows: ReclaimRow[] = []
  const now = Math.floor(Date.now() / 1000)
  for (const task of tasks) {
    if (!current()) break
    if (!reclaimCandidate(task, selected, now)) continue
    const scope = reclaimScope(tasks, task, selected)
    const cwd = scope.cwd && !seen.has(scope.cwd) ? scope.cwd : null
    const row: ReclaimRow = {
      taskId: task.id, title: task.title, cwd, paths: [], scratch: null,
    }
    if (cwd) {
      seen.add(cwd)
      const reply = await client.request({ type: 'workspace', operation: { type: 'inspectReclaimable', cwd } })
      if (reply.type === 'workspace' && reply.result.type === 'reclaimable')
        row.paths = reply.result.entries.filter((item) => item.bytes > 0)
    }
    if (scope.scratch && current()) {
      const reply = await client.request({
        type: 'workspace', operation: { type: 'inspectTaskScratch', session_id: task.id },
      })
      if (reply.type === 'workspace' && reply.result.type === 'taskScratch' && reply.result.bytes > 0)
        row.scratch = { path: reply.result.path, bytes: reply.result.bytes }
    }
    if (row.paths.length || row.scratch) rows.push(row)
  }
  return rows
}

export async function reclaimSpace(
  client: WakuClient, rows: readonly ReclaimRow[], selected: () => string | null, current: () => boolean,
) {
  let bytes = 0
  const failures: string[] = []
  for (const row of rows) {
    try {
      if (!current()) throw new Error('The daemon connection changed.')
      const catalog = await client.request({ type: 'loadTaskState' })
      const task = catalog.type === 'taskState' && catalog.sessions.find((entry) => entry.id === row.taskId)
      if (catalog.type !== 'taskState' || !task || !reclaimCandidate(task, selected(), Math.floor(Date.now() / 1000)))
        throw new Error('The task is no longer idle.')
      const scope = reclaimScope(catalog.sessions, task, selected())
      const applied = await retireWorkspace(scope.owners, async () => {
        async function check() {
          if (!current()) throw new Error('The daemon connection changed.')
          const latest = await client.request({ type: 'loadTaskState' })
          const task = latest.type === 'taskState' && latest.sessions.find((entry) => entry.id === row.taskId)
          if (!current() || latest.type !== 'taskState' || !task ||
              !reclaimCandidate(task, selected(), Math.floor(Date.now() / 1000)))
            throw new Error('The task is no longer idle.')
          const live = reclaimScope(latest.sessions, task, selected())
          if (live.owners.some((id) => !scope.owners.includes(id)) ||
              (row.paths.length && (!row.cwd || live.cwd !== row.cwd)) || (row.scratch && !live.scratch))
            throw new Error('The checkout or scratch pool is in use or has changed.')
        }
        const operations = [
          ...(row.cwd && row.paths.length ? [{
            type: 'reclaimPaths' as const, cwd: row.cwd, paths: row.paths.map((item) => item.path),
          }] : []),
          ...(row.scratch ? [{ type: 'reclaimTaskScratch' as const, session_id: row.taskId }] : []),
        ]
        for (const operation of operations) {
          await check()
          const reply = await client.request({ type: 'workspace', operation })
          if (reply.type !== 'workspace' || reply.result.type !== 'reclaim')
            throw new Error('The daemon did not confirm reclaiming space.')
          bytes += reply.result.reclaimed_bytes
          failures.push(...reply.result.failures.map((item) => `${item.path}: ${item.error}`))
        }
      })
      if (!applied) throw new Error('The workspace is in use.')
    } catch (cause) {
      failures.push(`${row.title}: ${cause instanceof Error ? cause.message : 'Could not reclaim space.'}`)
    }
  }
  return { bytes, failures }
}
