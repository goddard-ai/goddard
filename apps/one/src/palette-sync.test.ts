import { newProject } from './projects'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import type { WakuClient, RepoBranch } from '@waku/client'
import {
  includeStoppedTargets,
  pickerConflict,
  preparePickerResolution,
  prepareSyncProject,
  loadSyncTargets,
  syncTargets,
  syncProjectOrder,
  syncChoiceIndex,
  syncCheckout,
  syncProjects,
  probeProject,
} from './palette-sync'
import { beginGitOperation, pendingGitOperation } from './git-operation'
import { saveResolutionDraft, syncDetails } from './git-sync'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'

const target = { cwd: '/linked', branch: 'topic', upstream: 'origin/topic', current: true }
const branch: RepoBranch = {
  name: 'topic',
  sha: 'abc',
  checkedOutIn: '/linked',
  upstream: 'origin/topic',
}
function fixture() {
  const calls: any[] = []
  const records = new Map<string, string>()
  const storage = {
    get length() { return records.size },
    key: (index: number) => [...records.keys()][index] ?? null,
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (k: string, v: string) => records.set(k, v),
    removeItem: (k: string) => records.delete(k),
  } as unknown as Storage
  const state = {
    active: true,
    branch: 'topic',
    tracking: 'origin/topic',
    conflict: false,
    stopped: false,
    detached: 'stopped',
    head: 'original',
    progress: 'merge' as 'merge' | 'rebase',
    pulled: false,
    afterPull: () => {},
    origin: 'example',
    ahead: 2,
    behind: 0,
    upToDate: false,
    rejectPush: false,
    inspect: () => {},
  }
  let listener: ((state: 'connected' | 'disconnected') => void) | undefined
  const client = {
    connected: true,
    subscribeConnectionState(receive: NonNullable<typeof listener>) {
      listener = receive
      receive('connected')
      return () => { listener = undefined }
    },
    async request({ operation }: any) {
      calls.push(operation)
      const result = (result: unknown) => ({ type: 'workspace', result })
      const upstream = { name: state.tracking, ahead: state.ahead, behind: state.pulled ? state.behind : 1 }
      switch (operation.type) {
        case 'listRepoBranches':
          return result({ type: 'repoBranches', entries: [branch] })
        case 'inspectUpstreamStatus':
          return result({ type: 'upstreamStatus', snapshot: { current: state.branch, upstream } })
        case 'inspectGitPanel':
          state.inspect()
          return result({
            type: 'gitPanel',
            snapshot: {
              branch: state.branch, upstream, origin_url: state.origin,
              head: state.pulled && !state.upToDate && !state.conflict ? 'rebased' : state.head,
              can_push: state.ahead > 0,
            },
          })
        case 'push':
          if (state.rejectPush) throw new Error('Push rejected')
          return result({ type: 'ack' })
        case 'inspectBranchMetadata':
          return result({
            type: 'branchMetadata',
            snapshot: state.stopped && state.progress === 'rebase'
              ? { current: null, detached_head: state.detached }
              : { current: state.branch, detached_head: null },
          })
        case 'abortSync':
          state.stopped = false
          return result({ type: 'ack' })
        case 'pullUpstream':
          state.stopped = state.conflict
          state.pulled = true
          state.afterPull()
          return result({
            type: 'pull',
            outcome: state.conflict
              ? { conflict: { in_progress: state.progress, files: ['file'] } }
              : state.upToDate ? { upToDate: { upstream: state.tracking } } : 'clean',
          })
        default:
          throw new Error(operation.type)
      }
    },
  } as unknown as WakuClient
  const scope = { client, daemon: 'test', cwd: '/linked/sub', current: () => state.active }
  return {
    scope, state, storage, calls, records,
    reconnect() {
      listener?.('disconnected')
      listener?.('connected')
    },
  }
}

