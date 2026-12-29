import {
  transcriptFilePath,
  transcriptStandaloneFile,
  transcriptWorkspaceFile,
} from './file-finder-links'
import { isWindowsWorkspacePath } from './file-finder-search'
import type { GitFileTarget } from './git-file-content'

export type TranscriptFileLink = {
  kind: 'file'
  standalone: boolean
  target: GitFileTarget & { root: string; source: 'worktree' }
}

// A resolved reference has already been located by the task daemon. Only
// that daemon can open it when it lies outside the checkout.
export function transcriptFileLink(
  cwd: string | null | undefined,
  url: string,
  local: boolean,
  resolved = false,
) {
  const file = cwd ? transcriptWorkspaceFile(cwd, url) : null
  const standalone = !file && (local || resolved) ? transcriptStandaloneFile(url, !resolved) : null
  const selected = file ?? standalone
  const root = standalone?.root ?? cwd
  if (selected && root) {
    return {
      kind: 'file',
      standalone: !!standalone,
      target: {
        source: 'worktree',
        root,
        path: selected.path,
        position: selected.position && { ...selected.position, id: crypto.randomUUID() },
      },
    } satisfies TranscriptFileLink
  }
  const path = transcriptFilePath(url)
  if (local && path?.startsWith('/')) return { kind: 'reveal', path } as const
  if (path || isWindowsWorkspacePath(url.trim()) || /^file:/i.test(url.trim()))
    return { kind: 'blocked' } as const
  return { kind: 'external' } as const
}
