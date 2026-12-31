import { sendPrompt } from './send-prompt'
import { expect, test } from 'bun:test'
import { taskEnvironment, sameSessionRuntimeOptions, type WakuClient } from '@waku/client'
import { accessOptions } from './access-mode'
import {
  draftEnvironment,
  environmentOptions,
  importEnvironment,
  lastEnvironment,
  resolveDraftEnvironment,
} from './execution-environment'
import { newTask, prepareNewTask } from './new-task'
import { effortKeys, openChoices, stepAccess, stepChoice } from './workspace-keyboard'

const enabled = { sandbox_experiment_enabled: true }
const task = newTask('project')
test('legacy sandbox is never treated as a local execution target', () => {
  const legacy = { ...task, environment: 'local' as const, sandboxed: true }
  expect(taskEnvironment(legacy)).toBe('sandbox')
  expect(sameSessionRuntimeOptions(task, legacy)).toBe(false)
  expect(sameSessionRuntimeOptions({ ...task, environment: 'sandbox' }, legacy)).toBe(true)
  expect(taskEnvironment({ ...legacy, environment: 'cloud' })).toBe('cloud')
  importEnvironment('import-test', { last_environment: 'local', last_sandboxed: true })
  expect(lastEnvironment('import-test')).toBe('sandbox')
  expect(lastEnvironment('another-host')).toBe('local')
})
test('the experiment gates defaults, VM default wins and a per-task selection wins over it', () => {
  const settings = { ...enabled, sandbox_default_enabled: true }
  expect(draftEnvironment(task, { sandbox_default_enabled: true }, 'cloud')).toBe('local')
  expect(draftEnvironment(task, enabled, 'cloud')).toBe('cloud')
  expect(draftEnvironment(newTask('project', 'openCode'), enabled, 'cloud')).toBe('local')
  expect(draftEnvironment(task, settings, 'cloud')).toBe('sandbox')
  expect(draftEnvironment({ ...task, environment: 'local' }, settings, 'cloud')).toBe('local')
})
test('only supported providers offer Cloud and started tasks report a read-only environment', () => {
  expect(environmentOptions('en', task, true, {}, 'local')).toEqual([])
  const rows = environmentOptions('en', task, true, enabled, 'cloud')
  expect(rows.map((row) => row.value)).toEqual(['local', 'sandbox', 'cloud'])
  expect(rows[2]).toMatchObject({ label: 'Codex Cloud', selected: true, disabled: false })
  const unsupported = environmentOptions(
    'en',
    newTask('project', 'openCode'),
    true,
    enabled,
    'sandbox',
  )
  expect(unsupported).toHaveLength(2)
  expect(unsupported[1]?.description).toContain('OpenCode')
  const existing = environmentOptions('en', { ...task, sandboxed: true }, false, enabled, 'cloud')
  expect(existing.every((row) => row.disabled)).toBe(true)
  expect(existing[1]?.selected).toBe(true)
})
test('Shift-Command-period opens the combined list, Command-period only steps modes', () => {
  const shortcut = effortKeys(undefined, 'access', true)
  const event = {
    key: '>',
    code: 'Period',
    metaKey: true,
    altKey: false,
    shiftKey: true,
    ctrlKey: false,
  } as KeyboardEvent
  expect(shortcut.match(event)).toBe('environment')
  expect(effortKeys(undefined, 'access').match(event)).toBeNull()
  const cursor = openChoices(
    [
      ...accessOptions('en', 'fullAccess'),
      ...environmentOptions('en', task, true, enabled, 'sandbox'),
    ],
    false,
  )
  expect(cursor.index).toBe(3)
  expect(stepAccess(cursor).index).toBe(0)
  expect(stepChoice(cursor, 1).index).toBe(4)
})
test('first turn retains the resolved environment and a revoked experiment cannot redirect it locally', async () => {
  const settings = { ...enabled, sandbox_default_enabled: true }
  const client = { request: async () => ({ type: 'settings', settings }) } as unknown as WakuClient
  const resolved = await resolveDraftEnvironment(client, task, null)
  expect(prepareNewTask(resolved, 'hello').task.environment).toBe('sandbox')
  await expect(
    resolveDraftEnvironment(client, { ...task, provider: 'openCode', environment: 'cloud' }, null),
  ).rejects.toThrow('cloud')
  settings.sandbox_experiment_enabled = false
  await expect(resolveDraftEnvironment(client, resolved, null)).rejects.toThrow('experiment')
})

test('a daemon that loses a sandbox choice cannot start the prompt on the host', async () => {
  const calls: string[] = []
  const client = {
    request: async ({ type }: { type: string }) => {
      calls.push(type)
      return { type: 'session', session: { ...task, environment: 'local' } }
    },
  } as unknown as WakuClient
  await expect(
    sendPrompt(client, { ...task, environment: 'sandbox' }, 'hello', async () => {}),
  ).rejects.toThrow('settings changed')
  expect(calls).toEqual(['hydrateSession'])
})

test('combined access and environment picker keeps a saved chord across both strokes', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'workspace.toggle_environment',
          operation: 'replace',
          sequence: [['cmd', 'y'], ['e']],
        },
      ],
    }),
  ).buffer
  const keys = effortKeys(bytes, 'access', true)
  const start = {
    key: 'y',
    metaKey: true,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
  } as KeyboardEvent
  expect(keys.match(start)).toBe('prefix')
  expect(keys.match({ ...start, key: 'e', metaKey: false } as KeyboardEvent)).toBe('environment')
})
