import { expect, test } from 'bun:test'
import { appendDeepLinkPrompt, desktopDeepLink } from './desktop-deep-link'

test('dispatches preview and production desktop links', () => {
  const taskId = '6e72122c-db05-47c2-b582-0044fde480e7'
  expect(desktopDeepLink(`goddard-preview://task/${taskId}`)).toEqual({
    kind: 'task', taskId, messageId: undefined,
  })
  expect(desktopDeepLink('goddard://new-task?prompt=Check+the+build%21')).toEqual({
    kind: 'new-task', prompt: 'Check the build!',
  })
  expect(desktopDeepLink('goddard-preview://new-task?prompt=%20')).toEqual({
    kind: 'new-task', prompt: undefined,
  })
  for (const url of ['goddard://connect', 'https://new-task', 'invalid']) {
    expect(desktopDeepLink(url)).toBeNull()
  }
})

test('appends a linked prompt as a separate paragraph', () => {
  expect(appendDeepLinkPrompt('Existing draft\n ', 'Linked prompt')).toBe('Existing draft\n\nLinked prompt')
  expect(appendDeepLinkPrompt('  ', 'Linked prompt')).toBe('Linked prompt')
})

test('preserves wrapped UUIDs from the original desktop URL', () => {
  const taskId = '6e72122c-db05-47c2-b582-0044fde480e7'
  const messageId = 'b8d53827-cf8a-47e4-b129-2e60373ab3f9'
  expect(desktopDeepLink(`goddard-preview://task/{${taskId}}?message=urn:uuid:${messageId}`))
    .toEqual({ kind: 'task', taskId, messageId })
})
