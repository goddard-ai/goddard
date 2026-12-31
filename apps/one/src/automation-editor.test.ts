import { expect, test } from 'bun:test'
import type { Automation, AutomationSchedule } from '@waku/client'
import { automationDraft, automationModelChoices, triggerLabel, validateAutomation } from './automation-editor'
import { automationInput } from './automations'

function existing(schedule: AutomationSchedule | null): Automation {
  return {
    id: 'record', name: 'Report', prompt: 'Write a report', provider: 'codex', model: 'specific',
    projectPath: '/repo', workspace: 'existing', baseBranch: null, sessionId: 'task', schedule,
    webhookSecret: schedule ? null : 'fixture', timezone: 'UTC', enabled: false,
    precheck: { command: 'check', timeoutSeconds: 15 }, missedRunGraceMinutes: 0, reuseSession: true,
    lastSessionId: 'task', nextRunAt: null, lastRunAt: null, lastRunStatus: null, lastRefusalKey: null,
    createdAt: 1, updatedAt: 2,
  }
}

test('each desktop schedule preset reopens and saves without replacing daemon fields', () => {
  const cases: [AutomationSchedule | null, string][] = [
    [{ kind: 'hourly', minute: 7 }, ':07'],
    [{ kind: 'daily', hour: 0, minute: 0 }, '00:00'],
    [{ kind: 'weekdays', hour: 23, minute: 59 }, '23:59'],
    [{ kind: 'weekly', dayOfWeek: 0, hour: 8, minute: 1 }, '08:01'],
    [{ kind: 'cron', expression: '0 9 * * 1-5' }, ''],
    [null, ''],
  ]
  for (const [schedule, time] of cases) {
    const saved = existing(schedule)
    const draft = automationDraft('claude', '/elsewhere', saved)
    expect(draft.time).toBe(time)
    expect(draft.preset).toBe(schedule?.kind ?? 'webhook')
    expect(validateAutomation(draft, saved.id, 'en')).toEqual({ input: automationInput(saved) })
    expect(JSON.stringify(draft)).not.toContain('fixture')
  }
})

test('validation follows desktop field order and keeps invalid clock and target errors local', () => {
  const draft = automationDraft('codex', null)
  const validate = () => validateAutomation(draft, null, 'ja')
  expect(validate()).toEqual({ error: '名前は必須です。' })
  draft.name = '  Name '
  expect(validate()).toEqual({ error: 'プロンプトは必須です。' })
  draft.prompt = '  Prompt  '
  for (const time of ['', ':60', '24:00', '12:34:56', '-1:45', '10:3.5', '12:', '1e1:00']) {
    draft.time = time
    expect(validate()).toEqual({ error: '時刻は HH:MM（毎時は :MM）または cron 式で入力してください。' })
  }
  draft.time = ' 8 : 5 '
  expect(validate()).toEqual({ error: 'プロジェクトを選択してください。' })
  draft.projectPath = '/repo'
  draft.workspace = 'existing'
  expect(validate()).toEqual({ error: '実行するタスクを選択してください。' })
  draft.sessionId = 'task'
  expect(validate()).toMatchObject({ input: {
    id: null, name: 'Name', prompt: 'Prompt', provider: 'codex', sessionId: 'task',
    schedule: { kind: 'daily', hour: 8, minute: 5 }, webhook: false,
  } })
})

test('hourly, cron and advanced options use desktop normalization and defaults', () => {
  const draft = automationDraft('codex', '/repo')
  draft.name = 'Test'
  draft.prompt = 'Run'
  draft.preset = 'hourly'
  draft.time = '12:04'
  draft.precheck = '  ready '
  draft.timeout = '7s'
  draft.graceMinutes = '4294967296'
  expect(validateAutomation(draft, null, 'en')).toMatchObject({ input: {
    schedule: { kind: 'hourly', minute: 4 }, precheck: { command: 'ready', timeoutSeconds: 60 },
    missedRunGraceMinutes: null,
  } })
  draft.preset = 'cron'
  expect(validateAutomation(draft, null, 'en')).toHaveProperty('error')
  draft.cron = ' 0 9 * * 1-5 '
  expect(validateAutomation(draft, null, 'en')).toMatchObject({ input: {
    schedule: { kind: 'cron', expression: '0 9 * * 1-5' },
  } })
})

test('schedule labels use Sunday-based days and only scheduled triggers show a zone', () => {
  expect(triggerLabel(existing({ kind: 'weekly', dayOfWeek: 5, hour: 9, minute: 7 }), 'ja'))
    .toBe('毎週金曜日 09:07 · UTC')
  expect(triggerLabel(existing({ kind: 'daily', hour: 8, minute: 1 }), 'zh-CN')).toBe('每天 08:01 · UTC')
  expect(triggerLabel(existing(null), 'en')).toBe('Webhook')
  expect(triggerLabel({ ...existing(null), webhookSecret: null }, 'en')).toBe('No schedule')
})

test('automation model choices keep matching IDs distinct across providers and collapse effort variants', () => {
  const model = { id: 'same', name: 'Shared' }
  const models = new Map([['codex', [model, model]], ['claude', [model]]] as const)
  const options = automationModelChoices(models, 'codex', 'shared', 'en')
  expect(options.map(row => row.target)).toEqual([
    { provider: 'codex', model: 'same' },
    { provider: 'claude', model: 'same' },
  ])
  expect(automationModelChoices(models, 'codex', 'CLAUDE same', 'en')).toEqual([options[1]!])
  expect(automationModelChoices(new Map(), 'codex', '', 'en')[0]?.target)
    .toEqual({ provider: 'codex', model: '' })
})
