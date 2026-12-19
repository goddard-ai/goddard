import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { pushLandedBase } from './landed-push-action'

test('landed push rechecks the upstream and never retries an uncertain push', async () => {
  const calls: string[] = []
  let upstream = 'origin/main'
  let active = true
  const client = {
    connected: true,
    async request({ operation }: { operation: { type: string } }) {
      calls.push(operation.type)
      if (operation.type === 'basePushState')
        return {
          type: 'workspace',
          result: { type: 'basePushState', state: { upstream, ahead: 1 } },
        }
      throw new Error('lost acknowledgement')
    },
  } as unknown as WakuClient
  const push = () => pushLandedBase(client, '/repo', 'main', 'origin/main', () => active)
  upstream = 'other/main'
  await expect(push()).rejects.toThrow('upstream changed')
  expect(calls).toEqual(['basePushState'])
  upstream = 'origin/main'
  active = false
  await expect(push()).rejects.toThrow('checkout changed')
  expect(calls).toEqual(['basePushState'])
  active = true
  await expect(push()).rejects.toThrow('lost acknowledgement')
  expect(calls).toEqual(['basePushState', 'basePushState', 'pushBase'])
})
