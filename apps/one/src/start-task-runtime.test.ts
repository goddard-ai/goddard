import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { startTaskRuntime } from './start-task-runtime'

test('guarded startup sends a distinct command and never falls back to replacing a runtime', async () => {
  const commands: string[] = []
  const task = newTask('project')
  const client = {
    async request(command: any) {
      commands.push(command.type)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { provider_binary_overrides: {} } }
      if (command.type === 'probeProvider')
        return {
          type: 'providerProbe',
          probe: { installed: true, path: '/provider' },
        }
      if (command.type === 'startIfAbsent')
        throw new Error('unsupported or occupied')
      throw new Error('unprotected start was attempted')
    },
  } as unknown as WakuClient
  await expect(
    startTaskRuntime(client, task, '/project', undefined, 'ifAbsent'),
  ).rejects.toThrow('unsupported or occupied')
  expect(commands).toEqual(['getSettings', 'probeProvider', 'startIfAbsent'])
})

test('guarded startup keeps the provider resume cursor and returns its requested runtime', async () => {
  const task = {
    ...newTask('project'),
    provider_cursor: { kind: 'codex', thread_id: 'thread' },
  } as any
  let start: any
  let requestRuntime: string | undefined
  const client = {
    async request(command: any, _taskId?: string, runtimeId?: string) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { provider_binary_overrides: {} } }
      if (command.type === 'probeProvider')
        return {
          type: 'providerProbe',
          probe: { installed: true, path: '/provider' },
        }
      start = command
      requestRuntime = runtimeId
      return { type: 'started' }
    },
  } as unknown as WakuClient
  const runtimeId = await startTaskRuntime(
    client,
    task,
    '/project',
    undefined,
    'ifAbsent',
  )
  expect(start.type).toBe('startIfAbsent')
  expect(start.options.providerCursor).toEqual(task.provider_cursor)
  expect(runtimeId).toBe(requestRuntime!)
})

test('provider starts honor both host opt-ins and recheck revocation after the probe', async () => {
  const enabled = { computer_use_enabled: true, computer_use_experiment_enabled: true }
  for (const mode of ['replace', 'ifAbsent'] as const) {
    for (const [initial, latest, expected] of [
      [{}, enabled, false],
      [{ ...enabled, computer_use_enabled: false }, enabled, false],
      [{ ...enabled, computer_use_experiment_enabled: false }, enabled, false],
      [enabled, { ...enabled, computer_use_experiment_enabled: false }, false],
      [enabled, { ...enabled, computer_use_enabled: false }, false],
      [enabled, enabled, true],
    ] as const) {
      let probed = false
      let requested: boolean | undefined
      const client = {
        async request(command: any) {
          if (command.type === 'getSettings')
            return { type: 'settings', settings: probed ? latest : initial }
          if (command.type === 'probeProvider') {
            probed = true
            return { type: 'providerProbe', probe: { installed: true, path: '/provider' } }
          }
          expect(command.type).toBe(mode === 'replace' ? 'start' : 'startIfAbsent')
          requested = command.options.computerUseEnabled
          return { type: 'started' }
        },
      } as unknown as WakuClient
      await startTaskRuntime(client, newTask('project'), '/checkout', undefined, mode)
      expect(requested).toBe(expected)
    }
  }
})
