import { expect, test } from 'bun:test'
import { promptTemplateName } from './prompt-template-name'

test('template names match the Rust desktop and cannot contain path separators', () => {
  expect(promptTemplateName('  Review: A/B  ')).toBe('review-a-b')
  expect(promptTemplateName('../A\\B.md')).toBe('a-b-md')
  expect(promptTemplateName('.../💡')).toBe('')
  expect(promptTemplateName('a'.repeat(47) + ' and more')).toBe('a'.repeat(47))
})
