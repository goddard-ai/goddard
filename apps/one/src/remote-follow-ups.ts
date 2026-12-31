import type { AgentSession, WakuClient } from '@waku/client'
import { subscribe } from 'onyxia/valtio'
import { createCheckpointCoordinator } from './checkpoint-coordinator'
import { restoreRemoteRewindFences } from './remote-rewind-fence'
import { createFollowUpStore } from './follow-up-store'
import { remoteQueueJournal } from './remote-queue-journal'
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
    const recovery = remoteQueueJournal(identity)
    const checkpoints = createCheckpointCoordinator()
    const current = () =>
      remotes.identityFor(hostId) === identity ? remotes.clientFor(hostId) : null
    let recoveryScope: string | null = null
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
      checkpoints.waitForQueue,
      { hostId, scope: () => recoveryScope },
      undefined,
      recovery.journal,
    )
    let scopeLoading: Promise<void> | undefined
    let recoveryTimer: ReturnType<typeof setTimeout> | undefined
    function retryRecovery() {
      if (stopped || recoveryTimer !== undefined) return
      recoveryTimer = setTimeout(() => {
        recoveryTimer = undefined
        sync()
      }, 5000)
    }
    let probing: WakuClient | null = null
    let scanGeneration = 0
    let scanning = false
    let newTasksWaiting = false
    const probed = new Map<string, AgentSession['status']>()
    const failedCatalog = new Map<string, object>()
    let scanIds = new Map<string, AgentSession['status']>()
    let stopped = false
    async function recover(client: WakuClient, tasks: readonly AgentSession[], generation: number) {
      const active = () =>
        !stopped && current() === client && probing === client && scanGeneration === generation
      let retry = false
      const startedCatalog = remotes.state.hosts[hostId]?.catalog
      for (const task of tasks) {
        if (!active()) return
        if (
          probed.get(task.id) === task.status ||
          tracked.has(task.id) ||
          task.archived_at != null ||
          task.incognito ||
          task.boss_managed ||
          task.side_chat_of ||
          task.planning?.finalizedAt != null
        )
          continue
        // List projections omit queue contents. The latest indexed window
        // includes pending messages even when navigation and history are deferred.
        try {
          const result = await client.request({
            type: 'readTranscriptWindow',
            request: {
              sessionId: task.id,
              target: { kind: 'latest' },
              maxEntries: 1,
              maxBytes: 4096,
              deferNavigation: true,
            },
          })
          if (!active()) return
          const catalog = remotes.state.hosts[hostId]?.catalog
          const live =
            catalog && 'type' in catalog
              ? catalog.sessions.find((item) => item.id === task.id)
              : undefined
          if (
            !live ||
            live.archived_at != null ||
            live.incognito ||
            live.boss_managed ||
            live.side_chat_of ||
            live.planning?.finalizedAt != null
          )
            continue
          if (result.type !== 'transcriptWindow' || result.window.sessionId !== task.id) {
            if (startedCatalog) failedCatalog.set(task.id, startedCatalog)
            retry = true
            continue
          }
          probed.set(task.id, task.status)
          failedCatalog.delete(task.id)
          if (
            !result.window.queuedMessages.some(
              (item) =>
                item.durable &&
                !item.hidden &&
                (item.source === undefined || item.source === 'user'),
            )
          )
            continue
          tracked.add(task.id)
          sync()
        } catch {
          // A removed or unreadable task must not block recovery of later tasks.
          // Retry on a later catalog update without spinning on a broken task.
          if (startedCatalog) failedCatalog.set(task.id, startedCatalog)
          retry = true
        }
      }
      if (!active()) return
      scanning = false
      if (retry || newTasksWaiting) probing = null
      if (newTasksWaiting || (retry && remotes.state.hosts[hostId]?.catalog !== startedCatalog)) {
        newTasksWaiting = false
        sync()
      }
    }
    function sync() {
      const client = current()
      const catalog = remotes.state.hosts[hostId]?.catalog
      if (!client || !catalog || !('type' in catalog)) {
        queue.setClient(null)
        checkpoints.setClient(null)
        probing = null
        scanGeneration++
        scanning = false
        newTasksWaiting = false
        probed.clear()
        failedCatalog.clear()
        return
      }
      if (!recoveryScope) {
        if (!scopeLoading) {
          scopeLoading = remotes
            .terminalScopeFor(hostId, identity)
            .then((scope) => {
              scopeLoading = undefined
              if (stopped || !current()) return
              if (!scope) {
                retryRecovery()
                return
              }
              recovery.setScope(scope)
              recoveryScope = JSON.stringify(['remote', scope])
              sync()
            })
            .catch(() => {
              scopeLoading = undefined
              retryRecovery()
            })
        }
        return
      }
      try {
        restoreRemoteRewindFences(
          localStorage,
          recoveryScope,
          catalog.sessions.map((task) => task.id),
          queue,
        )
      } catch {
        queue.setClient(null)
        checkpoints.setClient(null)
        retryRecovery()
        return
      }
      if (recoveryTimer !== undefined) {
        clearTimeout(recoveryTimer)
        recoveryTimer = undefined
      }
      queue.setClient(client)
      checkpoints.setClient(client)
      if (probing && probing !== client) probed.clear()
      if (client.transcriptWindowsAvailable) {
        const candidates = (catalog.sessions as readonly AgentSession[]).filter(
          (task) =>
            probed.get(task.id) !== task.status &&
            failedCatalog.get(task.id) !== catalog &&
            !tracked.has(task.id) &&
            task.archived_at == null &&
            !task.incognito &&
            !task.boss_managed &&
            !task.side_chat_of &&
            task.planning?.finalizedAt == null,
        )
        if (probing !== client) {
          probing = client
          scanning = true
          scanIds = new Map(candidates.map((task) => [task.id, task.status]))
          void recover(client, candidates, ++scanGeneration)
        } else if (!scanning && candidates.length) {
          scanning = true
          scanIds = new Map(candidates.map((task) => [task.id, task.status]))
          void recover(client, candidates, ++scanGeneration)
        } else if (scanning && candidates.some((task) => scanIds.get(task.id) !== task.status)) {
          newTasksWaiting = true
        }
      }
      const tasks = catalog.sessions.filter(
        (task) => tracked.has(task.id) || !!task.thread_goal?.managedId,
      ) as AgentSession[]
      checkpoints.observe(tasks)
      queue.scan(tasks)
    }
    return {
      identity,
      checkpoints,
      queue,
      sync,
      ready: () => scopeLoading,
      watch(id: string) {
        tracked.add(id)
        sync()
      },
      stop() {
        stopped = true
        if (recoveryTimer !== undefined) clearTimeout(recoveryTimer)
        scanGeneration++
        queue.setClient(null)
        checkpoints.setClient(null)
      },
    }
  }
  const bindings = new Map<string, ReturnType<typeof bind>>()
  function syncHosts() {
    for (const [id, binding] of bindings) {
      if (remotes.identityFor(id) !== binding.identity) {
        binding.stop()
        bindings.delete(id)
      }
    }
    for (const id of Object.keys(remotes.state.hosts)) {
      const identity = remotes.identityFor(id)
      if (identity && !bindings.has(id) && remotes.clientFor(id)?.transcriptWindowsAvailable)
        bindings.set(id, bind(id, identity))
      bindings.get(id)?.sync()
    }
  }
  const unsubscribe = subscribe(remotes.state, syncHosts, true)
  syncHosts()
  return {
    checkpointsFor(hostId: string, identity: object) {
      const binding = bindings.get(hostId)
      return binding?.identity === identity ? binding.checkpoints : null
    },
    async watchReady(hostId: string, identity: object, taskId: string) {
      const queue = this.watch(hostId, identity, taskId)
      if (!queue) return null
      await bindings.get(hostId)?.ready()
      return remotes.identityFor(hostId) === identity ? queue : null
    },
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
