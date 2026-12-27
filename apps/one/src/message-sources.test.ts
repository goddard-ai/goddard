import { expect, test } from 'bun:test'
import type { AutoPromptRule, BossState, DaemonSettings, WakuClient } from '@waku/client'
import { autoPromptForContent, createMessageSources, senderIdentities } from './message-sources'

const rule: AutoPromptRule = {
  id: 'review',
  name: 'Review\nchanges',
  prompt: 'Check the diff.',
  questions: [],
  enabled: true,
}
const content = '[Auto prompt: Review changes]\n\nCheck the diff.'
const settings = {
  auto_prompts: [rule],
  boss_experiment_enabled: true,
  keep_awake: true,
} as DaemonSettings
const roster = {
  sessionId: 'boss',
  identity: { name: 'Ada' },
  planning: [{ sessionId: 'plan' }],
  employees: [{ sessionId: 'active', identity: { name: 'Ida' } }],
  retiredEmployees: [
    { sessionId: 'active', identity: { name: 'Old' } },
    { sessionId: 'prior', identity: { name: 'Lou' } },
  ],
} as unknown as BossState

test('only an exact, unique enabled rule matches the visible prompt', () => {
  expect(autoPromptForContent(content, [rule])).toBe(rule)
  expect(autoPromptForContent(content, [rule, { ...rule, id: 'other' }])).toBeUndefined()
  expect(autoPromptForContent(content, [{ ...rule, enabled: false }])).toBeUndefined()
  expect(autoPromptForContent(content + ' ', [rule])).toBeUndefined()
  expect(autoPromptForContent('quote ' + content, [rule])).toBeUndefined()
})

test('active identities take precedence over retired employees, preserving planning and historical names', () => {
  const names = senderIdentities(roster)
  expect(names.get('boss')?.name).toBe('Ada')
  expect(names.get('plan')?.name).toBe('Ada')
  expect(names.get('active')?.name).toBe('Ida')
  expect(names.get('prior')?.name).toBe('Lou')
  expect(names.has('other')).toBe(false)
})

function fixture() {
  let receive!: (value: DaemonSettings) => void
  let status!: (value: string) => void
  let refresh!: () => void
  const writes: DaemonSettings[] = []
  let current = settings
  let reads = 0,
    views = 0
  let acknowledge = true
  const client = {
    connected: true,
    subscribeConnectionState(callback: typeof status) {
      status = callback
      status('connected')
      return () => {}
    },
    subscribeSettings(callback: typeof receive) {
      receive = callback
      return () => {}
    },
    subscribeTaskState(callback: typeof refresh) {
      refresh = callback
      return () => {}
    },
    async request(command: { type: string; settings: DaemonSettings }) {
      if (command.type === 'getSettings') {
        reads++
        return { type: 'settings', settings: current }
      }
      if (command.type === 'boss') {
        views++
        return { type: 'boss', result: { type: 'state', state: roster } }
      }
      if (command.type !== 'updateSettings') throw new Error(command.type)
      writes.push(command.settings)
      return { type: acknowledge ? 'ack' : 'error' }
    },
  } as unknown as WakuClient
  const sources = createMessageSources(client)
  return {
    sources,
    writes,
    counts: () => [reads, views],
    set: (value: DaemonSettings) => (current = value),
    fail: () => (acknowledge = false),
    broadcast: (value: DaemonSettings) => receive(value),
    disconnect: () => status('disconnected'),
    refresh: () => refresh(),
  }
}

test('mounted messages share a settings read, only named sources need a roster and release clears it', async () => {
  const f = fixture()
  const release = f.sources.observe(false)!
  await Promise.resolve()
  expect(f.counts()).toEqual([1, 0])
  const first = f.sources.observe(true)!
  const second = f.sources.observe(true)!
  f.refresh()
  f.refresh()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(f.counts()).toEqual([1, 1])
  expect(f.sources.state.identities.get('prior')?.name).toBe('Lou')
  first()
  expect(f.sources.state.identities.size).toBe(4)
  second()
  expect(f.sources.state.identities.size).toBe(0)
  release()
  expect(f.sources.state.rules).toHaveLength(0)
})

test('disable reads current settings, preserves concurrent unrelated fields, and ignores double clicks', async () => {
  const f = fixture()
  const release = f.sources.observe(false)!
  await Promise.resolve()
  f.set({ ...settings, keep_awake: false })
  await Promise.all([f.sources.disable(rule.id, content), f.sources.disable(rule.id, content)])
  expect(f.writes).toEqual([
    { ...settings, keep_awake: false, auto_prompts: [{ ...rule, enabled: false }] },
  ])
  expect(f.sources.state.rules).toHaveLength(0)
  release()
})

test('a replaced rule, newer broadcast, retired connection or unmounted transcript cannot write', async () => {
  for (const change of ['replace', 'broadcast', 'disconnect', 'release']) {
    const f = fixture()
    const release = f.sources.observe(false)!
    await Promise.resolve()
    if (change === 'replace') f.set({ ...settings, auto_prompts: [{ ...rule, id: 'other' }] })
    const attempt = f.sources.disable(rule.id, content)
    if (change === 'broadcast') f.broadcast({ ...settings, auto_prompts: [] })
    if (change === 'disconnect') f.disconnect()
    if (change === 'release') release()
    await attempt
    expect(f.writes).toEqual([])
    if (change !== 'release') release()
  }
})

test('missing acknowledgement keeps the rule visible for retry', async () => {
  const f = fixture()
  const release = f.sources.observe(false)!
  await Promise.resolve()
  f.fail()
  await f.sources.disable(rule.id, content)
  expect(f.sources.state.failed).toBe(rule.id)
  expect([...f.sources.state.rules]).toEqual([rule])
  release()
})
