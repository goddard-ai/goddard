import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { importPastedFiles } from './attachments'

test('a task switch stops a later clipboard file before it is read or uploaded', async () => {
  let current = true
  let finish!: (value: unknown) => void
  let secondReads = 0
  let uploads = 0
  const files = [
    { name: 'first.txt', type: 'text/plain', size: 1, arrayBuffer: async () => new Uint8Array([1]).buffer },
    { name: 'second.txt', type: 'text/plain', size: 1, arrayBuffer: async () => { secondReads++; return new Uint8Array([2]).buffer } },
  ] as File[]
  const client = {
    request: () => {
      uploads++
      return new Promise((resolve) => { finish = resolve })
    },
  } as unknown as WakuClient
  const result = importPastedFiles(client, files, () => current)
  await Promise.resolve()
  expect(uploads).toBe(1)
  current = false
  finish({ type: 'attachmentStored', attachment: { path: '/one', name: 'first.txt', reference: 'one' } })
  await expect(result).rejects.toThrow('attachment import was cancelled')
  expect(secondReads).toBe(0)
  expect(uploads).toBe(1)
})

test('a task switch during file reading prevents its upload', async () => {
  let current = true
  let finish!: (value: ArrayBuffer) => void
  let uploads = 0
  const file = {
    name: 'file.txt', type: 'text/plain', size: 1,
    arrayBuffer: () => new Promise<ArrayBuffer>((resolve) => { finish = resolve }),
  } as File
  const client = { request: () => { uploads++; throw new Error('unexpected upload') } } as unknown as WakuClient
  const result = importPastedFiles(client, [file], () => current)
  current = false
  finish(new Uint8Array([1]).buffer)
  await expect(result).rejects.toThrow('attachment import was cancelled')
  expect(uploads).toBe(0)
})
