import { expect, test } from 'bun:test'
import type { DaemonSettings, WakuClient } from '@waku/client'
import {
  computerResults,
  computerValues,
  editComputerSettings,
  matchingComputerRows,
  probeComputerPermissions,
} from './computer-settings'
import { daemonSwitch } from './daemon-settings'

const editor = { bundleId: 'example.editor', appName: 'Editor', verified: true }
const legacy = { bundleId: 'example.legacy', appName: 'Legacy', verified: false }
const other = { bundleId: 'example.other', appName: 'Editor', verified: true }

function fixture() {
  let settings = {
    computer_use_allowed_apps: [legacy, editor, other],
    computer_use_enabled: true,
    computer_use_experiment_enabled: true,
    keep_awake: true,
  } as DaemonSettings
  const commands: string[] = []
  const client = {
    async request(command: any) {
      commands.push(command.type)
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'updateSettings') {
        settings = command.settings
        return { type: 'ack' }
      }
      throw new Error('Unexpected request')
    },
  } as unknown as WakuClient
  return { client, commands, settings: () => settings }
}

test('disabling the experiment also disables access and revealing it never enables access', async () => {
  const f = fixture()
  await daemonSwitch('computer_use_experiment_enabled', f.client, false)
  expect(f.settings()).toMatchObject({
    computer_use_enabled: false,
    computer_use_experiment_enabled: false,
  })
  await expect(editComputerSettings(f.client, { enabled: true }, () => true)).rejects.toThrow()
  f.settings().computer_use_enabled = true
  await daemonSwitch('computer_use_experiment_enabled', f.client, true)
  expect(f.settings().computer_use_enabled).toBe(false)
  await editComputerSettings(f.client, { enabled: true }, () => true)
  expect(computerValues(f.settings())).toEqual({ enabled: true, apps: [editor, other] })
  expect(f.settings().computer_use_allowed_apps).toEqual([legacy, editor, other])
  expect(f.commands).not.toContain('probeComputerPermissions')
})

test('revocation rechecks the verified bundle and preserves unrelated settings and same-name apps', async () => {
  const f = fixture()
  for (const revoke of [legacy, { ...editor, appName: 'Outdated' }]) {
    await expect(editComputerSettings(f.client, { revoke }, () => true)).rejects.toThrow(
      'grant changed',
    )
  }
  await expect(editComputerSettings(f.client, { revoke: editor }, () => false)).rejects.toThrow()
  expect(f.commands).not.toContain('updateSettings')
  await editComputerSettings(f.client, { revoke: editor }, () => true)
  expect(f.settings().computer_use_allowed_apps).toEqual([legacy, other])
  expect(f.settings().keep_awake).toBe(true)
  expect(f.settings().computer_use_enabled).toBe(true)
})

test('search hides macOS-only controls on an external daemon', () => {
  expect(matchingComputerRows('computer recording', true)).toEqual({
    enabled: false,
    apps: false,
    access: false,
    screenRecording: true,
    accessibility: false,
  })
  expect(Object.values(matchingComputerRows('accessibility', false)).some(Boolean)).toBe(false)
  expect(matchingComputerRows('always allowed', false).apps).toBe(true)
  expect(matchingComputerRows('codex', true).enabled).toBe(true)
})

test('permission rechecks are passive and only explicit actions request access', async () => {
  const commands: unknown[] = []
  const client = {
    async request(command: unknown) {
      commands.push(command)
      return {
        type: 'computerPermissions',
        permissions: { screenRecording: true, accessibility: false },
      }
    },
  } as unknown as WakuClient
  expect(await probeComputerPermissions(client, false)).toEqual({
    screenRecording: true,
    accessibility: false,
  })
  await probeComputerPermissions(client, true)
  expect(commands).toEqual([
    { type: 'probeComputerPermissions', prompt: false },
    { type: 'probeComputerPermissions', prompt: true },
  ])
})

test('Computer Use search ranks direct hits ahead of controls matching only the page name', () => {
  const results = computerResults('Computer Use', true)
  expect(results.map((group) => group.source)).toEqual(['setting', 'page'])
  const names = results.map(({ rows }) =>
    Object.keys(rows).filter((key) => rows[key as keyof typeof rows]),
  )
  expect(names).toEqual([
    ['enabled', 'access'],
    ['screenRecording', 'accessibility', 'apps'],
  ])
  expect(computerResults('computer recording', true)).toEqual([
    { source: 'setting', rows: matchingComputerRows('recording', true) },
  ])
  expect(computerResults('computer nonexistent', true)).toEqual([])
})

test('Computer Use search omits empty headings and unavailable permissions', () => {
  expect(computerResults('', true)).toEqual([
    { source: 'setting', rows: matchingComputerRows('', true) },
  ])
  expect(computerResults('computer recording', false)).toEqual([])
  const remote = computerResults('computer', false)
  expect(remote.map(({ rows }) => [rows.enabled, rows.apps])).toEqual([
    [true, false],
    [false, true],
  ])
  for (const { rows } of remote) {
    expect(rows.access || rows.accessibility || rows.screenRecording).toBe(false)
  }
})
