import { test, expect } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { consumeLandSubmission, dispatchComposerLand } from './landing-submission'

test('only the bare local land command consumes draft text and a repeated submit cannot send it', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'one' }
  const text = '  /land\n'
  store.edit(task, text)
  store.setAttachments(task, [
    { path: '/keep.txt', mention: '@keep.txt', name: 'keep.txt', is_dir: false, is_image: false },
  ])
  const version = store.drafts.one!.version
  let starts = 0
  const submit = (input: string) =>
    consumeLandSubmission(input, store, task, version, () => starts++)
  for (const prompt of ['/Land', '/land topic', 'explain /land', '/landing'])
    expect(submit(prompt)).toBe(false)
  expect(submit(text)).toBe(true)
  expect(store.drafts.one!.draft.text).toBe('')
  expect(store.drafts.one!.draft.attachments?.[0]?.name).toBe('keep.txt')
  store.edit(task, 'next prompt')
  expect(submit(text)).toBe(true)
  expect(store.drafts.one!.draft.text).toBe('next prompt')
  expect(starts).toBe(1)
})
test('composer landing cannot cross hosts, tasks, checkout paths or base changes', () => {
  const client = {} as WakuClient
  const task = {
    id: 'a',
    workspace: { kind: 'worktree', path: '/checkout', baseBranch: 'main' },
  } as AgentSession
  let starts = 0
  const owner = {
    taskId: 'a',
    client,
    cwd: '/checkout',
    base: 'main',
    current: () => true,
    run: async () => {
      starts++
    },
  }
  const notices: string[] = []
  const notify = (message: string) => notices.push(message)
  for (const patch of [
    { client: {} as WakuClient },
    { taskId: 'b' },
    { cwd: '/other' },
    { base: 'other' },
    { current: () => false },
  ]) {
    dispatchComposerLand(task, client, { ...owner, ...patch }, notify)
  }
  dispatchComposerLand(task, client, null, notify)
  dispatchComposerLand({ ...task, workspace: { kind: 'local' } }, client, owner, notify)
  expect(notices.at(-1)).toContain('nothing to land')
  dispatchComposerLand({ ...task, workspace: { kind: 'local' } }, client, owner, notify, 'zh-CN')
  expect(notices.at(-1)).toContain('没有需要合入的内容')
  expect(starts).toBe(0)
  dispatchComposerLand(task, client, owner, notify)
  expect(starts).toBe(1)
})
