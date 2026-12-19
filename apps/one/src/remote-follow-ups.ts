import type { AgentSession } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { createCheckpointCoordinator } from './checkpoint-coordinator'
import { createFollowUpStore } from './follow-up-store'
import type { createRemoteDaemons } from './remote-daemons'
import type { createRemoteTaskSelection } from './remote-task-selection'

export type RemoteQueue = ReturnType<typeof createFollowUpStore>

// Keep observing opened tasks after navigation so a completed turn drains
// its durable queue without hydrating every session on every remote host.
export function createRemoteFollowUps(
  remotes: ReturnType<typeof createRemoteDaemons>,
  selection: ReturnType<typeof createRemoteTaskSelection>,
) {
  function bind(hostId: string, identity: object) {
    const tracked = new Set<string>()
    const checkpoints = createCheckpointCoordinator(() => {})
    const current = () =>
      remotes.identityFor(hostId) === identity ? remotes.clientFor(hostId) : null
    const queue = createFollowUpStore(
      () => {
        if (current()) void remotes.connect(hostId).catch(() => {})
      },
      async (task) => {
        const client = current()
        if (!client) throw new Error('The remote daemon disconnected.')
        if (selection.state.hostId === hostId && selection.state.sessionId === task.id)
          await selection.live.open(client, task)
      },
      checkpoints.ensure,
      JSON.stringify(['remote', hostId]),
    )
    function sync() {
      const client = current()
      queue.setClient(client)
      checkpoints.setClient(client)
      const catalog = remotes.state.hosts[hostId]?.catalog
      if (!client || !catalog || !('type' in catalog)) return
      const tasks = catalog.sessions.filter((task) => tracked.has(task.id)) as AgentSession[]
      checkpoints.observe(tasks)
      queue.scan(tasks)
    }
    return {
      identity,
      queue,
      sync,
      watch(id: string) {
        tracked.add(id)
        sync()
      },
      stop() {
        queue.setClient(null)
        checkpoints.setClient(null)
      },
    }
  }
  const bindings = new Map<string, ReturnType<typeof bind>>()
  const unsubscribe = subscribe(
    remotes.state,
    () => {
      for (const [id, binding] of bindings) {
        if (remotes.identityFor(id) === binding.identity) binding.sync()
        else {
          binding.stop()
          bindings.delete(id)
        }
      }
    },
    true,
  )
  return {
    watch(hostId: string, identity: object, taskId: string) {
      if (remotes.identityFor(hostId) !== identity) return null
      const binding = bindings.get(hostId) ?? bind(hostId, identity)
      bindings.set(hostId, binding)
      binding.watch(taskId)
      return binding.queue
    },
    dispose() {
      unsubscribe()
      for (const binding of bindings.values()) binding.stop()
      bindings.clear()
    },
  }
}
