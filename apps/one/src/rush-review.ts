import type { AgentSession, WakuClient } from '@waku/client'
import type { RushTarget } from './rush-attention'
import type { rushCheckout } from './rush-checkout'
import { matchesTaskReview, type TurnReviewRequest } from './workspace-review-data'

// Selection can change while a remote task opens. Resolve the request only
// against the actual panel owner after navigation and layout restoration.
export function prepareRushReview(
  { task, client, key }: RushTarget,
  checkout: ReturnType<typeof rushCheckout>,
  request: TurnReviewRequest,
) {
  if (
    !checkout ||
    !client.connected ||
    !checkout.current() ||
    !matchesTaskReview(request, client, checkout.target.cwd, task.id)
  )
    return null
  const generation = task.history_generation ?? 0
  return {
    resolve(
      selection: string | null | undefined,
      owner: WakuClient | null | undefined,
      selected: Pick<AgentSession, 'id' | 'history_generation'> | null | undefined,
      cwd: string | null | undefined,
    ) {
      if (
        selection !== key ||
        !owner?.connected ||
        !selected ||
        !cwd ||
        (selected.history_generation ?? 0) !== generation ||
        !matchesTaskReview(request, owner, cwd, selected.id) ||
        !checkout.current()
      )
        return null
      return request
    },
  }
}
