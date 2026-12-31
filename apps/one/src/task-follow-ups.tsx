import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { useSnapshot } from 'onyxia/valtio'
import type { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import { FollowUpList } from './follow-up-list'
import { restoreQueuedFollowUp } from './queued-follow-up-edit'
import { userStopped } from './continue-turn'
import { needsFollowUpQueue } from './send-prompt'
import type { SavedTranscript } from './transcript-data'

export function TaskFollowUps({
  task,
  client,
  queue,
  drafts,
  boss,
  employee,
  live,
  saved,
  transcriptMessageIds,
  canSteer,
  focus,
}: {
  task: AgentSession
  client: WakuClient | null
  queue: RemoteQueue
  drafts: ReturnType<typeof createComposerDraftStore>
  boss: boolean
  employee: boolean
  live?: AgentSession
  saved: SavedTranscript | null
  transcriptMessageIds: ReadonlySet<string>
  canSteer: boolean
  focus: () => void
}) {
  const state = useSnapshot(queue)
  const id = task.id
  return (
    <FollowUpList
      client={client}
      taskId={id}
      live={live}
      saved={saved}
      boss={boss}
      employee={employee}
      busy={needsFollowUpQueue(task)}
      stopped={!task.boss_managed && !task.incognito && userStopped(task, live, saved)}
      pendingWrites={state.pendingWrites[id] as readonly QueuedMessage[] | undefined}
      messages={(state.queues[id] ?? []) as readonly QueuedMessage[]}
      transcriptMessageIds={transcriptMessageIds}
      error={state.errors[id]}
      canEditAnnotations={(message) => queue.annotationDraft(id, message) !== null}
      remove={(message) => queue.remove(id, message)}
      edit={async (message) => {
        await queue.edit(id, message.id, (remove) =>
          restoreQueuedFollowUp(drafts, task, message, remove, queue.annotationDraft(id, message)),
        )
        focus()
      }}
      steer={(message, sendNow) => queue.steer(id, message, sendNow)}
      steering={state.steering}
      canSteer={canSteer}
      retry={() => queue.retry(id)}
    />
  )
}
