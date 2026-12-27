import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'
import { firstPromptStarted, newTask, prepareNewTask } from './new-task'
import { createQueueSaveJournal } from './queue-save-journal'
import { PromptDeliveryUncertainError, sendPrompt } from './send-prompt'

test('the prepared first message is not confirmation until the matching provider turn starts', () => {
  const { task, messageId, turnId } = prepareNewTask(newTask('project'), 'start')
  const first = { taskId: task.id, turnId }
  const check = (session: typeof task) => firstPromptStarted(session, 'project', first, messageId)
  expect(check(task)).toBe(false)
  const started = { ...task, turns: [{ ...task.turns[0]!, provider_turn_started: true }] }
  expect(check(started)).toBe(true)
  expect(check({ ...started, id: 'other' })).toBe(false)
  expect(check({ ...started, project_id: 'other' })).toBe(false)
  expect(check({ ...started, incognito: true })).toBe(false)
  expect(check({ ...started, messages: [{ ...task.messages[0]!, turn_id: 'other' }] })).toBe(false)
  expect(check({ ...started, messages: [{ ...task.messages[0]!, role: 'assistant' }] })).toBe(false)
  expect(check({ ...started, turns: [{ ...started.turns[0]!, id: 'other' }] })).toBe(false)
})

test('a lost first prompt reply blocks a replacement project draft across restart', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const storage = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    },
  })
  try {
    const prepared = prepareNewTask(newTask('project'), 'private prompt')
    const { task, messageId, turnId } = prepared
    const target = composerDraftTarget(task, task.project_id)
    const journal = createQueueSaveJournal('local')
    journal.begin('existing', { messageId: 'older' })
    const before = [...storage.entries()][0]!
    let recorded: unknown
    const client = {
      async request(command: { type: string }) {
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
        if (command.type === 'loadTaskState')
          return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
        if (command.type === 'workspace') return { type: 'workspace', result: { type: 'ack' } }
        if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
        if (command.type === 'promptWithConfiguration') {
          recorded = journal.read().get(target.id)
          throw new Error('reply lost')
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient
    const store = createComposerDraftStore(client, journal)
    await store.load()
    store.edit(target, prepared.text)
    const version = store.drafts[target.id]!.version
    await expect(sendPrompt(
      client, task, prepared.text, async () => {}, undefined, prepared, [], false,
      undefined, undefined, undefined, (ids) => store.recordFirstPrompt(task.project_id, ids),
    )).rejects.toBeInstanceOf(PromptDeliveryUncertainError)
    const expected = { messageId, firstTurn: { taskId: task.id, turnId } }
    expect(recorded).toEqual(expected)
    expect(storage.get(before[0])).toBe(before[1])
    expect([...storage.values()].join('')).not.toContain(prepared.text)
    store.notePendingQueueSave(target.id, version)
    expect(store.uncertain[target.id]).toMatchObject({ ...expected, draftVersion: version })
    const replacement = composerDraftTarget(newTask('project'), 'project')
    const restarted = createComposerDraftStore(client, createQueueSaveJournal('local'))
    await restarted.load()
    expect(restarted.uncertain[replacement.id]).toMatchObject({ ...expected, draftVersion: null })
    expect(() => restarted.checkFirstPrompt('project')).toThrow('previous message')
    restarted.checkFirstPrompt('unrelated')
    restarted.edit(replacement, 'different draft')
    await restarted.resolveUncertain(replacement, messageId, 'missing')
    expect(restarted.drafts[replacement.id]?.draft.text).toBe('different draft')
    restarted.checkFirstPrompt('project')
    expect(journal.read().has(target.id)).toBe(false)
    expect(storage.get(before[0])).toBe(before[1])
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('a confirmed first prompt clears only its submitted draft and rejects damaged receipts', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const storage = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    },
  })
  try {
    const client = {
      request: async () => ({
        type: 'settings', settings: { composer_drafts_experiment_enabled: false },
      }),
    } as unknown as WakuClient
    const journal = createQueueSaveJournal('local')
    const store = createComposerDraftStore(client, journal)
    await store.load()
    const target = composerDraftTarget(newTask('project'), 'project')
    for (const newer of [false, true]) {
      const { task, turnId, messageId } = prepareNewTask(newTask('project'), 'sent')
      store.edit(target, 'sent')
      store.recordFirstPrompt('project', { taskId: task.id, turnId, messageId })
      store.notePendingQueueSave(target.id, store.drafts[target.id]!.version)
      if (newer) store.edit(target, 'newer')
      await store.resolveUncertain(target, messageId)
      expect(store.drafts[target.id]?.draft.text ?? '').toBe(newer ? 'newer' : '')
      expect(journal.read().size).toBe(0)
    }
    const key = [...storage.keys()][0]!
    storage.set(key, JSON.stringify({ [target.id]: { messageId: 'sent', firstTurn: { taskId: 'old' } } }))
    expect(() => journal.read()).toThrow('damaged')
    expect(createComposerDraftStore(client, journal).beginSend('another')).toBe(false)
    expect(createQueueSaveJournal('different').read().size).toBe(0)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
