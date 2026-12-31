import { expect, test } from 'bun:test'
import { newTask, prepareNewTask } from './new-task'
import type { AgentSession, Command, WakuClient } from '@waku/client'
import { remoteComposerActions } from './remote-composer'
import { renameDraft, renameTitle, requestAgentRename } from './rename-submission'

test('only a standalone rename invocation with a title runs locally', () => {
  expect(renameTitle('  /rename\t New  name\ncontinued ')).toBe('New  name\ncontinued')
  for (const text of ['/rename', '/rename  ', '/renamed x', 'use /rename x', '/Rename x'])
    expect(renameTitle(text)).toBeNull()
})

test('human titles survive first-turn preparation and revoke even same-title grants', () => {
  const original = { ...newTask('p'), agent_rename_allowed: true, updated_at: 1 }
  const unchanged = renameDraft(original, original.title)
  expect(unchanged.agent_rename_allowed).toBe(false)
  expect(unchanged.updated_at).toBe(1)
  const draft = renameDraft(original, 'Check builds')
  expect(draft.messages).toHaveLength(0)
  expect(prepareNewTask(draft, 'start').task.title).toBe('Check builds')
  expect(original.agent_rename_allowed).toBe(true)
})

test('only bare rename requests a grant and keeps the provider instructions out of the bubble', async () => {
  const draft = newTask('p')
  for (const text of ['/rename title', '/renamed', 'mention /rename', '/Rename'])
    expect(requestAgentRename(draft, text, [])).toBeUndefined()
  expect(requestAgentRename({ ...draft, side_chat_of: 'parent' }, '/rename', [])).toBeUndefined()
  expect(requestAgentRename({ ...draft, boss_managed: true }, '/rename', [])).toBeUndefined()
  const command = requestAgentRename(draft, ' /rename  ', [])!
  const source = await Bun.file(new URL('../../../src/app/composer.rs', import.meta.url)).text()
  expect(command.providerBody).toStartWith('You have permission to rename this task.')
  expect(source).toContain(JSON.stringify(command.providerBody))
  const prepared = prepareNewTask(draft, '/rename', [], command)
  expect(prepared.task.agent_rename_allowed).toBe(true)
  expect(prepared.task.messages[0]).toMatchObject({
    content: command.providerBody,
    display_content: '/rename',
  })
  expect(prepareNewTask(draft, '/rename').task.agent_rename_allowed).toBeFalsy()
})

test('remote rename requires daemon acknowledgement and rechecks permission before delivery', async () => {
  const task = { ...newTask('p'), metadata_revision: 5 }
  const presentation = requestAgentRename(task, '/rename', [])!
  let live: AgentSession = task
  let outcome: 'stale' | 'revoked' | 'saved' = 'stale'
  const sent: Command[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      if (command.type === 'hydrateSession') return { type: 'session', session: live }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'p', path: '/repo' }] }
      if (command.type === 'saveTaskState') {
        expect(command.sessions).toMatchObject([
          {
            id: task.id,
            detail_loaded: false,
            metadata_revision: 5,
            agent_rename_allowed: true,
            turns: [],
            messages: [],
          },
        ])
        const saved = { ...task, agent_rename_allowed: outcome !== 'stale' }
        if (outcome === 'saved') live = saved
        return { type: 'taskStateSaved', sessions: [saved] }
      }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'promptWithConfiguration') sent.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
  )
  const submit = () => actions.send(task, '/rename', [], false, presentation)
  await expect(submit()).rejects.toThrow('did not confirm')
  outcome = 'revoked'
  await expect(submit()).rejects.toThrow('permission changed')
  expect(sent).toEqual([])
  outcome = 'saved'
  await submit()
  expect(sent).toMatchObject([
    { prompt: presentation.providerBody, presentation: { displayContent: '/rename' } },
  ])
})
