import { expect, test } from 'bun:test'
import type { Message } from '@waku/client'
import { displayMessage } from './message-display'
import { messageCopyText } from './message-copy'

const injection = '<boss-session-rotation>internal</boss-session-rotation>'
const prompt = (content: string) => ({ role: 'user', content }) as Message

test('hide every complete rotation only in presented prompts, keeping source and whitespace', () => {
  const content = 'Before\n' + injection + '\nAfter' + injection
  const message = prompt(content)
  expect(displayMessage(message).text).toBe('Before\n\nAfter')
  expect(messageCopyText(message)).toBe('Before\n\nAfter')
  expect(message.content).toBe(content)
  expect(displayMessage({ ...message, role: 'assistant' }).text).toBe(content)
  expect(displayMessage({ ...message, role: 'system' }).text).toBe(content)
})

test('a preview ending inside a marker waits for the rest, a literal unmatched opener survives', () => {
  const display_content = 'Visible' + injection + '<boss-session-rotation>incomplete'
  const message = { ...prompt('provider-facing'), display_content }
  expect(displayMessage(message, true).text).toBe('Visible')
  expect(displayMessage(message).text).toBe('Visible<boss-session-rotation>incomplete')
  expect(
    displayMessage({ ...message, display_content: display_content + '</boss-session-rotation>end' })
      .text,
  ).toBe('Visibleend')
})

test('pasted text after an injected atom keeps its own payload when copied', () => {
  const message = prompt(
    '<boss-session-rotation>\uFFF9first\uFFFA</boss-session-rotation>\uFFF9second\uFFFA',
  )
  message.atoms = [
    { label: 'first', payload: 'internal' },
    { label: 'second', payload: 'visible' },
  ]
  const copied = messageCopyText(message)
  expect(copied).toContain('visible')
  expect(copied).not.toContain('internal')
  expect(message.atoms).toHaveLength(2)
})
