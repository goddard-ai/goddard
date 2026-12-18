import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { terminalHome } from './terminal-home'

test('the daemon supplies the terminal home rather than the local machine', async () => {
  const requests: unknown[] = []
  const client = {
    request: async (command: unknown) => {
      requests.push(command)
      return { type: 'workspace', result: { type: 'directory', home: '/remote/home' } }
    },
  } as unknown as WakuClient
  expect(await terminalHome(client)).toBe('/remote/home')
  expect(requests).toEqual([
    { type: 'workspace', operation: { type: 'browseDirectory', path: null } },
  ])
})

test('an unexpected directory response does not choose an unrelated local path', async () => {
  const client = {
    request: async () => ({ type: 'workspace', result: { type: 'directory', home: '' } }),
  } as unknown as WakuClient
  await expect(terminalHome(client)).rejects.toThrow(
    'Could not determine the daemon home directory.',
  )
})
