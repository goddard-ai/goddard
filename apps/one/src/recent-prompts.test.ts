import { expect, test } from 'bun:test'
import { readRecentPrompts, recentPromptLabel, recordRecentPrompt } from './recent-prompts'

test('retains five recent prompts, skips consecutive duplicates, and scopes storage by owner', () => {
  const values = new Map<string, string>()
  const storage = { getItem: (key: string) => values.get(key), setItem: (key: string, value: string) => values.set(key, value) } as unknown as Storage
  for (let index = 0; index < 6; index++)
    recordRecentPrompt(storage, 'local', { text: String(index) })
  recordRecentPrompt(storage, 'local', { text: '5' })
  expect(readRecentPrompts(storage, 'local').map((item) => item.text)).toEqual(['5', '4', '3', '2', '1'])
  expect(readRecentPrompts(storage, 'other')).toEqual([])
  const attachments = [{ name: 'log.txt', path: '/log.txt', mention: 'log.txt', is_dir: false, is_image: false }]
  const rows = recordRecentPrompt(storage, 'local', {
    attachments,
    annotations: [{ id: 1, message_id: 'message', spans: [], comment: 'omit' }],
  })
  expect(rows[0]).toMatchObject({ attachments })
  expect(rows[0]?.annotations).toBeUndefined()
  expect(recentPromptLabel(rows[0]!)).toBe('log.txt')
  expect(recentPromptLabel({ text: '  first\n second ' })).toBe('first second')
})
