import { useEffect, useState, type ReactNode } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'

const queues = new WeakMap<WakuClient, Promise<void>>()

export async function readSidebarProjectBranch(client: WakuClient, path: string) {
  const reply = await client.request(
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: path, identity_only: true },
    },
    undefined,
    undefined,
    { timeoutMs: 5000 },
  )
  if (reply.type !== 'workspace' || reply.result.type !== 'branchMetadata')
    throw new Error('Could not load project branch.')
  return reply.result.snapshot?.current ?? reply.result.snapshot?.detached_head ?? null
}

function queueBranchRead(client: WakuClient, path: string, active: () => boolean) {
  const previous = queues.get(client) ?? Promise.resolve()
  const result = previous.then(() =>
    active() && client.connected ? readSidebarProjectBranch(client, path) : null,
  )
  const tail = result.then(
    () => {},
    () => {},
  )
  queues.set(client, tail)
  void tail.then(() => {
    if (queues.get(client) === tail) queues.delete(client)
  })
  return result
}

/** One off-render lookup per visible project, shared by all its local task rows. */
export function SidebarProjectBranch({
  client,
  scope,
  path,
  tasks,
  children,
}: {
  client: WakuClient | null
  scope: object | null
  path: string
  tasks: readonly AgentSession[]
  children: (branch: string | null) => ReactNode
}) {
  const [saved, setSaved] = useState<{ scope: object; path: string; branch: string | null } | null>(
    null,
  )
  const ids = JSON.stringify(
    tasks
      .filter((task) => !task.workspace || task.workspace.kind === 'local')
      .map((task) => task.id)
      .sort(),
  )
  useEffect(() => {
    if (!client || !scope || !path) return
    const taskIds = JSON.parse(ids) as string[]
    if (!taskIds.length) return
    let active = true
    let running = false
    let again = false
    async function refresh() {
      if (!active || !client?.connected) return
      if (running) {
        again = true
        return
      }
      running = true
      try {
        const branch = await queueBranchRead(client, path, () => active)
        if (active && client.connected) setSaved({ scope: scope!, path, branch })
      } catch {
        if (active && client.connected) setSaved({ scope: scope!, path, branch: null })
      } finally {
        running = false
        if (active && again) {
          again = false
          void refresh()
        }
      }
    }
    const subscriptions = taskIds.map((id) =>
      subscribeWorkspaceInvalidation(client, id, () => void refresh()),
    )
    const onFocus = () => {
      if (document.visibilityState === 'visible') void refresh()
    }
    window.addEventListener('focus', onFocus)
    document.addEventListener('visibilitychange', onFocus)
    void refresh()
    return () => {
      active = false
      subscriptions.forEach((unsubscribe) => unsubscribe())
      window.removeEventListener('focus', onFocus)
      document.removeEventListener('visibilitychange', onFocus)
    }
  }, [client, scope, path, ids])
  return <>{children(saved?.scope === scope && saved.path === path ? saved.branch : null)}</>
}
