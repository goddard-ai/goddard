import { expect, test } from 'bun:test'
import { fromMarkdown } from 'mdast-util-from-markdown'
import { transcriptCodeBlocks } from './transcript-code-blocks'

test('keeps complete top-level fences and their source in document order', () => {
  const source = 'Before\n\n~~~bash\necho "$HOME"\n~~~\n\nAfter'
  const parts = transcriptCodeBlocks(source)
  expect(parts.map((part) => part.source).join('')).toBe(source)
  expect(parts[1]?.code).toEqual({ language: 'bash', text: 'echo "$HOME"' })
})

test('does not split an unfinished fence, nested fence, or footnote document', () => {
  for (const source of [
    '```bash\necho still streaming',
    '> ```bash\n> echo nested\n> ```',
    'See note[^1].\n\n```bash\ntrue\n```\n\n[^1]: A footnote.',
  ]) expect(transcriptCodeBlocks(source)).toEqual([{ offset: 0, source }])
})

test('definition references across fences retain the first target in each fragment', () => {
  const source = [
    '[Before][guide]',
    '',
    '[guide]: https://example.invalid/first "Original title"',
    '',
    '```sh',
    'true',
    '```',
    '',
    '[After][guide]',
    '',
    '[guide]: https://example.invalid/duplicate',
  ].join('\n')
  const parts = transcriptCodeBlocks(source)
  expect(parts.map((part) => part.source).join('')).toBe(source)
  expect(parts[1]?.code).toEqual({ language: 'sh', text: 'true' })
  for (const part of parts.filter((item) => !item.code)) {
    const rendered = fromMarkdown((part.referencePrefix ?? '') + part.source)
    const definition = rendered.children.find((node) => node.type === 'definition')
    expect(definition).toMatchObject({
      identifier: 'guide',
      url: 'https://example.invalid/first',
      title: 'Original title',
    })
    const paragraph = rendered.children.find((node) => node.type === 'paragraph')
    expect(paragraph?.children[0]).toMatchObject({ type: 'linkReference', identifier: 'guide' })
  }
})
