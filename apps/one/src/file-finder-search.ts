import type { FileEntry } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import type { GitFileTarget } from './git-file-content'

/** Keep the finder inside the selected workspace while sharing Git editor drafts. */
export function fileFinderTarget(
  cwd: string,
  repository: string | null,
  path: string,
): GitFileTarget {
  const workspace = cwd.replace(/[\\/]+$/, '') || '/'
  const repo = repository?.replace(/[\\/]+$/, '') || (repository ? '/' : null)
  if (repo === workspace) return { path, source: 'worktree' }
  if (repo === '/' && workspace.startsWith('/'))
    return { path: `${workspace.slice(1)}/${path}`, source: 'worktree' }
  if (repo && (workspace.startsWith(`${repo}/`) || workspace.startsWith(`${repo}\\`))) {
    const prefix = workspace.slice(repo.length + 1).replace(/\\/g, '/')
    return { path: `${prefix}/${path}`, source: 'worktree' }
  }
  return { path, source: 'worktree', root: cwd }
}

/** Rank in bounded batches so a large project does not block input. */
export async function rankFileFinderResults(
  entries: readonly FileEntry[],
  query: string,
  active: () => boolean,
): Promise<FileEntry[] | null> {
  let best: { entry: FileEntry; score: number }[] = []
  for (let start = 0; start < entries.length; start += 512) {
    if (!active()) return null
    for (const entry of entries.slice(start, start + 512)) {
      if (entry.is_dir) continue
      const score = fuzzyScore(query, entry.path)
      if (score != null) best.push({ entry, score })
    }
    best.sort((a, b) => b.score - a.score || a.entry.path.localeCompare(b.entry.path))
    best = best.slice(0, 60)
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return active() ? best.map(({ entry }) => entry) : null
}
