import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createRemoteDaemons } from './remote-daemons'
import type { RemoteHost } from './remote-host-records'
import { bindRemoteDrafts } from './remote-service-bindings'
import { remoteDraftStore } from './remote-composer'

test('unopened remote drafts load once and offline edits only follow the same endpoint', async () => {
  const loads: string[] = []
  const writes: unknown[] = []
  const drops = new Map<string, () => void>()
  const remotes = createRemoteDaemons(async (host) => {
    const name = host.transport.kind === 'ssh' ? host.transport.destination : ''
    const client = {
      connected: true,
      request: async (command: { type: string }) => {
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
        if (command.type === 'loadComposerDrafts') {
          loads.push(name)
          return { type: 'composerDrafts', drafts: { sessions: { shared: { text: name } } } }
        }
        writes.push({ name, command })
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    return {
      client,
      close() {},
      load: async () => ({ type: 'taskState', projects: [], sessions: [] }),
      subscribe(_change, disconnect) {
        drops.set(host.id, disconnect)
        return () => { drops.delete(host.id) }
      },
    }
  })
  const stop = bindRemoteDrafts(remotes)
  const host = (id: string, destination: string): RemoteHost => ({
    id, name: id, transport: { kind: 'ssh', destination },
  })
  const peer = host('b', 'peer')
  const task = { id: 'shared' }
  try {
    remotes.setHosts([host('a', 'old'), peer])
    await Promise.all([remotes.connect('a'), remotes.connect('b')])
    const old = remotes.identityFor('a')!
    const store = remoteDraftStore(old)
    const other = remoteDraftStore(remotes.identityFor('b')!)
    expect(store.drafts.shared?.draft.text).toBe('old')
    expect(other.drafts.shared?.draft.text).toBe('peer')
    drops.get('a')!()
    expect(store.status).toBe('offline')
    store.edit(task, 'offline edit')
    await remotes.connect('a')
    expect(remotes.identityFor('a')).toBe(old)
    expect(writes).toEqual([{
      name: 'old',
      command: {
        type: 'applyComposerDraftChanges',
        changes: [{ target: { type: 'session', sessionId: 'shared' }, draft: { text: 'offline edit' } }],
      },
    }])

    await store.save(task)
    expect(store.drafts.shared?.dirty).toBe(false)
    drops.get('a')!()
    store.edit(task, 'old host only')
    remotes.setHosts([host('a', 'new'), peer])
    await remotes.connect('a')
    const next = remotes.identityFor('a')!
    expect(next).not.toBe(old)
    expect(remoteDraftStore(next).drafts.shared?.draft.text).toBe('new')
    expect(store.drafts.shared?.draft.text).toBe('old host only')
    expect(other.drafts.shared?.draft.text).toBe('peer')
    expect(writes).toHaveLength(1)
    expect(loads.sort()).toEqual(['new', 'old', 'old', 'peer'])
    stop()
    expect(other.status).toBe('offline')
    expect(remotes.clientFor('b')).toBeTruthy()
  } finally {
    stop()
    await remotes.stop()
  }
})
