import type { WakuClient } from '@waku/client'
import { validGitPath } from './git-reveal'
import { githubRemoteBase } from './git-commit-links'
import type { GitFileTarget } from './git-file-content'

function blobUrl(base: string, ref: string | null, path: string) {
  if (!ref || !validGitPath(ref) || !validGitPath(path)) return null
  const encode = (value: string) => value.split('/').map(encodeURIComponent).join('/')
  return base + '/blob/' + encode(ref) + '/' + encode(path)
}

export async function githubFileUrl(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  current = () => client.connected,
) {
  if (
    !current() ||
    !validGitPath(target.path) ||
    target.source !== 'worktree' ||
    (target.root !== undefined && target.root !== cwd)
  )
    return null
  try {
    // Identity-only metadata deliberately omits the origin URL.
    const branch = await client.request({
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd, identity_only: false },
    })
    if (!current() || branch.type !== 'workspace' || branch.result.type !== 'branchMetadata')
      return null
    const snapshot = branch.result.snapshot
    if (!snapshot) return null
    const base = githubRemoteBase(snapshot.origin_url)
    if (!base) return null

    // Finder roots carry workspace-relative paths. Git paths already include
    // the workspace prefix and must be resolved from the repository root.
    try {
      const reply = await client.request({
        type: 'workspace',
        operation: {
          type: 'resolveRemoteFile',
          cwd: target.root ?? snapshot.repository,
          path: target.path,
        },
      })
      if (!current()) return null
      if (reply.type === 'workspace' && reply.result.type === 'remoteFile') {
        const file = reply.result.file
        return file ? blobUrl(base, file.reference, file.path) : null
      }
    } catch {
      // As in Rust, only an unavailable lookup permits a best-effort link.
    }
    return current() ? blobUrl(base, snapshot.current ?? snapshot.detached_head, target.path) : null
  } catch {
    return null
  }
}

export function watchGithubFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  publish: (url: string | null) => void,
) {
  if (target.source !== 'worktree') return
  let generation = 0
  const unsubscribe = client.subscribeConnectionState((status) => {
    const visit = ++generation
    publish(null)
    if (status !== 'connected') return
    const current = () => generation === visit && client.connected
    void githubFileUrl(client, cwd, target, current).then((url) => {
      if (current()) publish(url)
    })
  })
  return () => {
    generation++
    unsubscribe()
  }
}
