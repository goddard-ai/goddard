import type { AgentSession } from '@waku/client'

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
