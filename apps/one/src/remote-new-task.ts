import type { AgentSession, MessageAttachment, WakuClient } from '@waku/client'
import type { AnnotationSubmission } from './annotation-submission'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import { activateNewTask, prepareNewTask } from './new-task'
import { sendRemotePrompt } from './send-prompt'

// Starting a task is separate from opening a project draft. Only an explicit
// submit may create a session, and its persisted turn IDs must reach the runtime.
export async function startRemoteTask(
  client: WakuClient,
  current: () => boolean,
  draft: AgentSession,
  path: string,
  text: string,
  attachments: MessageAttachment[],
  annotations: AnnotationSubmission | undefined,
  claimed: (ids: { taskId: string; messageId: string; turnId: string }) => void,
  worktreeCreated?: (path: string) => void,
  worktreeOptions?: import('./draft-workspace').WorktreeOptions,
) {
  function check() {
    if (!client.connected || !current()) throw new Error('The remote draft changed.')
  }
  async function checkProject() {
    check()
    const state = await client.request({ type: 'loadTaskState' })
    check()
    if (
      state.type !== 'taskState' ||
      !state.projects.some(
        (p) => p.id === draft.project_id && p.path === path && p.kind !== 'friends',
      ) ||
      state.sessions.some((s) => s.id === draft.id)
    )
      throw new Error('The remote project or task changed.')
  }
  await checkProject()
  annotations = commandPresentation(text, annotations)
  if (annotations) {
    annotations = await resolveAnnotatedCommand(
      client, draft, draft.workspace?.kind === 'worktree' ? draft.workspace.path : path,
      text, attachments, annotations,
    )
    await checkProject()
  }
  check()
  const prepared = prepareNewTask(draft, text, attachments, annotations)
  claimed({ taskId: draft.id, messageId: prepared.messageId, turnId: prepared.turnId })
  await activateNewTask(client, prepared)
  check()
  await sendRemotePrompt(
    client,
    prepared.task,
    text,
    async () => {
      check()
    },
    attachments,
    annotations,
    check,
    { ...prepared, expectedProjectPath: path, worktreeCreated, worktreeOptions },
  )
}
