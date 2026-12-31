import { fileFinderTarget } from './file-finder-search'
import { terminalFileScope } from './terminal-file-finder'
import { createFileEditors, editorKey } from './git-file-editors'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createGitFileEditor } from './git-file-editor-store'

function fixture() {
  let disk = 'before'
  let root = '/repo'
  let failWrite = false
  let written = 0
  let reads = 0
  let nextRead: Promise<void> | undefined
  let release: (() => void) | undefined
  let delayed = false
  let connection: ((state: 'connected' | 'disconnected') => void) | undefined
  let began: (() => void) | undefined
  const started = new Promise<void>((resolve) => {
    began = resolve
  })
  const client = {
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      listener?.('connected')
      return () => {
        connection = undefined
      }
    },
    request: async ({ operation }: { operation: { type: string; content?: string } }) => {
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: root } },
        }
      if (operation.type === 'readTextFile' || operation.type === 'readFileAtRef') {
        reads++
        const content = disk
        const wait = nextRead
        nextRead = undefined
        if (wait) await wait
        return { type: 'workspace', result: { type: 'textFile', content } }
      }
      if (operation.type === 'writeTextFile') {
        written++
        began?.()
        if (delayed)
          await new Promise<void>((resolve) => {
            release = resolve
          })
        disk = operation.content!
        if (failWrite) throw new Error('connection lost')
        return { type: 'workspace', result: { type: 'ack' } }
      }
      throw new Error('unexpected request')
    },
  } as unknown as WakuClient
  return {
    client,
    get disk() {
      return disk
    },
    set disk(value: string) {
      disk = value
    },
    set root(value: string) {
      root = value
    },
    get written() {
      return written
    },
    set failWrite(value: boolean) {
      failWrite = value
    },
    get reads() {
      return reads
    },
    delayRead() {
      const deferred = Promise.withResolvers<void>()
      nextRead = deferred.promise
      return deferred.resolve
    },
    reconnect() {
      connection?.('connected')
    },
    delayWrite() {
      delayed = true
    },
    started,
    release() {
      release?.()
    },
    disconnect() {
      connection?.('disconnected')
    },
  }
}

async function loaded(editor: ReturnType<typeof createGitFileEditor>) {
  editor.start()
  if (!editor.getSnapshot().loading) return
  await new Promise<void>((resolve) => {
    const unsubscribe = editor.subscribe(() => {
      if (!editor.getSnapshot().loading) {
        unsubscribe()
        resolve()
      }
    })
  })
}

test('saving preserves edits made while the daemon is writing', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('first edit')
  f.delayWrite()
  const saving = editor.save()
  await f.started
  editor.edit('later edit')
  f.release()
  await saving
  expect(f.disk).toBe('first edit')
  expect(editor.getSnapshot().base).toBe('first edit')
  expect(editor.getSnapshot().text).toBe('later edit')
})

test('a reconnect invalidates an observed uncertain save until it is checked again', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  f.failWrite = true
  await editor.save()
  await editor.reconcile()
  expect(editor.getSnapshot().observed).toBe('my edit')
  f.disconnect()
  expect(editor.getSnapshot().observed).toBeNull()
  editor.acknowledge()
  expect(editor.getSnapshot().uncertain).toBeTrue()
  await editor.reconcile()
  editor.acknowledge()
  expect(editor.getSnapshot().uncertain).toBeFalse()
  editor.dispose()
})

test('a client replaced and restored during a save still leaves the outcome uncertain', async () => {
  const first = fixture()
  const second = fixture()
  const editor = createGitFileEditor(first.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  first.delayWrite()
  const saving = editor.save()
  await first.started
  editor.setClient(second.client)
  editor.setClient(first.client)
  first.release()
  await saving
  expect(editor.getSnapshot()).toMatchObject({ uncertain: true, submitted: 'my edit' })
  editor.dispose()
})

test('an uncertain save is checked before retry and retains later edits', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('first edit')
  f.delayWrite()
  f.failWrite = true
  const saving = editor.save()
  await f.started
  editor.edit('later edit')
  f.release()
  await saving
  expect(editor.getSnapshot().uncertain).toBe(true)
  await editor.save()
  expect(f.written).toBe(1)
  await editor.reconcile()
  expect(editor.getSnapshot().uncertain).toBe(true)
  expect(editor.getSnapshot().observed).toBe('first edit')
  editor.acknowledge()
  expect(editor.getSnapshot().uncertain).toBe(false)
  expect(editor.getSnapshot().base).toBe('first edit')
  expect(editor.getSnapshot().text).toBe('later edit')
})

