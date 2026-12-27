import { expect, test } from 'bun:test'
import { reasoningPreview } from './reasoning-preview'

const paragraphs = Array.from({ length: 52 }, (_, i) => 'Step ' + i)

test('only the last 48 top-level blocks remain while reasoning grows', () => {
  const source = paragraphs.join('\n\n')
  const tail = reasoningPreview(source)
  expect(tail.source).toBe(paragraphs.slice(4).join('\n\n'))
  const extended = reasoningPreview(source + ' later', tail)
  expect(extended.source).toBe(tail.source + ' later')
  const next = reasoningPreview(extended.window + '\n\nNext', extended)
  expect(next.source).toBe(paragraphs.slice(5).join('\n\n') + ' later\n\nNext')
  expect(reasoningPreview('New content', next).source).toBe('New content')
})

test('keeps complete lists, tables, quotes, and code as top-level units', () => {
  const list = paragraphs.map((text) => '- ' + text).join('\n')
  expect(reasoningPreview(list).source).toBe(list)
  const blocks = [
    list,
    'a | b\n--- | ---\nx | y',
    '> A\n>\n> B',
    '```ts\n' + paragraphs.join('\n\n') + '\n```',
  ]
  const source = [...paragraphs, ...blocks].join('\n\n')
  expect(reasoningPreview(source).source).toBe([...paragraphs.slice(8), ...blocks].join('\n\n'))
})

test('preserves references to trimmed definitions and avoids duplicating retained definitions', () => {
  const def = '[doc]: https://example.invalid'
  const late = '[other]: https://example.invalid/other'
  const source = [def, ...paragraphs, late, '[See][doc]'].join('\n\n')
  expect(reasoningPreview(source).source).toBe(
    [def, ...paragraphs.slice(5), late, '[See][doc]'].join('\n\n'),
  )
})

test('preserves indentation at a clipped code boundary', () => {
  const blocks = ['    code', ...paragraphs.slice(0, 47)]
  const source = ['discard', ...blocks].join('\n\n')
  expect(reasoningPreview(source).source).toBe(blocks.join('\n\n'))
})

test('keeps line endings and wrapped prose inside one block', () => {
  const blocks = paragraphs.map((line) => line + '\r\ncontinued')
  expect(reasoningPreview(blocks.join('\r\n\r\n')).source).toBe(blocks.slice(4).join('\r\n\r\n'))
})

test('retains scoped references and footnotes outside the live block limit', () => {
  const source = [
    '> [guide]: https://example.invalid',
    '[^1]: A note',
    ...paragraphs,
    '[Guide][guide][^1]',
  ].join('\n\n')
  const tail = reasoningPreview(source).source
  expect(tail).toContain('[guide]: https://example.invalid')
  expect(tail).toContain('[^1]: A note')
  expect(tail).not.toContain('Step 4\n')
  expect(tail).toContain('Step 5\n')
})
