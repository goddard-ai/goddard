import { recordOperation } from './action-journal'
import { routeDraft } from './auto-route'
import type { AgentSession, ComposerPreferences, MessageAttachment, WakuClient } from '@waku/client'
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
  preferences?: ComposerPreferences,
) {
  function check() {
    if (!client.connected || !current()) throw new Error('The remote draft changed.')
  }
  let projectName = ''
  async function checkProject() {
    check()
    const state = await client.request({ type: 'loadTaskState' })
    check()
    if (state.type !== 'taskState') throw new Error('The remote project or task changed.')
    const project = state.projects.find(
      (p) => p.id === draft.project_id && p.path === path && p.kind !== 'friends',
    )
    if (!project || state.sessions.some((s) => s.id === draft.id))
      throw new Error('The remote project or task changed.')
    projectName = project.name
  }
  await checkProject()
  annotations = commandPresentation(text, annotations)
  if (annotations) {
    annotations = await resolveAnnotatedCommand(
      client,
      draft,
      draft.workspace?.kind === 'worktree' ? draft.workspace.path : path,
      text,
      attachments,
      annotations,
    )
    await checkProject()
  }
  check()
  const routed = await routeDraft(client, draft, text, projectName, check, preferences)
  if (draft.auto_route) await checkProject()
  check()
  const prepared = prepareNewTask(routed, text, attachments, annotations)
  claimed({ taskId: draft.id, messageId: prepared.messageId, turnId: prepared.turnId })
  await activateNewTask(client, prepared)
  recordOperation(client, prepared.task, 'new-task')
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
  return prepared.task
}
