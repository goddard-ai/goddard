import { expect, test } from 'bun:test'
import type { AgentSession, ProviderAgentPreset, WakuClient } from '@waku/client'
import { agentPresetForSession, agentPresetMenu } from './agent-presets'
import { newTask, prepareNewTask } from './new-task'
import { providerCatalog } from './model-settings'
import { startTaskRuntime } from './start-task-runtime'

const draft = newTask('project', 'deepSeek')
const roster: ProviderAgentPreset[] = [
  {
    id: 'standard',
    name: 'Host name',
    description: 'Host description',
    is_custom: false,
    is_default: false,
  },
  { id: 'cordis', name: 'Creator', is_custom: false, is_default: true },
  { id: 'user', name: 'My preset', description: 'my_tool', is_custom: true, is_default: false },
]
test('the owning catalog selects its default or first preset and preserves explicit choices', () => {
  expect(agentPresetForSession(draft, roster)).toBe('cordis')
  expect(agentPresetForSession(draft, roster.slice(0, 1))).toBe('standard')
  expect(agentPresetForSession(draft, [])).toBeNull()
  expect(agentPresetMenu('en', draft, roster)?.label).toBe('Creator mode')
  const stale = agentPresetMenu('en', { ...draft, agent_preset: 'removed' }, roster)
  expect(stale?.label).toBe('removed')
  expect(stale?.rows.some((row) => row.selected)).toBe(false)
})
test('only shipped presets are translated and custom tool names can wrap', () => {
  const menu = agentPresetMenu('en', { ...draft, agent_preset: 'user' }, roster)!
  expect(menu.label).toBe('My preset')
  expect(menu.rows[0]?.label).toBe('Standard mode')
  expect(menu.rows[0]?.description).not.toBe('Host description')
  expect(menu.rows[2]).toMatchObject({
    label: 'My preset · Custom',
    description: 'my_\u200btool',
    selected: true,
  })
  const translated = agentPresetMenu('ja', draft, roster)!
  expect(translated.rows[0]?.label).not.toBe(menu.rows[0]?.label)
  expect(translated.rows[2]?.name).toBe('My preset')
  const custom = { ...roster[0]!, is_custom: true, description: null }
  expect(agentPresetMenu('en', draft, [custom])?.rows[0]).toMatchObject({
    name: 'Host name',
    description: 'No description.',
  })
})
test('no preset chip for empty catalogs, other providers, started or busy tasks', () => {
  expect(agentPresetMenu('en', draft, [])).toBeUndefined()
  const started = prepareNewTask(draft, 'hello').task
  for (const task of [
    newTask('p'),
    { ...draft, detail_loaded: false },
    { ...draft, status: 'waiting' as const },
    { ...draft, messages: started.messages },
    { ...draft, turns: started.turns },
    { ...draft, provider_cursor: {} as AgentSession['provider_cursor'] },
  ]) {
    expect(agentPresetMenu('en', task, roster)).toBeUndefined()
  }
})
test('refresh and launch use the owning daemon override and explicit picks survive a roster change', async () => {
  const discovery: boolean[] = []
  const starts: (string | null)[] = []
  let current = roster
  const client = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return {
          type: 'settings',
          settings: { provider_binary_overrides: { deepSeek: '/harness' } },
        }
      if (command.type === 'probeProvider') {
        expect(command.binaryOverride).toBe('/harness')
        discovery.push(command.discoverModels)
        return {
          type: 'providerProbe',
          probe: {
            provider: 'deepSeek',
            installed: true,
            path: '/harness',
            models: [],
            agent_presets: command.discoverModels ? current : [],
          },
        }
      }
      starts.push(command.options.agentPreset)
      return { type: 'started' }
    },
  } as unknown as WakuClient
  expect((await providerCatalog(client, 'deepSeek')).agent_presets).toEqual(roster)
  await startTaskRuntime(client, draft, '/project')
  const prepared = prepareNewTask({ ...draft, agent_preset: 'user' }, 'hello')
  current = roster.slice(0, 1)
  expect((await providerCatalog(client, 'deepSeek')).agent_presets).toEqual(current)
  await startTaskRuntime(client, prepared.task, '/project')
  expect(starts).toEqual(['cordis', 'user'])
  expect(discovery).toEqual([true, true, true, false])
})
