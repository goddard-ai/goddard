import { expect, test } from 'bun:test'
import type { Command, EvalAnswer, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { evaluatePaste, pasteCategory } from './paste-classification'

function answer(choice: string, confidence?: number): EvalAnswer {
  return { type: 'choice', choice, confidence, probabilities: { [choice]: 1 } }
}

test('classification requires a known choice and finite confidence in the desktop range', () => {
  expect(pasteCategory(answer('bug_report', 0.7))).toBe('Bug report')
  expect(pasteCategory(answer('code', 1))).toBe('Code')
  for (const score of [undefined, NaN, Infinity, 0.69999, 1.01])
    expect(pasteCategory(answer('code', score))).toBeUndefined()
  for (const key of ['other', 'constructor', 'unknown'])
    expect(pasteCategory(answer(key, 1))).toBeUndefined()
  expect(pasteCategory({ type: 'noul', noul: 1 })).toBeUndefined()
})

function fixture() {
  const calls: Command[] = []
  const entry = { credentialConfigured: true, config: { account_id: 'test' } }
  const pending = Promise.withResolvers<void>()
  const started = Promise.withResolvers<void>()
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings')
        return {
          type: 'settings',
          settings: {
            eval: { provider: 'cloudflare' },
            inference: { cloudflare: entry },
            composer_drafts_experiment_enabled: false,
          },
        }
      if (command.type !== 'evaluate') throw Error('unexpected request')
      started.resolve()
      await pending.promise
      return { type: 'evaluation', evaluation: { answers: { category: answer('logs', 0.9) } } }
    },
  } as unknown as WakuClient
  return { client, calls, entry, pending, started }
}

test('skip stale visits, unconfigured backends and edits exceeding the byte budget', async () => {
  const { client, calls, entry } = fixture()
  const text = '🧪'.repeat(16384)
  await evaluatePaste(client, text + 'x', () => true)
  await evaluatePaste(client, text, () => false)
  expect(calls).toEqual([])
  entry.credentialConfigured = false
  await evaluatePaste(client, text, () => true)
  entry.credentialConfigured = true
  entry.config.account_id = ' '
  await evaluatePaste(client, text, () => true)
  entry.config.account_id = 'account'
  let active = true
  const check = evaluatePaste(client, text, () => active)
  active = false
  await check
  expect(calls.map((call) => call.type)).toEqual(['getSettings', 'getSettings', 'getSettings'])
})

test('a late answer follows a moved revision without resaving or advancing the draft', async () => {
  const { client, calls, pending, started } = fixture()
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'task', incognito: false }
  const text = '🧪'.repeat(16384)
  const chip = { start: 0, end: text.length, revision: 'a' }
  store.edit(task, text + 'suffix', [chip])
  const other = fixture()
  expect(await store.classifyPaste(other.client, task, 'a', () => true)).toBe(false)
  expect(other.calls).toEqual([])
  const result = store.classifyPaste(client, task, 'a', () => true)
  await started.promise
  expect(calls.at(-1)).toMatchObject({
    type: 'evaluate',
    feature: 'paste-classification',
    timeoutSecs: 5,
    state: { pastedText: text },
    questions: { category: { type: 'choice' } },
  })
  store.edit(task, 'x' + text + 'suffix', [{ ...chip, start: 1, end: text.length + 1 }])
  const version = store.drafts.task!.version
  pending.resolve()
  expect(await result).toBe(true)
  expect(store.drafts.task!.version).toBe(version)
  expect(store.drafts.task!.pastes?.[0]?.category).toBe('Logs')
  expect(await store.classifyPaste(client, task, 'a', () => true)).toBe(false)
  expect(calls.map((call) => call.type)).toEqual(['getSettings', 'getSettings', 'evaluate'])
})

test('daemon changes, edits, removal and evaluation failures leave new drafts alone', async () => {
  for (const action of ['disconnect', 'revision', 'remove', 'error', 'visit']) {
    const { client, pending, started } = fixture()
    const store = createComposerDraftStore(client)
    await store.load()
    const task = { id: 'task', incognito: false }
    const chip = { start: 0, end: 3, revision: 'a' }
    store.edit(task, 'abc', [chip])
    let active = true
    const result = store.classifyPaste(client, task, 'a', () => active)
    await started.promise
    if (action === 'disconnect') store.setClient(null)
    if (action === 'revision') store.edit(task, 'abc', [{ ...chip, revision: 'b' }])
    if (action === 'remove') store.edit(task, '')
    if (action === 'visit') active = false
    if (action === 'error') pending.reject(Error('offline'))
    else pending.resolve()
    expect(await result).toBe(false)
    expect(store.drafts.task?.pastes?.[0]?.category).toBeUndefined()
  }
})
