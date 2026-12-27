import { expect, test } from 'bun:test'
import type { Command, DaemonSettings, WakuClient } from '@waku/client'
import {
  inferenceDraft,
  inferenceValues,
  matchingInference,
  saveInference,
} from './inference-settings'
import { jevValues, testJev } from './jev-settings'

function fixture() {
  const settings = {
    keep_awake: true,
    eval: { provider: 'cloudflare' },
    inference: {
      typeSafe: { credentialConfigured: true },
      vercelGateway: { credentialConfigured: true, config: { team_id: 'old', extra: 'retain' } },
      cloudflare: { credentialConfigured: true },
    },
  } as unknown as DaemonSettings
  const values = inferenceValues(settings)
  const calls: Command[] = []
  const state = { fail: false }
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'testEvalConnection')
        return { type: 'evaluation', evaluation: { model: 'Jev', latencyMs: 20 } }
      if (state.fail) throw new Error('offline')
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const draft = inferenceDraft()
  function write() {
    const command = calls.find((item) => item.type === 'updateSettings')
    if (command?.type !== 'updateSettings') throw new Error('missing write')
    return command.settings
  }
  return { settings, values, calls, state, client, draft, write }
}

test('daemon status without empty config maps preserves stored credentials and checks account readiness', () => {
  const { settings, values } = fixture()
  expect(values.typeSafe.ready).toBe(true)
  expect(values.vercelGateway.ready).toBe(true)
  expect(values.cloudflare).toEqual({ ready: false, stored: true, config: '' })
  expect(values.openRouter.stored).toBe(false)
  expect(jevValues(settings).ready).toBe(false)
  settings.inference!.cloudflare!.config = { account_id: 'account' }
  expect(jevValues(settings).ready).toBe(true)
  expect(inferenceValues(settings).cloudflare.ready).toBe(true)
  expect(matchingInference('en', 'speech')).toEqual(['vercelGateway', 'openRouter'])
  expect(matchingInference('en', 'account id')).toEqual(['cloudflare'])
})

test('Apply submits one isolated document, preserves unrelated changes and clears only acknowledged edits', async () => {
  const { client, settings, values, draft, calls, write } = fixture()
  draft.edit('typeSafe', 'key', '  example-a ', values.typeSafe)
  draft.edit('vercelGateway', 'config', ' ', values.vercelGateway)
  draft.edit('cloudflare', 'config', ' test-account ', values.cloudflare)
  draft.edit('openRouter', 'key', 'example-b', values.openRouter)
  settings.keep_awake = false
  await saveInference(client, values, { draft }, () => true)
  expect(calls.map((row) => row.type)).toEqual(['getSettings', 'updateSettings'])
  const document = write()
  expect(document.keep_awake).toBe(false)
  expect(document.inference?.typeSafe?.apiKey).toBe('example-a')
  expect(document.inference?.openRouter?.apiKey).toBe('example-b')
  expect(document.inference?.vercelGateway?.apiKey).toBeNull()
  expect(document.inference?.vercelGateway?.config).toEqual({ extra: 'retain' })
  expect(document.inference?.cloudflare?.config).toEqual({ account_id: 'test-account' })
  expect(settings.inference?.vercelGateway?.config.team_id).toBe('old')
  expect(settings.inference?.typeSafe?.apiKey).toBeUndefined()
  expect(draft.dirty()).toBe(false)
  expect(draft.field('openRouter')).toBeUndefined()
})

test('blank inputs never delete a key, and explicit removal sends no pending edits', async () => {
  const { client, values, calls, draft, write } = fixture()
  draft.edit('typeSafe', 'key', '  ', values.typeSafe)
  await saveInference(client, values, { draft }, () => true)
  expect(calls).toHaveLength(0)
  draft.edit('cloudflare', 'key', 'pending', values.cloudflare)
  draft.edit('vercelGateway', 'config', 'pending-team', values.vercelGateway)
  await saveInference(client, values, { draft, remove: 'vercelGateway' }, () => true)
  expect(write().inference?.vercelGateway?.apiKey).toBe('')
  expect(write().inference?.vercelGateway?.config.team_id).toBe('old')
  expect(write().inference?.cloudflare?.apiKey).toBeUndefined()
  expect(draft.dirty()).toBe(true)
})

test('an explicit Jev test takes staged fields only from its selected backend and never saves', async () => {
  const { client, values, draft, calls } = fixture()
  draft.edit('cloudflare', 'key', 'pending-cloudflare', values.cloudflare)
  draft.edit('typeSafe', 'key', 'pending-typesafe', values.typeSafe)
  draft.edit('vercelGateway', 'key', 'pending-vercel', values.vercelGateway)
  draft.edit('vercelGateway', 'config', 'team', values.vercelGateway)
  expect(await testJev(client, 'vercelGateway', draft)).toEqual({ model: 'Jev', latency: 20 })
  expect(calls).toEqual([
    {
      type: 'testEvalConnection',
      settings: {
        provider: 'vercelGateway',
        vercelTeamId: 'team',
        vercelApiKey: 'pending-vercel',
        typesafeApiKey: null,
        cloudflareApiToken: null,
        cloudflareAccountId: null,
      },
    },
  ])
  expect(draft.dirty()).toBe(true)
  draft.clear()
  expect(draft.field('vercelGateway')).toBeUndefined()
})

test('a detached editor or changed provider cannot write, and a failed save keeps staged edits for retry', async () => {
  const { client, values, settings, calls, draft, state } = fixture()
  draft.edit('vercelGateway', 'key', 'staged', values.vercelGateway)
  await expect(saveInference(client, values, { draft }, () => false)).rejects.toThrow('changed')
  settings.inference!.vercelGateway!.config.team_id = 'other'
  await expect(saveInference(client, values, { draft }, () => true)).rejects.toThrow('changed')
  expect(calls.every((call) => call.type === 'getSettings')).toBe(true)
  settings.inference!.vercelGateway!.config.team_id = 'old'
  state.fail = true
  await expect(saveInference(client, values, { draft }, () => true)).rejects.toThrow('offline')
  expect(draft.dirty()).toBe(true)
  state.fail = false
  await saveInference(client, values, { draft }, () => true)
  expect(draft.dirty()).toBe(false)
})
