import { expect, test } from 'bun:test'
import type { AutoPromptRule, Command, DaemonSettings, WakuClient } from '@waku/client'
import {
  actionEnabled,
  createSuggestions,
  importedSuggestions,
  suggestionRows,
} from './suggestion-settings'
import {
  collectPrompt,
  completePrompt,
  promptDraft,
  previewPrompt,
  readyRule,
  updateRules,
} from './auto-prompt-rules'
import { jevValues, saveJev } from './jev-settings'
import { compactTokens, usageRows } from './jev-usage'

const rule: AutoPromptRule = {
  id: 'a',
  name: 'Review',
  prompt: 'Follow up',
  threshold: 0.7,
  enabled: true,
  questions: [
    { id: 'first', instructions: 'Done?', weight: 3 },
    { id: 'second', instructions: 'Ready?', weight: 1 },
  ],
}
function fixture(respond: (command: Command) => unknown) {
  const commands: Command[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      commands.push(command)
      return respond(command)
    },
  } as unknown as WakuClient
  return { commands, client }
}
test('per-profile suggestions retain individual opt-outs when the master switch changes', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const prefs = createSuggestions()
  const defaults = importedSuggestions({ disabled_suggested_actions: ['future', 'commit'] })
  prefs.restore('a', defaults, storage)
  expect(actionEnabled(prefs.state, 'land')).toBe(true)
  prefs.toggle(storage, 'land')
  prefs.toggle(storage)
  prefs.restore('b', defaults, storage)
  expect(actionEnabled(prefs.state, 'land')).toBe(true)
  prefs.restore('a', defaults, storage)
  expect(prefs.state.enabled).toBe(false)
  prefs.toggle(storage)
  expect(prefs.state.disabled).toEqual(['future', 'commit', 'land'])
  expect(actionEnabled(prefs.state, 'land')).toBe(false)
  expect(suggestionRows('en', prefs.state.disabled).at(-1)?.description).toContain('Off')
  expect(
    prefs.toggle(
      {
        ...storage,
        setItem() {
          throw Error()
        },
      },
      'land',
    ),
  ).toBe(false)
  expect(actionEnabled(prefs.state, 'land')).toBe(false)
})
test('usage shows untracked totals and renders unfamiliar tags with counts', () => {
  const totals = { calls: 4, callsWithUsage: 3, inputTokens: 1500, outputTokens: 1000000 }
  const stats = {
    totals,
    features: { unknown: totals, 'next-action': totals },
    routeClassCounts: {},
    providerRouteClassCounts: {},
  }
  expect(usageRows('en', undefined, '')).toEqual([])
  const rows = usageRows('en', stats, '')
  expect(rows[0]?.description).toContain('1 ran before')
  expect(rows[0]?.tokens).toBe('1.50K in · 1M out')
  expect(rows[1]?.calls).toBe('4 calls')
  expect(rows[2]?.description).toBe('4 calls')
  expect(usageRows('ja', stats, 'next-action')[0]?.title).not.toBe(rows[1]?.title)
  expect(usageRows('en', stats, 'actions suggested')).toEqual([rows[1]!])
  expect([999, 1125, 12500, 100500, 1200000000, 1000000000000].map(compactTokens)).toEqual([
    '999',
    '1.12K',
    '12.5K',
    '100K',
    '1.20B',
    '1T',
  ])
})
test('prompt edits trim fields, reject invalid values, and always disable the rule', () => {
  const draft = promptDraft(rule)
  draft.name = ' A\nB '
  expect(collectPrompt('en', draft)).toEqual({ ...rule, enabled: false, name: 'A B' })
  for (const threshold of ['-1', '1.01', 'NaN', '0x1'])
    expect(() => collectPrompt('en', { ...draft, threshold })).toThrow()
  for (const weight of ['0', '-1', 'Infinity'])
    expect(() =>
      collectPrompt('en', { ...draft, questions: [{ ...draft.questions[0]!, weight }] }),
    ).toThrow()
  expect(() => collectPrompt('en', { ...draft, questions: [] })).toThrow()
  expect(readyRule(collectPrompt('en', { ...draft, threshold: '' }))).toBe(false)
})
test('save preserves unrelated rules, rejects stale edits, and requires explicit activation', async () => {
  const other = { ...rule, id: 'b' }
  const settings = { auto_prompts: [other, rule] } as DaemonSettings
  const { client, commands } = fixture((c) =>
    c.type === 'getSettings' ? { type: 'settings', settings } : { type: 'ack' },
  )
  const values = await saveJev(
    client,
    jevValues(settings),
    { promptRule: { before: rule, save: { ...rule, name: 'Changed' } } },
    () => true,
  )
  expect(values.prompts).toEqual([other, { ...rule, name: 'Changed', enabled: false }])
  expect(commands[1]).toMatchObject({
    type: 'updateSettings',
    settings: { auto_prompts: values.prompts },
  })
  const before = values.prompts[1]!
  expect(updateRules(values.prompts, { before, action: 'toggle' })[1]?.enabled).toBe(true)
  expect(updateRules(values.prompts, { before, action: 'remove' })).toEqual([other])
  expect(() => updateRules(values.prompts, { save: before })).toThrow()
  const incomplete = { ...before, threshold: null }
  expect(() => updateRules([incomplete], { before: incomplete, action: 'toggle' })).toThrow()
  await expect(
    saveJev(client, values, { promptRule: { before, action: 'remove' } }, () => true),
  ).rejects.toThrow()
  expect(commands).toHaveLength(3)
})
test('Jev suggests only missing values and rejects uncertain choices', async () => {
  const draft = promptDraft(rule)
  draft.questions[0]!.weight = ''
  draft.threshold = ''
  const partial = collectPrompt('en', draft)
  const answer = {
    type: 'choice',
    choice: '3',
    confidence: 0.5,
    probabilities: { '3': 0.8, '2': 0.2 },
  }
  const { client, commands } = fixture(() => ({
    type: 'evaluation',
    evaluation: {
      answers: {
        'weight:first': answer,
        threshold: {
          type: 'choice',
          choice: '0.80',
          confidence: 0.8,
          probabilities: { '0.80': 0.9 },
        },
      },
    },
  }))
  expect(await completePrompt(client, 'en', partial)).toEqual({
    ...rule,
    enabled: false,
    threshold: 0.8,
  })
  const command = commands[0]
  expect(command?.type === 'evaluate' && Object.keys(command.questions)).toEqual([
    'weight:first',
    'threshold',
  ])
  answer.confidence = 0.49
  await expect(completePrompt(client, 'en', partial)).rejects.toThrow()
  answer.confidence = 0.8
  answer.probabilities = { '3': 0.55, '2': 0.45 }
  await expect(completePrompt(client, 'en', partial)).rejects.toThrow()
  await completePrompt(client, 'en', rule)
  expect(commands).toHaveLength(3)
})
test('preview scores only the selected completed turn without dispatching a follow-up', async () => {
  const session = {
    id: 'task',
    provider: 'codex',
    turns: [{ id: 'last', status: 'completed' }],
    messages: [
      { turn_id: 'last', role: 'user', content: 'raw', display_content: 'visible' },
      { turn_id: 'last', role: 'assistant', content: 'a'.repeat(4200) },
    ],
    transcript_blocks: [],
  }
  const { client, commands } = fixture((c) =>
    c.type === 'hydrateSession'
      ? { type: 'session', session }
      : {
          type: 'evaluation',
          evaluation: {
            answers: { first: { type: 'noul', noul: 1 }, second: { type: 'noul', noul: 0 } },
          },
        },
  )
  expect(await previewPrompt(client, 'en', rule, 'task', () => true)).toMatchObject({
    score: 0.75,
    send: true,
  })
  expect(commands[1]).toMatchObject({
    type: 'evaluate',
    feature: 'auto-prompt-preview',
    state: { prompt: 'visible', response: 'a'.repeat(4000) },
  })
  await expect(previewPrompt(client, 'en', rule, 'task', () => false)).rejects.toThrow()
  session.turns[0]!.status = 'running'
  await expect(previewPrompt(client, 'en', rule, 'task', () => true)).rejects.toThrow()
  expect(commands.map((c) => c.type)).toEqual([
    'hydrateSession',
    'evaluate',
    'hydrateSession',
    'hydrateSession',
  ])
})
