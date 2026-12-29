import { expect, test } from 'bun:test'
import type { MergeSubmitBackupProject, WakuClient } from '@waku/client'
import {
  backupConfirmation,
  backupProjects,
  backupRows,
  changeBackup,
  inspectBackup,
} from './merge-submit-backup'
import type { SyncProject } from './palette-sync'

const remote = { name: 'origin', destination: 'github.example/org/repo', fingerprint: 'one' }
const alternate = { name: 'mirror', destination: 'example.org/backups/repo', fingerprint: 'two' }
const target = { qaBranch: 'dev', remote, branch: 'archive/landed' }
const sha = '0123456789abcdef'
const state = { target, lastBackedUp: 'abcdef12345', pending: { sha, error: 'offline' } }
const info: MergeSubmitBackupProject = { qaBranch: 'dev', remotes: [remote, alternate], state }
const ready = () => true

function fixture(latest = info, reply: unknown = { type: 'ack' }) {
  const calls: unknown[] = []
  let current = true
  const client = {
    connected: true,
    async request(command: { type: string }) {
      calls.push(command)
      if (command.type === 'inspectMergeSubmitBackup')
        return { type: 'mergeSubmitBackupProject', project: latest }
      return reply
    },
  } as unknown as WakuClient
  const project: SyncProject = {
    id: 'entry',
    projectId: 'scoped-id',
    name: 'Example',
    cwd: '/work',
    daemon: 'host',
    client,
    remote: { hostId: 'host', identity: {}, projectId: 'real-id' },
    host: 'Builder',
    current: () => current,
  }
  return {
    project,
    calls,
    replace: () => {
      current = false
    },
    selection: { project, info },
  }
}

test('backup project list omits temporary projects and ranks visits before newest additions', () => {
  const { project } = fixture()
  const projects = [
    project,
    { ...project, projectId: 'new', createdAt: 10 },
    { ...project, projectId: 'old', createdAt: 4 },
    { ...project, projectId: 'tmp', temporary: true },
  ]
  const selected = backupProjects(
    projects,
    new Map([
      ['tmp', 0],
      ['scoped-id', 1],
    ]),
  )
  expect(selected.map((p) => p.projectId)).toEqual(['scoped-id', 'new', 'old'])
  expect(backupRows(selected, undefined, 'Builder', 'en', null)[0]?.detail).toBe('/work · Builder')
})

test('backup rows present configured remote once, pending error and last confirmed SHA', () => {
  const { selection } = fixture()
  const rows = backupRows([], selection, '', 'en', null)
  expect(rows.map((row) => row.action.type)).toEqual(['remote', 'retry', 'disable', 'remote'])
  expect(rows[0]?.detail).toBe('dev → origin/archive/landed · Last backed up abcdef12')
  expect(rows[1]?.label).toContain('01234567')
  expect(rows[1]?.detail).toContain('offline')
  expect(backupRows([], selection, 'mirror', 'en', null).map((row) => row.label)).toEqual(['mirror'])
  expect(
    backupRows([], { ...selection, info: { ...info, remotes: [], state: null } }, '', 'en', null),
  ).toEqual([])
})

test('source changes, repointed remotes and removal hide retry and leave disable reachable', () => {
  const { selection } = fixture()
  for (const changed of [
    { ...info, qaBranch: 'main' },
    { ...info, remotes: [{ ...remote, fingerprint: 'changed' }] },
    { ...info, remotes: [] },
  ]) {
    const rows = backupRows([], { ...selection, info: changed }, '', 'en', null)
    expect(rows.some((row) => row.action.type === 'retry')).toBe(false)
    expect(rows.some((row) => row.action.type === 'disable')).toBe(true)
    if (changed.remotes.length) expect(rows[0]?.detail).toContain('confirm again')
  }
})

