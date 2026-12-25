import { expect, test } from 'bun:test'
import { classifyComposerPaste } from './composer-paste'

test('long paste thresholds count normalized line endings and UTF-8 bytes', () => {
  expect(classifyComposerPaste('x\r\n'.repeat(19)).kind).toBe('plain')
  expect(classifyComposerPaste('x\r\n'.repeat(19) + '\r')).toEqual({
    kind: 'collapsed',
    text: 'x\n'.repeat(19) + '\n',
  })
  expect(classifyComposerPaste('🧪'.repeat(1024)).kind).toBe('plain')
  expect(classifyComposerPaste('🧪'.repeat(1024) + 'x').kind).toBe('collapsed')
  expect(classifyComposerPaste('🧪'.repeat(16384)).kind).toBe('collapsed')
  const attachment = classifyComposerPaste('🧪'.repeat(16384) + '\r\n')
  expect(attachment.kind).toBe('attachment')
  if (attachment.kind !== 'attachment') throw new Error('Expected an attachment paste.')
  expect(attachment.bytes.length).toBe(65537)
  expect(new TextDecoder().decode(attachment.bytes)).toBe(attachment.text)
  expect(attachment.text.endsWith('\n')).toBe(true)
})
