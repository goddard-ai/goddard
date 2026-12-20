import { expect, test } from 'bun:test'
import {
  fileMentionTrigger,
  insertFileMention,
  rankFileMentions,
} from './composer-file-picker-data'

test('file mentions start at token boundaries and preserve text after the caret', () => {
  expect(fileMentionTrigger('mail user@host', 14)).toBeNull()
  expect(fileMentionTrigger('see @src done', 13)).toBeNull()
  expect(fileMentionTrigger('/command @src', 13)).toBeNull()
  expect(fileMentionTrigger('words /command @src', 19)?.query).toBe('src')
  const text = '🌱 see @src/end'
  const trigger = fileMentionTrigger(text, '🌱 see @src'.length)!
  expect(trigger.query).toBe('src')
  expect(insertFileMention(text, trigger, 'src/app.ts')).toEqual({
    text: '🌱 see @src/app.ts /end',
    cursor: '🌱 see @src/app.ts '.length,
  })
})

test('file ranking includes directories, is bounded and stops when the owner changes', async () => {
  const entries = [
    { path: 'src/', is_dir: true },
    { path: 'src/app.ts', is_dir: false },
  ]
  expect(await rankFileMentions(entries, 'src', () => true)).toEqual(entries)
  expect(await rankFileMentions(entries, 'src', () => false)).toBeNull()
  const many = Array.from({ length: 80 }, (_, index) => ({ path: `file-${index}`, is_dir: false }))
  expect((await rankFileMentions(many, '', () => true))?.length).toBe(64)
})