test('a reconnect during checkout verification does not dispatch the palette pull', async () => {
  const { scope, state, storage, calls, records, reconnect } = fixture()
  state.inspect = reconnect
  await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow('checkout')
  expect(calls.map((call) => call.type)).not.toContain('pullUpstream')
  expect(records.size).toBe(0)
})
test('tracked worktrees only, with the enclosing checkout first and no prefix collisions', async () => {
  const list = [
    { ...branch, name: 'other', checkedOutIn: '/link' },
    branch,
    { ...branch, remote: 'origin' },
    { ...branch, upstream: null },
    { ...branch, checkedOutIn: undefined },
  ]
  expect(syncTargets(list, '/linked/sub')).toEqual([
    target,
    { ...target, cwd: '/link', branch: 'other', current: false },
  ])
  const { scope, state } = fixture()
  expect(await loadSyncTargets(scope, true)).toEqual([target])
  expect(await loadSyncTargets(scope, false)).toEqual([{ ...target, current: false }])
  state.active = false
  await expect(loadSyncTargets(scope, true)).rejects.toThrow()
})
test('project probes prioritize ahead then behind, preserving order within each group', async () => {
  const { scope } = fixture()
  const projects = [
    [0, 0],
    [0, 2],
    [1, 1],
    [2, 0],
  ].map(([ahead, behind], i) => ({
    ...scope,
    projectId: String(i),
    id: String(i),
    name: 'repo',
    status: {
      current: 'topic',
      detached_head: null,
      upstream: { name: 'origin/topic', ahead: ahead!, behind: behind! },
    },
  }))
  expect(syncProjectOrder(projects).map((p) => p.id)).toEqual(['2', '3', '1', '0'])
  const recent = projects.map((p, i) => ({ ...p, recent: i }))
  expect(syncProjectOrder(recent).map((p) => p.id)).toEqual(['3', '2', '1', '0'])
  expect(
    syncProjectOrder(recent.map((p) => ({ ...p, selected: p.id === '2' }))).map((p) => p.id),
  ).toEqual(['2', '3', '1', '0'])
  expect((await probeProject(projects[0]!))?.upstream?.ahead).toBe(2)
})
test('sync uses the chosen checkout, honors merge settings and releases operation ownership', async () => {
  for (const merge of [true, false]) {
    const { scope, storage, calls, records } = fixture()
    await syncCheckout(scope, target, merge, storage)
    expect(calls.at(-1)).toEqual({ type: 'push', cwd: '/linked' })
    expect(calls.find((call) => call.type === 'pullUpstream')).toEqual({
      type: 'pullUpstream',
      cwd: '/linked',
      strategy: merge ? 'merge' : 'rebase',
    })
    expect(records.size).toBe(0)
    expect(pendingGitOperation(JSON.stringify(['test', '/linked']))).toBeUndefined()
  }
})
test('stale identities, changed upstream and unresolved commits block a pull', async () => {
  for (const reason of ['client', 'branch', 'tracking', 'commit']) {
    const { scope, state, storage, calls, records } = fixture()
    state.inspect = () => {
      if (reason === 'client') state.active = false
      if (reason === 'branch') state.branch = 'other'
      if (reason === 'tracking') state.tracking = 'origin/other'
      if (reason === 'commit')
        records.set('goddard.one.pending-commit:' + JSON.stringify(['test', '/linked']), 'pending')
    }
    await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow()
    expect(calls.some((c) => c.type === 'pullUpstream')).toBeFalse()
  }
})
test('a conflict survives palette dismissal and blocks another pull', async () => {
  const { scope, state, storage, records } = fixture()
  state.conflict = true
  expect(await syncCheckout(scope, target, true, storage)).toBeNull()
  const key = 'goddard.one.pending-sync:' + JSON.stringify(['test', '/linked'])
  expect(syncDetails(records.get(key)!)?.detail).toContain('merge')
  await expect(syncCheckout(scope, target, true, storage)).rejects.toThrow()
})
test('sync project ordering ranks search hits and preserves a keyboard selection across probes', () => {
  const { scope } = fixture()
  const entries = ['archive/Goddard', 'Goddard', 'other'].map((name, i) => ({
    ...scope,
    id: name,
    projectId: name,
    name,
    selected: i === 2,
    recent: 3 - i,
  }))
  const hits = syncProjectOrder(entries, 'goddard')
  expect(hits.map((item) => item.name)).toEqual(['Goddard', 'archive/Goddard'])
  const rows = entries.map((project) => ({ id: project.id, project }))
  expect(syncChoiceIndex(rows, null)).toBe(2)
  expect(syncChoiceIndex(rows.reverse(), 'archive/Goddard')).toBe(2)
  expect(syncChoiceIndex(rows, 'removed')).toBe(0)
})

