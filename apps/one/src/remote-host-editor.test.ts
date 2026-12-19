import { expect, test } from 'bun:test'
import {
  changeHost,
  decodeHostChanges,
  editedHost,
  encodeHostChanges,
  hostFields,
  mergeHosts,
  sshAliases,
} from './remote-host-editor'
import { createRemoteDaemons } from './remote-daemons'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import type { WakuClient, ResponsePayload } from '@waku/client'

test('SSH config aliases use only concrete Host names, including multiple names per line', () => {
  expect(
    sshAliases(' HostName ignored\nHOST one two # three\nHost !skip a?b *.local four\n'),
  ).toEqual(['one', 'two', 'four'])
})

test('saving uses only the active transport, trims fields and defaults the label', () => {
  const fields = {
    ...hostFields(),
    destination: '  user@host ',
    token: ' unused ',
    address: ' example:123 ',
  }
  const ssh = editedHost(fields)
  expect(ssh.name).toBe('user@host')
  expect(hostFields(ssh).token).toBe('')
  const direct = editedHost({ ...fields, kind: 'direct' }, ssh.id)
  expect(direct.name).toBe('example:123')
  expect(direct.transport).toEqual({ kind: 'direct', address: 'example:123', token: 'unused' })
  expect(() => editedHost({ ...fields, destination: '-oProxyCommand' })).toThrow('SSH destination')
  expect(() => editedHost({ ...fields, kind: 'direct', token: ' ' })).toThrow('address and a token')
})

test('One overlays edits and removals without copying unrelated Rust credentials', () => {
  const original = editedHost({
    ...hostFields(),
    kind: 'direct',
    address: 'fixture:123',
    token: 'private-fixture',
  })
  const base = [original, editedHost({ ...hostFields(), destination: 'other' })]
  const added = editedHost({ ...hostFields(), destination: 'new' })
  const first = changeHost(base, decodeHostChanges(null), added.id, added)
  expect(encodeHostChanges(first)).not.toContain('private-fixture')
  const edited = editedHost({ ...hostFields(), destination: 'changed' }, original.id)
  const second = changeHost(base, first, original.id, edited)
  expect(mergeHosts(base, decodeHostChanges(encodeHostChanges(second)))).toEqual([
    edited,
    base[1],
    added,
  ])
  const removed = changeHost(base, second, original.id, null)
  expect(mergeHosts(base, decodeHostChanges(encodeHostChanges(removed)))).toEqual([base[1], added])
  expect(base[0]).toEqual(original)
  expect(() => decodeHostChanges('{"version":1,"remote_hosts":[{}],"removed":[]}')).toThrow()
})

test('save and retry authenticate catalog-less hosts, replacing and removing only their own link', async () => {
  const calls: string[] = []
  const remotes = createRemoteDaemons(async (host, interactive) => {
    calls.push(host.name + ':' + interactive)
    if (calls.length === 1) throw new Error('cancelled')
    return {
      client: {} as WakuClient,
      subscribe: () => () => {},
      close() {
        calls.push('close ' + host.name)
      },
      load: async () =>
        ({ type: 'taskState', projects: [], sessions: [] }) as unknown as Extract<
          ResponsePayload,
          { type: 'taskState' }
        >,
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.start()
  const ssh = editedHost({ ...hostFields(), destination: 'first' })
  await catalogs.applyHostEdit([ssh], ssh.id)
  expect(catalogs.hosts[ssh.id]?.phase).toBe('error')
  await catalogs.reconnectHost(ssh.id)
  expect(catalogs.hosts[ssh.id]?.phase).toBe('connected')
  const direct = editedHost(
    { ...hostFields(), kind: 'direct', address: 'second', token: 'fixture' },
    ssh.id,
  )
  await catalogs.applyHostEdit([direct], ssh.id)
  await catalogs.applyHostEdit([], ssh.id)
  expect(catalogs.hosts[ssh.id]).toBeUndefined()
  catalogs.dispose()
  await remotes.stop()
  expect(calls).toEqual(['first:true', 'first:true', 'close first', 'second:false', 'close second'])
})
