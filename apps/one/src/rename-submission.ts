import {
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type WakuClient,
} from '@waku/client'
import { prepareAnnotationSubmission, type AnnotationSubmission } from './annotation-submission'

export function renameTitle(text: string) {
  const match = /^\/rename\s+(.+)$/su.exec(text.trim())
  return match?.[1]?.trim() || null
}

export function renameDraft(task: AgentSession, title: string): AgentSession {
  return {
    ...task,
    title,
    agent_rename_allowed: false,
    updated_at: task.title === title ? task.updated_at : Math.floor(Date.now() / 1000),
  }
}

// Keep the human-facing command separate from the provider instructions.
const renameInstructions =
  "You have permission to rename this task. First read this task's transcript with `goddard-agent read` to see its current title. Keep it unless the task has substantially changed or pivoted. If renaming, preserve its unique subject and describe the task's purpose, not recent steps or progress; use `goddard-agent rename`."

export function requestAgentRename(
  task: AgentSession,
  text: string,
  attachments: MessageAttachment[],
  presentation?: AnnotationSubmission,
): AnnotationSubmission | undefined {
  if (text.trim() !== '/rename' || task.side_chat_of || task.boss_managed || task.friend_peer_id)
    return presentation
  return {
    ...(presentation ?? prepareAnnotationSubmission([], '/rename')),
    bubble: '/rename',
    providerBody: [renameInstructions, ...attachments.map(attachmentPromptToken)].join(' '),
    requestAgentRename: true,
  }
}

// Use a list projection so this metadata edit cannot replace live transcript
// detail. The daemon preserves newer metadata and consumes the grant once.
export async function grantAgentRename(client: WakuClient, session: AgentSession) {
  if (
    session.side_chat_of ||
    session.boss_managed ||
    session.friend_peer_id ||
    session.archived_at != null
  )
    throw new Error('This task cannot grant rename permission.')
  if (session.agent_rename_allowed) return
  const reply = await client.request({
    type: 'saveTaskState',
    projects: [],
    liveSessionIds: [session.id],
    sessions: [
      {
        ...session,
        detail_loaded: false,
        messages: [],
        turns: [],
        queued_messages: [],
        agent_rename_allowed: true,
      },
    ],
    sessionTails: [],
  })
  const saved =
    reply.type === 'taskStateSaved' && reply.sessions.find((row) => row.id === session.id)
  if (
    !saved ||
    saved.project_id !== session.project_id ||
    saved.archived_at != null ||
    !!saved.incognito !== !!session.incognito ||
    !saved.agent_rename_allowed
  )
    throw new Error(
      'The daemon did not confirm rename permission. Review the task before retrying.',
    )
}