test('a relocated project cannot be probed, pulled or published using a stale sync picker', async () => {
  for (const stage of ['open', 'inspect', 'pull']) {
    const { scope, state, storage, calls } = fixture()
    const project = newProject('/linked')
    const [row] = syncProjects(
      [project],
      'test',
      scope.client,
      (id, path) => project.id === id && project.path === path,
      () => 'work/linked',
    )
    expect(row!.name).toBe('work/linked')
    const move = () => { project.path = '/relocated' }
    if (stage === 'open') {
      move()
      expect(await probeProject(row!)).toBeUndefined()
      await expect(loadSyncTargets(row!, false)).rejects.toThrow('changed')
      expect(calls).toHaveLength(0)
    }
    if (stage === 'inspect') state.inspect = move
    if (stage === 'pull') state.afterPull = move
    await expect(syncCheckout(row!, target, false, storage)).rejects.toThrow()
    expect(calls.some((call) => call.type === 'pullUpstream')).toBe(stage === 'pull')
    expect(calls.some((call) => call.type === 'push')).toBeFalse()
  }
})

test('remote picker scopes reject replacement host identities', () => {
  const { scope } = fixture()
  let identity = 'first'
  const catalogs = {
    hosts: {
      h: { name: 'remote', catalog: { projects: [{ id: 'p', name: 'Repo', path: '/linked' }] } },
    },
    identityFor: () => identity,
    clientFor: () => scope.client,
  }
  const [remote] = syncProjects([], 'local', null, () => false,
    (id, host) => host === 'h' && id === 'p' ? 'server/Repo' : undefined, catalogs as any)
  expect(remote!.name).toBe('server/Repo')
  expect(remote!.current()).toBeTrue()
  identity = 'second'
  expect(remote!.current()).toBeFalse()
})

test('a branch already current with upstream publishes outgoing commits only when needed', async () => {
  for (const ahead of [0, 1]) {
    const { scope, state, storage, calls } = fixture()
    state.ahead = ahead
    state.upToDate = true
    await syncCheckout(scope, target, false, storage)
    expect(calls.filter((call) => call.type === 'push')).toHaveLength(ahead)
  }
})

test('branch sync stops before publishing after a changed checkout, reconnect or new receipt', async () => {
  for (const change of ['identity', 'origin', 'branch', 'upstream', 'behind', 'reconnect', 'receipt']) {
    const { scope, state, storage, calls, records, reconnect } = fixture()
    state.afterPull = () => {
      if (change === 'identity') state.active = false
      if (change === 'origin') state.origin = 'another'
      if (change === 'branch') state.branch = 'another'
      if (change === 'upstream') state.tracking = 'origin/another'
      if (change === 'behind') state.behind = 1
      if (change === 'reconnect') reconnect()
      if (change === 'receipt')
        records.set('goddard.one.pending-commit:' + JSON.stringify(['test', '/linked']), 'new')
    }
    await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow('Pull completed')
    expect(calls.some((call) => call.type === 'push')).toBe(false)
  }
})

test('a rejected picker push reports the failure without replaying the successful pull', async () => {
  const { scope, state, storage, calls, records } = fixture()
  state.rejectPush = true
  await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow('Check the remote')
  expect(calls.filter((call) => call.type === 'push')).toHaveLength(1)
  expect(calls.filter((call) => call.type === 'pullUpstream')).toHaveLength(1)
  expect(records.size).toBe(0)
  expect(pendingGitOperation(JSON.stringify(['test', '/linked']))).toBeUndefined()
})

test('a fetch advancing the tracking ref during the final push check stops publication', async () => {
  const { scope, state, storage, calls } = fixture()
  let checks = 0
  state.inspect = () => {
    if (state.pulled && ++checks === 1) state.behind = 1
  }
  await expect(syncCheckout(scope, target, false, storage)).rejects.toThrow('Upstream changed')
  expect(calls.some((call) => call.type === 'push')).toBe(false)
})

test('a detached checkout reappears only in its picker and a clean merge retry publishes it', async () => {
  const { scope, state, storage, calls, records } = fixture()
  state.conflict = true
  state.progress = 'rebase'
  await syncCheckout(scope, target, false, storage)
  const stopped = pickerConflict(scope, target.cwd, storage)!
  expect(stopped.canMerge).toBe(true)
  expect(includeStoppedTargets(scope, [], storage)).toEqual([
    { ...stopped.target, recovery: stopped.record },
  ])
  expect(includeStoppedTargets({ ...scope, daemon: 'other' }, [], storage)).toEqual([])
  expect(includeStoppedTargets({ ...scope, cwd: '/other' }, [], storage)).toEqual([])
  state.conflict = false
  await syncCheckout(scope, target, true, storage, { kind: 'merge', record: stopped.record })
  expect(calls.filter((op) => op.type === 'push').map((op) => op.cwd)).toEqual([target.cwd])
  expect(records.size).toBe(0)
})

