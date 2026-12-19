import type { WakuClient } from '@waku/client'

export function terminalCardHeight(height: number) {
  return Math.min(340, Math.max(220, height * 0.4))
}

export function terminalCardLocation(
  cwd: string,
  projects: readonly { path: string; name: string }[],
  repository: string | null,
) {
  if (!repository || (cwd !== repository && !cwd.startsWith(repository.replace(/\/$/, '') + '/')))
    return cwd.split('/').filter(Boolean).at(-1) ?? '/'
  let anchor: { path: string; name: string } | undefined
  for (const project of projects) {
    if (
      (cwd === project.path || cwd.startsWith(project.path + '/')) &&
      (!anchor || project.path.length > anchor.path.length)
    )
      anchor = project
  }
  anchor ??= { path: repository, name: repository.split('/').filter(Boolean).at(-1) ?? '/' }
  const parts = cwd.slice(anchor.path.length).split('/').filter(Boolean)
  const root = anchor.name || anchor.path.split('/').at(-1) || '/'
  const label = [root, ...parts].join('/')
  if (Array.from(label).length <= 32 || parts.length < 2) return label
  while (parts.length > 1) {
    parts.shift()
    if (Array.from([root, '…', ...parts].join('/')).length <= 32) break
  }
  return [root, '…', ...parts].join('/')
}
/** Refresh the repository for this directory on every daemon connection. */
export function watchTerminalRepository(
  client: WakuClient,
  cwd: string,
  publish: (repository: string | null) => void,
) {
  let generation = 0
  let stopped = false
  const unsubscribe = client.subscribeConnectionState(() => {
    const current = ++generation
    publish(null)
    if (!client.connected) return
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
      })
      .then((response) => {
        if (stopped || current !== generation || !client.connected) return
        if (response.type === 'workspace' && response.result.type === 'branchMetadata')
          publish(response.result.snapshot?.repository ?? null)
      })
      .catch(() => {})
  })
  return () => {
    stopped = true
    generation++
    unsubscribe()
  }
}
