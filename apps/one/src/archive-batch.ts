import type { AgentSession } from '@waku/client'
import type { ArchiveChoice, ArchiveWarning } from './task-archive'

// The sidebar can archive a task from a different host than the active panel.
export function archiveCheckout(task: AgentSession, remote: boolean) {
  if (remote || task.workspace?.kind !== 'worktree') return null
  const path = task.workspace.path
  if (!path.startsWith('/') || path.includes('\0')) return null
  return path.replace(/\/+$/, '') || null
}

// Each connection owns its own undo history and at most one open question.
export function createArchiveBatch() {
  let receipts: AgentSession[] = []
  let question: { prompt: ArchiveWarning; resolve: (accepted: ArchiveChoice) => void } | null = null
  function respond(prompt: ArchiveWarning | null, accepted: ArchiveChoice) {
    if (!question || question.prompt !== prompt) return false
    question.resolve(accepted)
    question = null
    return true
  }
  return {
    confirm(prompt: ArchiveWarning) {
      return new Promise<ArchiveChoice>((resolve) => {
        question = { prompt, resolve }
      })
    },
    respond,
    close() {
      question?.resolve(false)
      question = null
      receipts = []
    },
    finish(saved: AgentSession[], undo: boolean) {
      if (!saved.length) return
      if (!undo) receipts = saved
      else {
        const restored = new Set(saved.map((task) => task.id))
        receipts = receipts.filter((task) => !restored.has(task.id))
      }
    },
    get receipts() {
      return receipts
    },
  }
}
