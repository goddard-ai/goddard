import type { DraftDirectory } from './saved-drafts'

// SavedDraftControl validates and consumes the saved copy. It may do so only
// after the original destination is open on the same daemon and Rush visit.
export function rushDraftDirectory(
  directory: Omit<DraftDirectory, 'open'>,
  visit: (sessionId: string | null, signal: AbortSignal) => Promise<boolean>,
  current: () => boolean,
  dismiss: () => void,
  pending: { current: AbortController | null },
): DraftDirectory {
  return {
    ...directory,
    async open(id) {
      if (!current() || pending.current) return false
      const request = new AbortController()
      pending.current = request
      try {
        if (!(await visit(id, request.signal)) || request.signal.aborted || !current()) return false
        dismiss()
        return true
      } finally {
        pending.current = null
      }
    },
  }
}