test('an external edit prevents an overwrite and retains the draft', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  f.disk = 'external edit'
  await editor.save()
  expect(f.written).toBe(0)
  expect(editor.getSnapshot().text).toBe('my edit')
  expect(editor.getSnapshot().error).toContain('changed on disk')
})

test('a changed checkout cannot receive the draft and HEAD stays read-only', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  f.root = '/replacement'
  await editor.save()
  expect(f.written).toBe(0)
  expect(editor.getSnapshot().text).toBe('my edit')
  expect(editor.getSnapshot().error).toContain('checkout changed')

  const head = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'head' })
  await loaded(head)
  head.edit('must not change')
  await head.save()
  expect(head.getSnapshot().text).toBe('before')
  expect(f.written).toBe(0)
})

test('a late save acknowledgement after reconnect stays uncertain and retains edits', async () => {
  const first = fixture()
  const second = fixture()
  const editor = createGitFileEditor(first.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  first.delayWrite()
  const saving = editor.save()
  await first.started
  editor.setClient(second.client)
  first.release()
  await saving
  expect(editor.getSnapshot()).toMatchObject({
    base: 'before',
    text: 'my edit',
    uncertain: true,
    submitted: 'my edit',
  })
  expect(second.written).toBe(0)
  await editor.reconcile()
  expect(editor.getSnapshot().observed).toBe('before')
})

test('a connection change during save preflight prevents the old client write', async () => {
  let reads = 0
  let writes = 0
  let start!: () => void
  let release!: () => void
  const started = new Promise<void>((resolve) => {
    start = resolve
  })
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  const first = {
    request: async ({ operation }: { operation: { type: string } }) => {
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
        }
      if (operation.type === 'readTextFile') {
        if (++reads === 2) {
          start()
          await waiting
        }
        return { type: 'workspace', result: { type: 'textFile', content: 'before' } }
      }
      if (operation.type === 'writeTextFile') writes++
      return { type: 'workspace', result: { type: 'ack' } }
    },
  } as unknown as WakuClient
  const editor = createGitFileEditor(first, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  editor.edit('my edit')
  const saving = editor.save()
  await started
  editor.setClient(fixture().client)
  release()
  await saving
  expect(writes).toBe(0)
  expect(editor.getSnapshot()).toMatchObject({ text: 'my edit', uncertain: false })
  expect(editor.getSnapshot().error).toContain('connection changed')
})

test('large edits remain in the buffer when they exceed the reopenable limit', async () => {
  const { maxEditableFileUnits } = await import('./file-size-limit')
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'large.txt', source: 'worktree' })
  await loaded(editor)
  const text = 'x'.repeat(maxEditableFileUnits + 1)
  editor.edit(text)
  await editor.save()
  expect(f.written).toBe(0)
  expect(editor.getSnapshot().text).toBe(text)
  expect(editor.getSnapshot().error).toContain('too large')
  expect(editor.getSnapshot().uncertain).toBe(false)
})

test('a larger supported edit can be saved and reopened', async () => {
  const f = fixture()
  const target = { path: 'large.txt', source: 'worktree' } as const
  const editor = createGitFileEditor(f.client, '/repo', target)
  await loaded(editor)
  const text = 'large text '.repeat(100_000)
  editor.edit(text)
  await editor.save()
  expect(f.written).toBe(1)
  const reopened = createGitFileEditor(f.client, '/repo', target)
  await loaded(reopened)
  expect(reopened.getSnapshot().text).toBe(text)
})

const scope = { daemon: 'local', cwd: '/repo', taskId: 'task', privateTask: false }

