import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createGitFileEditor } from './git-file-editor-store'

function fixture() {
  let disk = 'before'
  let root = '/repo'
  let failWrite = false
  let written = 0
  let release: (() => void) | undefined
  let delayed = false
  let began: (() => void) | undefined
  const started = new Promise<void>((resolve) => {
    began = resolve
  })
  const client = {
    request: async ({ operation }: { operation: { type: string; content?: string } }) => {
      if (operation.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: root } },
        }
      if (operation.type === 'readTextFile' || operation.type === 'readFileAtRef')
        return { type: 'workspace', result: { type: 'textFile', content: disk } }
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
    delayWrite() {
      delayed = true
    },
    started,
    release() {
      release?.()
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
