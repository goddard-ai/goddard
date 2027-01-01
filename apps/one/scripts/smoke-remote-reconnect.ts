import type { AgentSession, Project, WakuClient } from '@waku/client'
import { createRemoteDaemons, type RemoteLinkFactory } from '../src/remote-daemons'

// Keep real transports, subscriptions and catalog reads. Reproduce a callback
// already queued at teardown both before and after the replacement attaches.
export function remoteReconnectProbe(open: RemoteLinkFactory) {
  let retiredChange: (() => void) | undefined
  let reads = 0
  let holdNext = false
  const held = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  let pending: Promise<void> | undefined
  const registry = createRemoteDaemons(async (...args) => {
    const link = await open(...args)
    return {
      ...link,
      async load() {
        reads++
        if (!holdNext) return link.load()
        holdNext = false
        const catalog = await link.load()
        held.resolve()
        await release.promise
        return catalog
      },
      subscribe(change, disconnected) {
        return link.subscribe(change, () => {
          disconnected()
          retiredChange = change
          change()
        })
      },
    }
  })
  return {
    registry,
    async holdRefresh(hostId: string) {
      holdNext = true
      pending = registry.connect(hostId)
      const staged = await Promise.race([held.promise.then(() => true), pending.then(() => false)])
      if (!staged) throw new Error('Could not stage the old catalog refresh.')
    },
    async verify(hostId: string, writer: WakuClient, project: Project, task: AgentSession) {
      if (!retiredChange) throw new Error('The original remote subscription did not disconnect.')
      const before = reads
      retiredChange()
      if (reads !== before) throw new Error('A retired callback triggered a replacement catalog read.')
      // The daemon excludes the writer from task-state broadcasts.
      if (writer === registry.clientFor(hostId)) throw new Error('Expected an independent writer.')
      const title = 'Live update after reconnect'
      const saved = await writer.request({
        type: 'saveTaskState',
        projects: [project],
        sessions: [{ ...task, title }],
        liveSessionIds: [task.id],
        sessionTails: [],
      })
      if (saved.type !== 'taskStateSaved') throw new Error('Could not update the remote fixture.')
      const deadline = AbortSignal.timeout(10_000)
      while (!deadline.aborted) {
        const host = registry.state.hosts[hostId]
        const catalog = host?.catalog
        if (host?.phase === 'connected' && catalog && 'type' in catalog &&
            catalog.sessions.some(row => row.id === task.id && row.title === title) && reads > before) {
          release.resolve()
          await pending
          const latest = registry.state.hosts[hostId]?.catalog
          if (!latest || !('type' in latest) ||
              !latest.sessions.some(row => row.id === task.id && row.title === title))
            throw new Error('The retired catalog displaced the replacement task update.')
          return
        }
        await Bun.sleep(25)
      }
      throw new Error('The replacement connection missed a live task update.')
    },
  }
}
