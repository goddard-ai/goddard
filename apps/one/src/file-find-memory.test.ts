import { expect, test } from 'bun:test'
import { fileFindMemory } from './file-find-memory'

test('file searches survive leaving a preview without crossing task or privacy owners', () => {
  const first = JSON.stringify(['daemon', '/repo', 'first', false])
  const second = JSON.stringify(['daemon', '/repo', 'second', false])
  const privateFirst = JSON.stringify(['daemon', '/repo', 'first', true])
  const saved = fileFindMemory(first)
  saved.query = 'needle'
  saved.replacement = 'replacement'
  saved.useRegex = true
  expect(fileFindMemory(second).query).toBe('')
  expect(fileFindMemory(privateFirst).query).toBe('')
  expect(fileFindMemory(first)).toBe(saved)
  expect(fileFindMemory(first)).toMatchObject({
    query: 'needle',
    replacement: 'replacement',
    useRegex: true,
  })
})

test('file search memory evicts old owners while retaining recently used ones', () => {
  const oldest = 'eviction-oldest'
  const recent = 'eviction-recent'
  fileFindMemory(oldest).query = 'old'
  fileFindMemory(recent).query = 'recent'
  for (let index = 0; index < 30; index++) fileFindMemory(`eviction-${index}`)
  fileFindMemory(recent)
  fileFindMemory('eviction-next')
  expect(fileFindMemory(recent).query).toBe('recent')
  expect(fileFindMemory(oldest).query).toBe('')
})
