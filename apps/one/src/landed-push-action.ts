import { requireReviewedBaseSync } from './git-sync'
import { setLandedPushing } from './landed-status'
import { beginFollowUpPush } from './landing-follow-up'
import { beginGitOperation } from './git-operation'
import type { WakuClient } from '@waku/client'

export class BasePushFailure extends Error {
  constructor(
    readonly kind: 'push' | 'rejected' | 'sync',
    readonly client: WakuClient,
    readonly cwd: string,
    readonly base: string,
    readonly upstream: string,
    detail: string,
  ) {
    super(detail)
  }
}

export type BasePushJournal = { storage: Storage; origin: string }

export async function pushLandedBase(
  client: WakuClient,
  cwd: string,
  base: string,
  reviewedUpstream: string,
  current: () => boolean,
  checkout?: string,
  journal?: BasePushJournal,
) {
  const finish = checkout ? beginGitOperation(checkout) : undefined
  if (checkout && !finish) throw new Error('Another Git operation is still running.')
  let settle: ReturnType<typeof beginFollowUpPush>
  let confirmed = false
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
    if (journal) requireReviewedBaseSync(journal.storage, journal.origin, base)
    setLandedPushing(client, cwd, base, true)
    settle = beginFollowUpPush(client, cwd, base)
    const response = await client
      .request({
        type: 'workspace',
        operation: { type: 'pushBase', cwd, base },
      })
      .catch((cause) => {
        throw new BasePushFailure(
          'push',
          client,
          cwd,
          base,
          reviewedUpstream,
          cause instanceof Error ? cause.message : 'Could not confirm the push.',
        )
      })
    if (response.type !== 'workspace' || response.result.type !== 'pushBase')
      throw new Error('Could not confirm the push.')
    const outcome = response.result.outcome
    if ('rejected' in outcome) {
      if (outcome.rejected.base !== base || outcome.rejected.upstream !== reviewedUpstream)
        throw new Error('The push target changed. Check the remote.')
      throw new BasePushFailure(
        'rejected',
        client,
        cwd,
        base,
        reviewedUpstream,
        outcome.rejected.message,
      )
    }
    if ('noUpstream' in outcome) throw new Error('The base branch has no upstream.')
    const destination = 'pushed' in outcome ? outcome.pushed : outcome.upToDate
    if (destination.base !== base || destination.upstream !== reviewedUpstream)
      throw new Error('The push target changed. Check the remote.')
    confirmed = true
    return 'pushed' in outcome
  } finally {
    settle?.(confirmed)
    finish?.()
    setLandedPushing(client, cwd, base, false)
  }
}