test('chat recovery checks the stopped HEAD, preserves failed drafts and consumes only its own attempt', async () => {
  const { scope, state, storage, records } = fixture()
  state.conflict = true
  state.progress = 'rebase'
  await syncCheckout(scope, target, false, storage)
  const stopped = pickerConflict(scope, target.cwd, storage)!
  const prompts: string[] = []
  const open = async (prompt: string) => { prompts.push(prompt) }
  state.detached = 'another'
  await expect(preparePickerResolution(stopped, storage, open)).rejects.toThrow('no longer matches')
  state.detached = 'stopped'
  await expect(preparePickerResolution(stopped, storage, async () => {
    throw new Error('draft failed')
  })).rejects.toThrow('draft failed')
  expect(pickerConflict(scope, target.cwd, storage)?.record).toBe(stopped.record)
  await preparePickerResolution(stopped, storage, open)
  await expect(preparePickerResolution(stopped, storage, open)).rejects.toThrow('changed')
  expect(prompts).toHaveLength(1)
  expect(prompts[0]).toContain('continue the rebase')
  expect(records.size).toBe(0)
})

test('a new commit on the same branch cannot receive a stale merge abort or chat handoff', async () => {
  const { scope, state, storage, calls } = fixture()
  state.conflict = true
  await syncCheckout(scope, target, true, storage)
  const stopped = pickerConflict(scope, target.cwd, storage)!
  state.head = 'later'
  let opened = false
  await expect(preparePickerResolution(stopped, storage, async () => {
    opened = true
  })).rejects.toThrow('no longer matches')
  expect(opened).toBeFalse()
  await expect(syncCheckout(scope, target, true, storage, {
    kind: 'abort', record: stopped.record,
  })).rejects.toThrow('no longer matches')
  expect(calls.some((call) => call.type === 'abortSync')).toBeFalse()
  expect(pickerConflict(scope, target.cwd, storage)?.record).toBe(stopped.record)
})

test('replacing a remote under the same project ID cannot adopt a stopped picker sync', async () => {
  const { scope, state, storage, calls } = fixture()
  state.conflict = true
  const original = { ...scope, remoteOwner: 'first transport' }
  const replacement = { ...scope, remoteOwner: 'second transport' }
  await syncCheckout(original, target, true, storage)
  const stopped = pickerConflict(original, target.cwd, storage)!
  expect(pickerConflict(replacement, target.cwd, storage)).toBeNull()
  await expect(syncCheckout(replacement, target, true, storage, {
    kind: 'abort', record: stopped.record,
  })).rejects.toThrow('owner')
  expect(calls.some((op) => op.type === 'abortSync')).toBeFalse()
  expect(pickerConflict(original, target.cwd, storage)?.record).toBe(stopped.record)
})

