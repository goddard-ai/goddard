import type { WakuClient } from '@waku/client'

export async function pushLandedBase(
  client: WakuClient,
  cwd: string,
  base: string,
  reviewedUpstream: string,
  current: () => boolean,
  checkout?: string,
) {
  const finish = checkout ? beginGitOperation(checkout) : undefined
  if (checkout && !finish) throw new Error('Another Git operation is still running.')
  try {
    if (!current() || !client.connected) throw new Error('The selected checkout changed.')
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'basePushState', cwd, base },
    })
    if (!current() || !client.connected) throw new Error('The selected checkout changed.')
    if (
      reply.type !== 'workspace' ||
      reply.result.type !== 'basePushState' ||
      reply.result.state.upstream !== reviewedUpstream
    )
      throw new Error('The upstream changed. Review the push target.')
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'pushBase', cwd, base },
    })
    if (response.type !== 'workspace' || response.result.type !== 'pushBase')
      throw new Error('Could not confirm the push.')
    const outcome = response.result.outcome
    if ('rejected' in outcome) throw new Error(outcome.rejected.message)
    if ('noUpstream' in outcome) throw new Error('The base branch has no upstream.')
    const destination = 'pushed' in outcome ? outcome.pushed.upstream : outcome.upToDate.upstream
    if (destination !== reviewedUpstream)
      throw new Error('The push target changed. Check the remote.')
    return 'pushed' in outcome
  } finally {
    finish?.()
  }
}
import { beginGitOperation } from './git-operation'
