import type { GitPanelSnapshot } from '@waku/client'

type Scope = Pick<GitPanelSnapshot, 'branch' | 'staged' | 'unstaged'>

/** Git status exposes counts, not a content hash. Compare only what this commit includes. */
export function matchesCommitScope(reviewed: Scope, current: Scope | null, all: boolean): boolean {
  if (!current || current.branch !== reviewed.branch) return false
  if (all && (reviewed.staged.length || current.staged.length)) return false
  const section = all ? 'unstaged' : 'staged'
  const files = reviewed[section]
  if (!files.length || files.length !== current[section].length) return false
  const byPath = new Map(files.map((file) => [file.path, file]))
  return current[section].every((file) => {
    const previous = byPath.get(file.path)
    return (
      previous?.status === file.status &&
      previous.untracked === file.untracked &&
      previous.additions === file.additions &&
      previous.deletions === file.deletions
    )
  })
}