test('branch input defaults to the saved branch or backup/source and reviews the exact destination', () => {
  const { selection, project } = fixture()
  const row = (selected: typeof remote, text: string) =>
    backupRows([], { ...selection, remote: selected }, text, 'en', null)[0]!
  expect(row(remote, '').action).toEqual({ type: 'enable', target })
  expect(row(alternate, '  ').label).toContain('mirror/backup/dev')
  expect(row(alternate, ' custom/one ').action).toEqual({
    type: 'enable',
    target: { ...target, remote: alternate, branch: 'custom/one' },
  })
  const warning = backupConfirmation(project, target, 'en')
  expect(warning.title).toContain('origin/archive/landed')
  expect(warning.detail).toContain('Example · dev → origin/archive/landed')
  expect(warning.detail).toContain(remote.destination)
  expect(warning.detail).toContain('earlier commits')
})

test('configuration uses the owning daemon project ID and includes the approved fingerprint', async () => {
  const { selection, calls } = fixture()
  const result = await changeBackup(selection, { type: 'enable', target }, 'en', ready)
  expect(result?.message).toContain('enabled')
  expect(calls).toEqual([
    { type: 'inspectMergeSubmitBackup', projectId: 'real-id' },
    { type: 'configureMergeSubmitBackup', projectId: 'real-id', target },
  ])
  const local = fixture()
  const project = { ...local.project, remote: undefined }
  expect((await changeBackup({ project, info }, { type: 'disable' }, 'en', ready))?.message).toContain(
    'turned off',
  )
  expect(local.calls[1]).toEqual({
    type: 'configureMergeSubmitBackup',
    projectId: project.projectId,
    target: null,
  })
})

test('preflight cancels stale changes before any write or retry', async () => {
  const retry = { type: 'retry', sha } as const
  for (const latest of [
    { ...info, qaBranch: 'different' },
    { ...info, state: null },
    { ...info, state: { ...state, pending: { sha: 'other', error: null } } },
    { ...info, remotes: [{ ...remote, fingerprint: 'new' }] },
  ]) {
    const { selection, calls } = fixture(latest)
    expect((await changeBackup(selection, retry, 'en', ready))?.info).toEqual(latest)
    expect(calls).toHaveLength(1)
  }
  const updated = fixture({ ...info, remotes: [{ ...remote, fingerprint: 'new' }] })
  await changeBackup(updated.selection, { type: 'enable', target }, 'en', ready)
  expect(updated.calls).toHaveLength(1)
  const canceled = fixture()
  expect(await changeBackup(canceled.selection, retry, 'en', () => false)).toBeUndefined()
  expect(canceled.calls).toHaveLength(1)
  const disconnected = fixture()
  const pending = inspectBackup(disconnected.project, 'en')
  disconnected.replace()
  await expect(pending).rejects.toThrow()
  await expect(inspectBackup(disconnected.project, 'en')).rejects.toThrow()
  expect(disconnected.calls).toHaveLength(1)
})

test('retry reports pushed or failed outcomes from the daemon without automatic replays', async () => {
  for (const status of ['pushed', 'failed']) {
    const { selection, calls } = fixture(info, {
      type: 'mergeSubmitBackupRetried',
      sha,
      backup: { status, error: 'push refused' },
    })
    const result = await changeBackup(selection, { type: 'retry', sha }, 'en', ready)
    expect(result?.message).toBe(status === 'pushed' ? 'Backed up 01234567' : 'push refused')
    expect(calls[1]).toEqual({ type: 'retryMergeSubmitBackup', projectId: 'real-id' })
    expect(calls).toHaveLength(2)
  }
  const unsupported = fixture(info, { type: 'ack' })
  await expect(changeBackup(unsupported.selection, { type: 'retry', sha }, 'en', ready)).rejects.toThrow(
    'unavailable',
  )
})

test('a late configuration reply cannot announce success for a replacement host or closed picker', async () => {
  for (const closed of [false, true]) {
    let open = true
    const { selection, calls, replace } = fixture(info, {
      then(resolve: (response: unknown) => void) {
        if (closed) open = false
        else replace()
        resolve({ type: 'ack' })
      },
    })
    const result = changeBackup(selection, { type: 'disable' }, 'en', () => open)
    if (closed) expect(await result).toBeUndefined()
    else await expect(result).rejects.toThrow()
    expect(calls).toHaveLength(2)
  }
})
