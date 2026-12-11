import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { loadTaskDrafts, saveTaskDraft } from './composer-drafts'

test('honors the daemon draft setting and preserves complete keyed drafts', async () => {
  const commands: any[] = []
  let enabled = false
  const draft = {
    text: 'draft',
    attachments: [{ path: '/file', mention: 'file', name: 'file', is_dir: false, is_image: false }],
    annotations: [],
  }
  const client = {
    request: async (command: any) => {
      commands.push(command)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: { task: draft } } }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  expect(await loadTaskDrafts(client)).toEqual({ enabled: false })
  expect(commands.map((command) => command.type)).toEqual(['getSettings'])
  enabled = true
  const loaded = await loadTaskDrafts(client)
  expect(loaded.enabled && loaded.drafts.get('task')).toEqual(draft)
  await saveTaskDraft(client, { id: 'task', incognito: false }, { ...draft, text: 'updated' })
  expect(commands.at(-1)).toEqual({
    type: 'applyComposerDraftChanges',
    changes: [
      {
        target: { type: 'session', sessionId: 'task' },
        draft: { ...draft, text: 'updated' },
      },
    ],
  })
  await expect(saveTaskDraft(client, { id: 'private', incognito: true }, draft)).rejects.toThrow(
    'Incognito',
  )
  await saveTaskDraft(
    client,
    { id: 'task', incognito: false },
    { text: '', attachments: [], annotations: [] },
  )
  expect(commands.at(-1).changes[0].draft).toBeNull()
})
