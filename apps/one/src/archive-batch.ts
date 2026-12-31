import type { AgentSession } from '@waku/client'
import type { ArchiveChoice, ArchiveWarning } from './task-archive'

// The sidebar can archive a task from a different host than the active panel.
export function archiveCheckout(task: AgentSession, remote: boolean) {
  if (remote || task.workspace?.kind !== 'worktree') return null
  const path = task.workspace.path
  if (!path.startsWith('/') || path.includes('\0')) return null
  return path.replace(/\/+$/, '') || null
}

export type ArchiveRow = Pick<AgentSession, 'id' | 'project_id' | 'metadata_revision' | 'archived_at'>

// Search, deep links and other clients can restore a task outside the Undo
// flow. Never substitute a later archive of the same task for this receipt.
export function remainingArchiveReceipts(
  receipts: readonly AgentSession[],
  sessions: readonly ArchiveRow[] | undefined,
) {
  if (!receipts.length || !sessions) return []
  const pending = new Map(receipts.map(receipt => [receipt.id, receipt]))
  const valid = new Set<string>()
  for (const task of sessions) {
    const receipt = pending.get(task.id)
    if (!receipt) continue
    pending.delete(task.id)
    // A refresh started before the archive can still show the active task.
    // The daemon rechecks the exact receipt before any restore.
    if (task.project_id === receipt.project_id && receipt.archived_at != null &&
        ((task.metadata_revision ?? 0) < (receipt.metadata_revision ?? 0) ||
          (task.archived_at === receipt.archived_at && task.metadata_revision === receipt.metadata_revision)))
      valid.add(task.id)
    if (!pending.size) break
  }
  return receipts.filter(receipt => valid.has(receipt.id))
}

export function archiveUndoDestination(
  source: 'toast' | 'palette',
  requested: number,
  saved: readonly AgentSession[],
) {
  return source === 'palette' || requested === 1 ? saved.at(-1) : undefined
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
