import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { restoreRewindDraft, rewindDraftNotice } from './restore-rewind-draft'
import type { PendingRewind } from './rewind-workflow'

const checkout = { projectPath: '/work', cwd: '/work', incognito: false }

test('recovery preserves attachments, refuses to overwrite a draft, and can retry a failed save', async () => {
  let fail = false
  let saved: unknown
  const client = {
    request: async (command: { type: string; changes?: unknown }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      if (fail) throw new Error('offline')
      saved = command.changes
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task', incognito: false } as AgentSession
  const pending: PendingRewind = {
    version: 1,
    target: {
      taskId: 'task',
      messageId: 'message',
      turnId: 'turn',
      turnCount: 1,
      historyGeneration: 0,
      cwd: '/work',
    },
    prompt: 'replacement',
    attachments: [
      { path: '/work/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
    ],
    phase: 'sending',
  }
  for (const [changed, root] of [
    [{}, '/moved'],
    [{}, null],
    [{ archived_at: 5 }, '/work'],
    [{ incognito: true }, '/work'],
    [{ workspace: { kind: 'newWorktree' } }, '/work'],
    [{ workspace: { kind: 'worktree', path: '/work', adoptedBy: 'another' } }, '/work'],
    [{ workspace: { kind: 'worktree', path: '/moved' } }, '/work'],
  ] as const) {
    const current = { ...task, ...changed } as AgentSession
    const live = { ...checkout, projectPath: root }
    await expect(restoreRewindDraft(drafts, current, live, pending)).rejects.toThrow('checkout changed')
    expect(drafts.drafts.task).toBeUndefined()
    expect(saved).toBeUndefined()
  }
  for (const live of [{ ...checkout, cwd: '/other' }, { ...checkout, incognito: true }]) {
    await expect(restoreRewindDraft(drafts, task, live, pending)).rejects.toThrow('checkout changed')
    expect(drafts.drafts.task).toBeUndefined()
    expect(saved).toBeUndefined()
  }
  const stale = { ...task, id: 'private' }
  drafts.edit({ ...stale, incognito: true }, pending.prompt)
  drafts.setAttachments({ ...stale, incognito: true }, [...pending.attachments])
  await expect(restoreRewindDraft(drafts, stale, checkout, {
    ...pending,
    target: { ...pending.target, taskId: stale.id },
  })).rejects.toThrow('checkout changed')
  expect(saved).toBeUndefined()

  drafts.edit(task, 'existing')
  await expect(restoreRewindDraft(drafts, task, checkout, pending)).rejects.toThrow('Clear the composer')
  expect(drafts.drafts.task?.draft.text).toBe('existing')
  drafts.edit(task, '')
  fail = true
  await expect(restoreRewindDraft(drafts, task, checkout, pending)).rejects.toThrow('offline')
  expect(drafts.drafts.task?.draft.attachments).toEqual(pending.attachments)
  fail = false
  expect(await restoreRewindDraft(drafts, task, checkout, pending)).toBe(true)
  const { name, ...fields } = pending.attachments[0]!
  const reloaded = {
    ...pending,
    attachments: [{ name, ...fields, blob_reference: null }],
  }
  expect(await restoreRewindDraft(drafts, task, checkout, reloaded)).toBe(true)
  await expect(restoreRewindDraft(drafts, task, checkout, {
    ...pending,
    attachments: [{ ...pending.attachments[0]!, blob_reference: 'other-file' }],
  })).rejects.toThrow('Clear the composer')
  expect(JSON.parse(JSON.stringify(saved))).toMatchObject([
    { draft: { text: pending.prompt, attachments: pending.attachments } },
  ])
})

test('session-only rewind restoration keeps the prompt and warns against clearing recovery', async () => {
  const client = {
    request: async (command: { type: string }) => {
      if (command.type !== 'getSettings') throw new Error('Unexpected draft persistence')
      return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task' } as AgentSession
  const saved = await restoreRewindDraft(drafts, task, checkout, {
    version: 1,
    target: {
      taskId: task.id, messageId: 'message', turnId: 'turn',
      turnCount: 1, historyGeneration: 0, cwd: '/work',
    },
    prompt: 'unsent edit',
    attachments: [],
    phase: 'rewound',
  })
  expect(drafts.drafts.task?.draft.text).toBe('unsent edit')
  expect(saved).toBe(false)
  expect(rewindDraftNotice(saved)).toContain('Keep the recovery record')
})

test('recovery reports a concurrent composer edit instead of claiming the restored draft is still present', async () => {
  let release!: () => void
  let started!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  const saving = new Promise<void>((resolve) => {
    started = resolve
  })
  let first = true
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      if (first) {
        first = false
        started()
        await waiting
      }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task', incognito: false } as AgentSession
  const pending: PendingRewind = {
    version: 1,
    target: {
      taskId: 'task',
      messageId: 'message',
      turnId: 'turn',
      turnCount: 1,
      historyGeneration: 0,
      cwd: '/work',
    },
    prompt: 'saved edit',
    attachments: [],
    phase: 'sending',
  }
  const restoring = restoreRewindDraft(drafts, task, checkout, pending)
  await saving
  drafts.edit(task, 'new composer text')
  release()
  await expect(restoring).rejects.toThrow('composer changed')
  expect(drafts.drafts.task?.draft.text).toBe('new composer text')
})
