import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { bossOptions, bossRows, saveSearchDays, saveBossStyle } from './boss-settings'
import { daemonSwitch, sessionExperiments } from './daemon-settings'
import { settingsPageOrder } from './settings-search'

function fixture(enabled = true, days = 3) {
  const settings = {
    boss_experiment_enabled: enabled,
    counsel_experiment_enabled: true,
    employee_chat_search_days: days,
    keep_awake: true,
  }
  const calls: unknown[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      calls.push(command)
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'boss')
        return {
          type: 'boss',
          result: { type: 'state', state: { identity: { avatarStyle: 'diceBear' } } },
        }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  return { client, calls, settings }
}

test('Boss follows General and shares the experiment gate across search and browsing', () => {
  expect(settingsPageOrder.slice(0, 3)).toEqual(['general', 'boss', 'appearance'])
  expect(bossRows('en', 'avatar', false, true)).toEqual([])
  expect(bossRows('en', '', true, false).map((r) => r.id)).toEqual(['enabled'])
  expect(bossRows('en', 'archived chats', true, true).map((r) => r.id)).toEqual(['days'])
  expect(sessionExperiments('counsel', false)).toEqual([])
  expect(sessionExperiments('counsel', true)).toEqual(['counsel_experiment_enabled'])
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const rows = bossRows(locale, '', true, true)
    expect(rows.map((r) => r.id)).toEqual(['enabled', 'panel', 'groups', 'style', 'days'])
    expect(bossRows(locale, rows[1].label, true, true)).toContainEqual(rows[1])
  }
})

test('Boss options follow desktop ordering, including Off and Moods', () => {
  const options = bossOptions('en')
  expect(options.days.map((row) => row.label)).toEqual([
    '1 day',
    '3 days',
    '7 days',
    '14 days',
    '30 days',
    'Off',
  ])
  expect(options.style.map((row) => row.value)).toEqual([
    'gaze',
    'diceBear',
    'lineFace',
    'agentAvatars',
    'avvvatars',
    'mascots',
  ])
  expect(options.style[1].label).toContain('Moods')
})

test('Boss and Counsel switches preserve the other opt-in and search preference', async () => {
  for (const field of ['boss_experiment_enabled', 'counsel_experiment_enabled'] as const) {
    const { client, calls, settings } = fixture()
    await daemonSwitch(field, client, false)
    expect(calls[1]).toEqual({ type: 'updateSettings', settings: { ...settings, [field]: false } })
  }
})

test('Employee search changes only the requested field and refuses a stale or invalid edit', async () => {
  const { client, calls, settings } = fixture()
  await saveSearchDays(client, 3, { employeeSearchDays: 0 }, () => true)
  expect(calls[1]).toEqual({
    type: 'updateSettings',
    settings: { ...settings, employee_chat_search_days: 0 },
  })
  for (const [enabled, before, days, current] of [
    [false, 3, 7, true],
    [true, 14, 7, true],
    [true, 3, 2, true],
    [true, 3, 7, false],
  ] as const) {
    const owner = fixture(enabled)
    await expect(
      saveSearchDays(owner.client, before, { employeeSearchDays: days }, () => current),
    ).rejects.toThrow()
    expect(owner.calls).toEqual([{ type: 'getSettings' }])
  }
})

test('Avatar style is global to the selected daemon and requires its confirmation', async () => {
  const { client, calls } = fixture()
  await saveBossStyle(client, 'diceBear')
  expect(calls).toEqual([
    {
      type: 'boss',
      operation: { type: 'setAvatarStyle', sessionId: null, avatarStyle: 'diceBear' },
    },
  ])
  await expect(saveBossStyle(client, 'gaze')).rejects.toThrow()
  await expect(saveBossStyle(client, 'unknown')).rejects.toThrow()
  expect(calls).toHaveLength(2)
})
