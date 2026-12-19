import type { AgentSession } from '@waku/client'
import type { ArchiveWarning } from './task-archive'

// Each connection owns its own undo history and at most one open question.
export function createArchiveBatch() {
  let receipts: AgentSession[] = []
  let question: { prompt: ArchiveWarning; resolve: (accepted: boolean) => void } | null = null
  function respond(prompt: ArchiveWarning | null, accepted: boolean) {
    if (!question || question.prompt !== prompt) return false
    question.resolve(accepted)
    question = null
    return true
  }
  return {
    confirm(prompt: ArchiveWarning) {
      return new Promise<boolean>((resolve) => {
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
