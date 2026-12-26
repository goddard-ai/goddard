import { expect, test } from 'bun:test'
import { transcriptTaskLink } from './transcript-task-link'

const taskId = '6e72122c-db05-47c2-b582-0044fde480e7'
const messageId = 'b8d53827-cf8a-47e4-b129-2e60373ab3f9'

test('routes a transcript task link to its task and optional message', () => {
  expect(transcriptTaskLink(`goddard://task/${taskId.toUpperCase()}/?message=${messageId}`))
    .toEqual({ taskId, messageId })
  expect(transcriptTaskLink(`goddard://task/${taskId}?message=invalid`))
    .toEqual({ taskId, messageId: undefined })
})

test('identifies malformed task links without consuming external URLs', () => {
  expect(transcriptTaskLink('goddard://task/bad')).toEqual({
    taskId: undefined,
    messageId: undefined,
  })
  expect(transcriptTaskLink('https://example.com/task/abc')).toBeNull()
})

test('normalizes braced and URN IDs accepted by the Rust desktop', () => {
  expect(transcriptTaskLink(`goddard://task/{${taskId}}?message=urn:uuid:${messageId}`))
    .toEqual({ taskId, messageId })
  expect(transcriptTaskLink(`goddard://task/{${taskId.replaceAll('-', '')}}?message=urn:uuid:${messageId.replaceAll('-', '')}`))
    .toEqual({ taskId: undefined, messageId: undefined })
})
