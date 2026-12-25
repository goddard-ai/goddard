import { expect, test } from 'bun:test'
import { transcriptCodeBlocks } from './transcript-code-blocks'

test('keeps complete top-level fences and their source in document order', () => {
  const source = 'Before\n\n~~~bash\necho "$HOME"\n~~~\n\nAfter'
  const parts = transcriptCodeBlocks(source)
  expect(parts.map((part) => part.source).join('')).toBe(source)
  expect(parts[1]?.code).toEqual({ language: 'bash', text: 'echo "$HOME"' })
})

test('does not split an unfinished fence, nested fence, or reference document', () => {
  for (const source of [
    '```bash\necho still streaming',
    '> ```bash\n> echo nested\n> ```',
    '[label][x]\n\n```bash\ntrue\n```\n\n[x]: https://example.invalid',
  ]) expect(transcriptCodeBlocks(source)).toEqual([{ offset: 0, source }])
})