test('picker recovery retains the conflict until the selected project draft is saved exactly once', async () => {
  const { scope, state, storage, records } = fixture()
  state.conflict = true
  await syncCheckout(scope, target, true, storage)
  const stopped = pickerConflict(scope, target.cwd, storage)!
  const writes: unknown[] = []
  let fail = true
  let move = false
  const client = {
    async request(command: { type: string }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { new_sessions: { linked: { text: 'Notes' } } } }
      if (fail) throw new Error('Save rejected')
      writes.push(command)
      if (move) state.head = 'later'
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const draft = composerDraftTarget({ id: 'linked' }, 'linked')
  const open = (prompt: string, _current: () => boolean, recheck: () => Promise<void>) =>
    saveResolutionDraft(store, draft, prompt, recheck)
  await expect(preparePickerResolution(stopped, storage, open)).rejects.toThrow('Save rejected')
  expect(pickerConflict(scope, target.cwd, storage)?.record).toBe(stopped.record)
  const text = store.drafts[draft.id]?.draft.text
  expect(text).toStartWith('Notes\n\n')
  expect(text).toContain('complete the merge')
  fail = false
  move = true
  await expect(preparePickerResolution(stopped, storage, open)).rejects.toThrow('no longer matches')
  expect(pickerConflict(scope, target.cwd, storage)?.record).toBe(stopped.record)
  move = false
  state.head = 'original'
  await preparePickerResolution(stopped, storage, open)
  expect(writes).toEqual([{
    type: 'applyComposerDraftChanges',
    changes: [{ target: { type: 'newSession', projectId: 'linked' }, draft: { text } }],
  }])
  expect(records.size).toBe(0)
})

for (const change of ['sending', 'uncertain', 'replaced', 'disabled'] as const) {
  test(`picker retains recovery when the draft becomes ${change} during the last checkout check`, async () => {
    const { scope, state, storage } = fixture()
    state.conflict = true
    await syncCheckout(scope, target, true, storage)
    const stopped = pickerConflict(scope, target.cwd, storage)!
    let enabled = true
    const store = createComposerDraftStore({
      async request(command: { type: string }) {
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
        if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
        return { type: 'ack' }
      },
    } as unknown as WakuClient)
    await store.load()
    const draft = composerDraftTarget({ id: 'linked' }, 'linked')
    const recovery = preparePickerResolution(stopped, storage, (prompt, _current, recheck) =>
      saveResolutionDraft(store, draft, prompt, async () => {
        await recheck()
        const slot = store.drafts[draft.id]
        if (!slot) return
        if (change === 'sending') store.beginSend(draft.id)
        if (change === 'uncertain') store.markUncertain(draft.id, 'message', slot.version)
        if (change === 'replaced') {
          store.edit(draft, 'Other notes')
          store.edit(draft, prompt)
          await store.save(draft)
        }
        if (change === 'disabled') {
          enabled = false
          await store.load()
        }
      }),
    )
    await expect(recovery).rejects.toThrow(/pending message|confirm/)
    expect(pickerConflict(scope, target.cwd, storage)?.record).toBe(stopped.record)
    expect(store.drafts[draft.id]?.draft.text).toContain('complete the merge')
  })
}

test('a late draft acknowledgment after disconnect cannot complete recovery', async () => {
  const client = {
    async request(command: { type: string }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      store.setClient(null)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  await expect(saveResolutionDraft(store, { id: 'task' }, 'Resolve')).rejects.toThrow('confirm')
  expect(store.drafts.task?.dirty).toBeTrue()
})

test('private and sync-disabled conflict instructions stay local', async () => {
  let enabled = true
  const client = {
    async request(command: { type: string }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      throw new Error('Unexpected write')
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  await saveResolutionDraft(store, { id: 'task', incognito: true }, 'Resolve')
  expect(store.drafts.task?.draft.text).toBe('Resolve')
  enabled = false
  await store.load()
  const draft = composerDraftTarget({ id: 'linked' }, 'linked')
  store.edit(draft, 'Notes')
  await saveResolutionDraft(store, draft, 'Merge')
  expect(store.drafts[draft.id]?.draft.text).toBe('Notes\n\nMerge')
})

test('picker refreshes the selected checkout after a partial sync, conflict and recovery', async () => {
  const { scope, state, storage } = fixture()
  const calls: string[] = []
  for (const path of ['/linked', '/linked/sub', '/linked-other', '/other'])
    subscribeWorkspaceInvalidation(scope.client, path, () => calls.push(path), path)
  subscribeWorkspaceInvalidation({} as WakuClient, 'remote', () => calls.push('remote'), '/linked')
  const project = { ...scope, cwd: '/other' }
  state.rejectPush = true
  await expect(syncCheckout(project, target, false, storage)).rejects.toThrow('Check the remote')
  expect(calls.splice(0)).toEqual(['/linked', '/linked/sub'])
  state.rejectPush = false
  state.conflict = true
  state.progress = 'rebase'
  await syncCheckout(project, target, false, storage)
  expect(calls.splice(0)).toEqual(['/linked', '/linked/sub'])
  const stopped = pickerConflict(project, target.cwd, storage)!
  state.conflict = false
  await syncCheckout(project, target, true, storage, { kind: 'merge', record: stopped.record })
  expect(calls).toEqual(['/linked', '/linked/sub'])
})

test('dismissing the project picker cancels remote resolution and upstream lookup before sync', async () => {
  const { scope, storage, calls } = fixture()
  const project = { ...scope, id: 'p', projectId: 'p', name: 'test' }
  let open = true
  const remote = prepareSyncProject({ ...project, resolveOwner: async () => 'ssh' }, true, storage, () => open)
  open = false
  expect(await remote).toBeUndefined()
  expect(calls).toEqual([])
  open = true
  const local = prepareSyncProject(project, true, storage, () => open)
  open = false
  expect(await local).toBeUndefined()
  expect(calls.map(call => call.type)).toEqual(['inspectUpstreamStatus'])
})

test('a project sync cannot cross reconnects or a competing checkout operation', async () => {
  const { scope, storage, reconnect, records } = fixture()
  const project = { ...scope, id: 'p', projectId: 'p', name: 'test' }
  const remote = prepareSyncProject({ ...project, resolveOwner: async () => 'ssh' }, true, storage, () => true)
  reconnect()
  await expect(remote).rejects.toThrow('checkout changed')
  const local = prepareSyncProject(project, true, storage, () => true)
  beginGitOperation(JSON.stringify([scope.daemon, scope.cwd]))!()
  await expect(local).rejects.toThrow('checkout changed')
  expect(records.size).toBe(0)
})

test('Enter selects the resolved project while Shift-Enter prepares its tracked branch', async () => {
  const { scope, storage, calls } = fixture()
  const project = { ...scope, id: 'p', projectId: 'p', name: 'test', resolveOwner: async () => 'ssh' }
  const selected = await prepareSyncProject(project, false, storage, () => true)
  expect(selected?.owner.remoteOwner).toBe('ssh')
  expect(selected?.target).toBeUndefined()
  expect(calls).toEqual([])
  const quick = await prepareSyncProject(project, true, storage, () => true)
  expect(quick?.target).toEqual({ ...target, cwd: scope.cwd, current: false })
  expect(quick?.owner.remoteOwner).toBe('ssh')
})

test('a terminal checkout change blocks picker sync and a later change stops publish after pull', async () => {
  for (const afterPull of [false, true]) {
    const { scope, state, storage, calls, records } = fixture()
    const terminal = { ...scope, verifyRoot: async () => afterPull && !state.pulled }
    await expect(syncCheckout(terminal, target, false, storage)).rejects.toThrow('checkout changed')
    expect(calls.some(call => call.type === 'pullUpstream')).toBe(afterPull)
    expect(calls.some(call => call.type === 'push')).toBe(false)
    expect(records.size).toBe(0)
    expect(pendingGitOperation(JSON.stringify(['test', '/linked']))).toBeUndefined()
  }
})

test('terminal root drift preserves a stopped sync without creating a resolution draft', async () => {
  const { scope, state, storage, records } = fixture()
  state.conflict = true
  state.progress = 'rebase'
  await syncCheckout(scope, target, false, storage)
  const before = [...records]
  for (const drift of ['before inspection', 'during inspection', 'during draft creation']) {
    let sameRoot = drift !== 'before inspection'
    const terminal = {
      ...scope,
      async verifyRoot() {
        const result = sameRoot
        if (drift === 'during inspection') sameRoot = false
        return result
      },
    }
    const stopped = pickerConflict(terminal, target.cwd, storage)!
    const prompts: string[] = []
    let opened = false
    await expect(preparePickerResolution(stopped, storage, async (prompt, _active, recheck) => {
      opened = true
      sameRoot = false
      await recheck()
      prompts.push(prompt)
    })).rejects.toThrow('terminal checkout changed')
    expect(opened).toBe(drift === 'during draft creation')
    expect(prompts).toEqual([])
    expect([...records]).toEqual(before)
  }
})

test('terminal sync stops before journaling a pull when checkout inspection changes the root', async () => {
  const { scope, state, storage, calls, records } = fixture()
  let sameRoot = true
  state.inspect = () => { sameRoot = false }
  const terminal = { ...scope, verifyRoot: async () => sameRoot }
  await expect(syncCheckout(terminal, target, false, storage)).rejects.toThrow('checkout changed')
  expect(calls.some(op => op.type === 'pullUpstream')).toBe(false)
  expect(records.size).toBe(0)
})

test('terminal recovery preserves a stopped rebase until abort, then guards the merge separately', async () => {
  for (const drift of ['before abort', 'after abort']) {
    const { scope, state, storage, calls, records } = fixture()
    state.conflict = true
    state.progress = 'rebase'
    await syncCheckout(scope, target, false, storage)
    const stopped = pickerConflict(scope, target.cwd, storage)!
    state.conflict = false
    calls.length = 0
    const terminal = {
      ...scope,
      verifyRoot: async () => !calls.some(op =>
        op.type === (drift === 'before abort' ? 'inspectBranchMetadata' : 'abortSync')),
    }
    await expect(syncCheckout(terminal, target, true, storage, {
      kind: 'merge', record: stopped.record,
    })).rejects.toThrow('checkout changed')
    expect(calls.some(op => op.type === 'abortSync')).toBe(drift === 'after abort')
    expect(calls.some(op => op.type === 'pullUpstream' || op.type === 'push')).toBe(false)
    expect([...records.values()]).toEqual(drift === 'before abort' ? [stopped.record] : [])
  }
})
