import { expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import {
  canEditQueuedFollowUp,
  queuedFollowUpEditText,
  restoreQueuedFollowUp,
} from './queued-follow-up-edit'

test('queued inline chips return their payloads to the composer', () => {
  const message = {
    content: 'review full pasted text',
    display_content: 'review \uFFF9Pasted text\uFFFA',
    atoms: [{ label: 'Pasted text', payload: 'full pasted text', session_id: null }],
    attachments: [],
  } as unknown as QueuedMessage
  expect(canEditQueuedFollowUp(message)).toBe(true)
  expect(queuedFollowUpEditText(message)).toBe('review full pasted text')
})

test('an annotated follow-up remains queued when its structured draft cannot be restored', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task', incognito: false } as AgentSession
  const message = {
    content:
      'Annotation 1:\n> quoted\n\nComment: note\n\nWhen responding, refer to the annotations above by their label (e.g. "Annotation 1") when appropriate.\n\nplease fix',
    display_content: '> quoted\n\nnote\n\nplease fix',
    attachments: [],
  } as unknown as QueuedMessage
  let removed = false
  expect(canEditQueuedFollowUp(message)).toBe(false)
  await expect(
    restoreQueuedFollowUp(drafts, task, message, async () => {
      removed = true
    }),
  ).rejects.toThrow('cannot be safely restored')
  expect(removed).toBe(false)
  expect(drafts.drafts.task).toBeUndefined()
})

test('a changed composer keeps the queued message during a delayed draft save', async () => {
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
  const message = { content: 'queued text', attachments: [] } as unknown as QueuedMessage
  let removals = 0
  const editing = restoreQueuedFollowUp(drafts, task, message, async () => {
    removals++
  })
  await saving
  drafts.edit(task, 'new text')
  release()
  await expect(editing).rejects.toThrow('composer changed')
  expect(removals).toBe(0)
  expect(drafts.drafts.task?.draft.text).toBe('new text')
})

test('a failed draft save keeps the queue and the same edit can be retried', async () => {
  let fail = true
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      if (fail) throw new Error('save failed')
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task', incognito: false } as AgentSession
  const message = { content: 'queued text', attachments: [] } as unknown as QueuedMessage
  let removals = 0
  const remove = async () => {
    removals++
  }
  await expect(restoreQueuedFollowUp(drafts, task, message, remove)).rejects.toThrow('save failed')
  expect(removals).toBe(0)
  fail = false
  await restoreQueuedFollowUp(drafts, task, message, remove)
  expect(removals).toBe(1)
})

test('editing still works when draft persistence is intentionally disabled', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task', incognito: false } as AgentSession
  const message = { content: 'queued text', attachments: [] } as unknown as QueuedMessage
  let removals = 0
  await restoreQueuedFollowUp(drafts, task, message, async () => {
    removals++
  })
  expect(drafts.drafts.task?.draft.text).toBe('queued text')
  expect(removals).toBe(1)
})

test('editing a temporary follow-up restores its draft without saving it', async () => {
  const commands: string[] = []
  const client = {
    request: async (command: { type: string }) => {
      commands.push(command.type)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'private', incognito: true } as AgentSession
  const message = { content: 'private queued text', attachments: [] } as unknown as QueuedMessage
  let removed = false
  await restoreQueuedFollowUp(drafts, task, message, async () => { removed = true })
  expect(drafts.drafts.private?.draft.text).toBe('private queued text')
  expect(removed).toBe(true)
  expect(commands).toEqual(['getSettings', 'loadComposerDrafts'])
})

test('legacy attachment suffixes restore without duplicating mentions on resend', () => {
  const message = {
    content: 'review @file @file [session "Other" (task_id: task-2)]',
    display_content: null,
    attachments: [
      { path: '/work/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
      { path: '/work/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
      { path: '', mention: '', name: 'Other', is_dir: false, is_image: false, session_id: 'task-2' },
    ],
  } as unknown as QueuedMessage
  expect(canEditQueuedFollowUp(message)).toBe(true)
  expect(queuedFollowUpEditText(message)).toBe('review')
  expect(queuedFollowUpEditText({ ...message, content: message.content.slice(7) })).toBe('')
})

test('legacy attachments with an unrecognized prompt remain protected', () => {
  const message = {
    content: 'review a file',
    display_content: null,
    attachments: [
      { path: '/work/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
    ],
  } as unknown as QueuedMessage
  expect(canEditQueuedFollowUp(message)).toBe(false)
  expect(() => queuedFollowUpEditText(message)).toThrow('cannot be safely restored')
  expect(canEditQueuedFollowUp({ ...message, content: 'review  @file' })).toBe(false)
})
