import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { readWorkspaceFileForCopy } from './workspace-tree-actions-core'

test('copies the selected workspace file from the daemon, not an editor buffer', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      calls.push(request)
      return { type: 'workspace', result: { type: 'textFile', content: 'on disk' } }
    },
  } as unknown as WakuClient
  expect(await readWorkspaceFileForCopy(client, '/project', 'src/a.ts')).toBe('on disk')
  expect(calls).toEqual([
    {
      type: 'workspace',
      operation: { type: 'readTextFile', root: '/project', relative_path: 'src/a.ts' },
    },
  ])
  const invalid = {
    request: async () => ({ type: 'workspace', result: { type: 'ack' } }),
  } as unknown as WakuClient
  await expect(readWorkspaceFileForCopy(invalid, '/project', 'src/a.ts')).rejects.toThrow(
    'Could not copy file contents.',
  )
})
