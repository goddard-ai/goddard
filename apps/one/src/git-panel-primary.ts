import type { GitPanelSnapshot } from '@waku/client'

type Changes = Pick<GitPanelSnapshot, 'staged' | 'unstaged' | 'upstream' | 'can_push'>

export function gitPanelPrimary(snapshot: Changes | null) {
  if (!snapshot) return null
  if (snapshot.upstream && snapshot.upstream.behind > 0) return 'sync'
  if (snapshot.staged.length) return 'commit'
  if (snapshot.unstaged.length) return 'confirm-all'
  return snapshot.can_push ? 'push' : null
}
