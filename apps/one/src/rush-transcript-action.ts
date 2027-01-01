import type { AgentSession, CustomCommand, Message, WakuClient } from '@waku/client'
import type { ComposerPaste } from './panel-tabs'
import type { WorkItem } from './background-work'
import type { TranscriptFileLink } from './transcript-file-link'
import type { RushTarget } from './rush-attention'
import type { rushCheckout } from './rush-checkout'
import { matchesTaskReview, type TurnReviewRequest } from './workspace-review-data'

export type RushTranscriptAction =
  | TranscriptFileLink
  | { kind: 'paste'; attachment: ComposerPaste }
  | { kind: 'work'; runtimeId: string; item: WorkItem }
  | { kind: 'review'; request: TurnReviewRequest }
  | { kind: 'run'; command: CustomCommand; code: string; message: Message }

// Selection can change while a remote task opens. Resolve the request only
// against the actual panel owner after navigation and layout restoration.
export function prepareRushAction(
  { task, client, key }: RushTarget,
  checkout: ReturnType<typeof rushCheckout>,
  action: RushTranscriptAction,
) {
  if (
    !checkout ||
    !client.connected ||
    !checkout.current() ||
    (action.kind === 'paste' &&
      !('revision' in action.attachment) &&
      (!action.attachment.blob_reference || action.attachment.pasted_text_preview == null)) ||
    (action.kind === 'file' && !action.standalone && action.target.root !== checkout.target.cwd) ||
    (action.kind === 'review' &&
      !matchesTaskReview(action.request, client, checkout.target.cwd, task.id))
  )
    return null
  const generation = task.history_generation ?? 0
  let consumed = false
  return {
    current: checkout.current,
    take(
      selection: string | null | undefined,
      owner: WakuClient | null | undefined,
      selected: Pick<AgentSession, 'id' | 'history_generation'> | null | undefined,
      cwd: string | null | undefined,
    ) {
      if (consumed) return null
      consumed = true
      if (
        selection !== key ||
        !owner?.connected ||
        !selected ||
        !cwd ||
        (selected.history_generation ?? 0) !== generation ||
        owner !== client ||
        selected.id !== task.id ||
        cwd !== checkout.target.cwd ||
        !checkout.current()
      )
        return null
      return action
    },
  }
}