test('inactive tabs observe only pending transitions without keeping clean editors alive', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const target = { path: 'a.txt', source: 'worktree' as const }
  const key = editorKey(scope, target)
  const changes: boolean[] = []
  const stop = cache.watch(key, () => changes.push(cache.pending(key)))
  const editor = cache.acquire(f.client, scope, target)
  await loaded(editor)
  editor.edit('a')
  editor.edit('ab')
  expect(changes).toEqual([true])
  cache.release(key, editor)
  expect(cache.acquire(f.client, scope, target)).toBe(editor)
  expect(cache.pending(editorKey({ ...scope, daemon: 'remote' }, target))).toBeFalse()
  expect(cache.pending(editorKey({ ...scope, cwd: '/other' }, target))).toBeFalse()
  expect(cache.pending(editorKey(scope, { ...target, source: 'head' }))).toBeFalse()
  f.delayWrite()
  const save = editor.save()
  await f.started
  editor.edit('before')
  expect(cache.pending(key)).toBeTrue()
  f.release()
  await save
  expect(changes).toEqual([true])
  editor.edit('ab')
  await Promise.resolve()
  expect(changes).toEqual([true, false])
  const reopened = cache.acquire(f.client, scope, target)
  expect(reopened).not.toBe(editor)
  await loaded(reopened)
  expect(reopened.getSnapshot().text).toBe('ab')
  stop()
  reopened.edit('next')
  expect(changes).toEqual([true, false])
})

test('a closed tab retains its uncertain save until the user acknowledges the observed file', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const target = { path: 'a.txt', source: 'worktree' as const }
  const key = editorKey(scope, target)
  const editor = cache.acquire(f.client, scope, target)
  await loaded(editor)
  f.failWrite = true
  editor.edit('save me')
  await editor.save()
  cache.release(key, editor)
  expect(cache.pending(key)).toBeTrue()
  expect(cache.acquire(f.client, scope, target)).toBe(editor)
  await editor.reconcile()
  expect(cache.pending(key)).toBeTrue()
  editor.acknowledge()
  expect(cache.pending(key)).toBeFalse()
})

test('agent previews reload clean worktree files and leave unsaved or uncertain edits alone', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', {
    path: 'ui.wireframe.json',
    source: 'worktree',
  })
  await loaded(editor)
  f.disk = 'revised'
  await editor.reloadIfClean()
  expect(editor.getSnapshot().text).toBe('revised')
  editor.edit('unsaved')
  f.disk = 'external change'
  await editor.reloadIfClean()
  expect(editor.getSnapshot().text).toBe('unsaved')
  f.disk = 'revised'
  f.failWrite = true
  await editor.save()
  expect(editor.getSnapshot().uncertain).toBe(true)
  f.disk = 'another change'
  await editor.reloadIfClean()
  expect(editor.getSnapshot().uncertain).toBe(true)
  expect(editor.getSnapshot().text).toBe('unsaved')
})

test('a preview reload preserves edits made before the disk read finishes', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', {
    path: 'ui.wireframe.json',
    source: 'worktree',
  })
  await loaded(editor)
  const base = editor.getSnapshot().base
  f.disk = 'revised'
  const refreshing = editor.reloadIfClean()
  editor.edit('typing')
  await refreshing
  expect(editor.getSnapshot()).toMatchObject({ base, text: 'typing', loading: false })
  expect(editor.hasPendingChanges()).toBeTrue()
})

const currentFile = { path: 'notes.txt', source: 'worktree', root: '/repo' } as const

test('focus and workspace refresh share a read without unmounting an unchanged editor', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', currentFile)
  await loaded(editor)
  const initial = editor.getSnapshot()
  const release = f.delayRead()
  const refresh = editor.reloadIfClean()
  void editor.reloadIfClean()
  expect(f.reads).toBe(2)
  expect(editor.getSnapshot()).toBe(initial)
  release()
  await refresh
  expect(editor.getSnapshot()).toBe(initial)
})

