import type { GitPanelSnapshot } from '@waku/client'

type Scope = Pick<GitPanelSnapshot, 'branch' | 'head' | 'staged' | 'unstaged'>

/** Git status exposes counts, not a content hash. Compare only what this commit includes. */
export function matchesCommitScope(reviewed: Scope, current: Scope | null, all: boolean): boolean {
  if (!current || current.branch !== reviewed.branch || current.head !== reviewed.head) return false
  if (!reviewed.staged.length && !(all && reviewed.unstaged.length)) return false
  return (
    sameFiles(reviewed.staged, current.staged) &&
    (!all || sameFiles(reviewed.unstaged, current.unstaged))
  )
}

function sameFiles(files: Scope['staged'], next: Scope['staged']) {
  if (files.length !== next.length) return false
  const byPath = new Map(files.map((file) => [file.path, file]))
  return next.every((file) => {
    const previous = byPath.get(file.path)
    return (
      previous?.status === file.status &&
      previous.untracked === file.untracked &&
      previous.additions === file.additions &&
      previous.deletions === file.deletions
    )
  })
}
