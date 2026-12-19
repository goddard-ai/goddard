import { expect, test } from 'bun:test'
import { newTask, prepareNewTask } from './new-task'
import { renameDraft, renameTitle } from './rename-submission'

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