test('a background read cannot undo a save that completes while it is in flight', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', currentFile)
  await loaded(editor)
  const release = f.delayRead()
  const refresh = editor.reloadIfClean()
  editor.edit('saved during refresh')
  await editor.save()
  expect(f.disk).toBe('saved during refresh')
  release()
  await refresh
  expect(editor.getSnapshot()).toMatchObject({
    base: f.disk,
    text: f.disk,
    loading: false,
    saving: false,
    error: null,
  })
  expect(editor.hasPendingChanges()).toBeFalse()
})

test('a reconnected daemon refreshes clean text and ignores the previous connection reply', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', currentFile)
  await loaded(editor)
  f.disk = 'stale'
  const release = f.delayRead()
  const stale = editor.reloadIfClean()
  f.disconnect()
  f.disk = 'fresh'
  const changed = Promise.withResolvers<void>()
  const unsubscribe = editor.subscribe(changed.resolve)
  f.reconnect()
  await changed.promise
  unsubscribe()
  release()
  await stale
  expect(editor.getSnapshot().text).toBe('fresh')
  editor.edit('mine')
  f.disconnect()
  f.disk = 'external'
  f.reconnect()
  expect(f.reads).toBe(3)
  expect(editor.getSnapshot().text).toBe('mine')
})

test('refresh keeps the old buffer when the checkout changes and clears the error on recovery', async () => {
  const f = fixture()
  const editor = createGitFileEditor(f.client, '/repo', { path: 'a.txt', source: 'worktree' })
  await loaded(editor)
  f.root = '/different'
  f.disk = 'wrong file'
  await editor.reloadIfClean()
  expect(editor.getSnapshot().error).toContain('checkout changed')
  expect(editor.getSnapshot()).toMatchObject({ root: '/repo', text: 'before', base: 'before' })
  f.root = '/repo'
  f.disk = 'before'
  await editor.reloadIfClean()
  expect(editor.getSnapshot().error).toBeNull()
})

test('tasks sharing a checkout keep separate drafts and protect an intervening save', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const other = { ...scope, taskId: 'second' }
  const first = cache.acquire(f.client, scope, currentFile)
  await loaded(first)
  first.edit('first draft')
  cache.release(editorKey(scope, currentFile), first)

  expect(cache.pending(editorKey(other, currentFile))).toBeFalse()
  const second = cache.acquire(f.client, other, currentFile)
  await loaded(second)
  expect(second.getSnapshot().text).toBe('before')
  second.edit('second draft')
  await second.save()

  const resumed = cache.acquire(f.client, scope, currentFile)
  expect(resumed).toBe(first)
  expect(resumed.getSnapshot().text).toBe('first draft')
  await resumed.save()
  expect(resumed.getSnapshot().error).toContain('changed on disk')
  expect(f.disk).toBe('second draft')
  expect(f.written).toBe(1)
  expect(cache.pending(editorKey(scope, currentFile))).toBeTrue()
  expect(cache.pending(editorKey(other, currentFile))).toBeFalse()
})

test('private save recovery never appears on the regular task or another task', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const privateScope = { ...scope, privateTask: true }
  const marker = editorKey(scope, currentFile)
  let notifications = 0
  const stop = cache.watch(marker, () => notifications++)
  const editor = cache.acquire(f.client, privateScope, currentFile)
  await loaded(editor)
  editor.edit('pending private write')
  f.failWrite = true
  await editor.save()
  cache.release(editorKey(privateScope, currentFile), editor)
  expect(cache.acquire(f.client, privateScope, currentFile).getSnapshot().uncertain).toBeTrue()
  for (const other of [scope, { ...privateScope, taskId: 'other' }]) {
    const unrelated = cache.acquire(f.client, other, currentFile)
    expect(unrelated.getSnapshot()).toMatchObject({ uncertain: false, submitted: null, text: '' })
    expect(cache.pending(editorKey(other, currentFile))).toBeFalse()
  }
  expect(notifications).toBe(0)
  stop()
})

test('a nested terminal finder and Git share one dirty editor per pane and transport', async () => {
  for (const host of [undefined, { hostId: 'server', transport: 'ssh-a' }]) {
    const f = fixture()
    const cache = createFileEditors()
    const target = fileFinderTarget('/repo/sub', '/repo', 'file.ts')
    const finder = terminalFileScope('pane', host, 'local', '/repo/sub', false, {
      target,
      repository: '/repo',
    })
    const git = terminalFileScope('pane', host, 'local', '/repo', false)
    const file = { source: 'worktree' as const, path: 'sub/file.ts' }
    const editor = cache.acquire(f.client, finder, target)
    await loaded(editor)
    editor.edit('unsaved')
    cache.release(editorKey(finder, target), editor)
    expect(cache.acquire(f.client, git, file)).toBe(editor)
    expect(editor.getSnapshot().text).toBe('unsaved')
    const other = { hostId: 'server', transport: 'ssh-b' }
    for (const owner of [
      terminalFileScope('pane', other, 'local', '/repo', false),
      terminalFileScope('pane', host, 'local', '/repo', true),
      terminalFileScope('split', host, 'local', '/repo', false),
    ]) {
      expect(cache.pending(editorKey(owner, file))).toBe(false)
    }
    await editor.save()
    expect(cache.pending(editorKey(finder, target))).toBe(false)
  }
})

test('an explicit terminal finder root never adopts an unrelated repository', () => {
  for (const repository of [null, '/repo']) {
    const target = fileFinderTarget('/repo-other', repository, 'file.ts')
    const finder = terminalFileScope('pane', undefined, 'local', '/repo-other', false, {
      target,
      repository,
    })
    expect(finder.cwd).toBe('/repo-other')
    expect(target.root).toBe('/repo-other')
  }
})

test('terminal close covers only reviewed dirty buffers and rechecks the entire group', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const file = { path: 'file.ts', source: 'worktree' as const }
  const panes = ['one', 'two']
  const editors = await Promise.all(
    [...panes, 'other'].map(async (pane) => {
      const owner = terminalFileScope(pane, undefined, 'local', '/repo', false)
      const editor = cache.acquire(f.client, owner, file)
      await loaded(editor)
      editor.edit(pane)
      cache.release(editorKey(owner, file), editor)
      return editor
    }),
  )
  const first = cache.terminalChanges(panes)
  expect(first.map(({ state }) => state.text)).toEqual(panes)
  expect(cache.releaseTerminalFiles(panes, [])).toBeFalse()
  expect(cache.releaseTerminalFiles(panes, cache.terminalChanges(['one']))).toBeFalse()
  editors[1]!.edit('after confirmation opened')
  expect(cache.releaseTerminalFiles(panes, first)).toBeFalse()
  expect(cache.terminalChanges(panes)).toHaveLength(2)
  expect(cache.releaseTerminalFiles(panes, cache.terminalChanges(panes))).toBeTrue()
  expect(cache.terminalChanges(panes)).toHaveLength(0)
  expect(cache.terminalChanges(['other'])[0]?.state.text).toBe('other')
  expect(f.written).toBe(0)
})

test('a terminal save cannot be discarded in flight or after a lost reply changes its state', async () => {
  const f = fixture()
  const cache = createFileEditors()
  const owner = terminalFileScope('pane', undefined, 'local', '/repo', false)
  const editor = cache.acquire(f.client, owner, { path: 'file.ts', source: 'worktree' })
  await loaded(editor)
  editor.edit('draft')
  const ids = ['pane']
  const before = cache.terminalChanges(ids)
  f.failWrite = true
  f.delayWrite()
  const save = editor.save()
  await f.started
  const during = cache.terminalChanges(ids)
  expect(cache.releaseTerminalFiles(ids, during)).toBeFalse()
  f.release()
  await save
  expect(cache.releaseTerminalFiles(ids, before)).toBeFalse()
  expect(cache.releaseTerminalFiles(ids, during)).toBeFalse()
  expect(cache.terminalChanges(ids)[0]?.state.uncertain).toBeTrue()
  await editor.reconcile()
  editor.acknowledge()
  expect(cache.terminalChanges(ids)).toHaveLength(0)
  expect(cache.releaseTerminalFiles(ids, [])).toBeTrue()
  expect(f.written).toBe(1)
})
