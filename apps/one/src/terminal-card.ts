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
export type TerminalRepository = { root: string; name: string | null }
export type TerminalPackageInfo = { name: string | null; shell: string | null; home: string | null }

/** Match the desktop's abbreviated home and whole-component path folding. */
export function terminalFallbackLocation(cwd: string, shell: string | null, home: string | null) {
  const normalizedHome = home?.replace(/\/+$/, '') || (home === '/' ? '/' : null)
  const path =
    normalizedHome && cwd === normalizedHome
      ? '~'
      : normalizedHome && cwd.startsWith(normalizedHome === '/' ? '/' : normalizedHome + '/')
        ? '~' + (normalizedHome === '/' ? cwd : cwd.slice(normalizedHome.length))
        : cwd
  const prefix = shell?.trim() || ''
  const budget = Math.max(0, 32 - (prefix ? Array.from(prefix).length + 1 : 0))
  const parts = path.split('/').filter(Boolean)
  let shortened = path
  if (Array.from(path).length > budget && parts.length > 1) {
    shortened = '…/' + parts.at(-1)
    for (let dropped = 1; dropped < parts.length; dropped++) {
      const candidate = '…/' + parts.slice(dropped).join('/')
      if (Array.from(candidate).length <= budget) {
        shortened = candidate
        break
      }
    }
  }
  return prefix ? `${prefix} ${shortened}` : shortened
}

/** Resolve the nearest package on the same daemon that owns the terminal. */
export function watchTerminalPackage(
  client: WakuClient,
  cwd: string,
  publish: (info: TerminalPackageInfo | null) => void,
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
        operation: { type: 'inspectTerminalPackage', cwd },
      })
      .then((response) => {
        if (stopped || current !== generation || !client.connected) return
        if (response.type === 'workspace' && response.result.type === 'terminalPackage')
          publish({
            name: response.result.name,
            shell: response.result.shell ?? null,
            home: response.result.home ?? null,
          })
      })
      .catch(() => {
        // Older daemons do not know this optional workspace operation.
      })
  })
  return () => {
    stopped = true
    generation++
    unsubscribe()
  }
}

function worktreeName(root: string) {
  const parts = root.split('/').filter(Boolean)
  const leaf = parts.at(-1)
  if (!leaf) return null
  const managed = parts.length >= 4 && parts.at(-4) === 'worktrees' && parts.at(-3) === leaf
  return (managed ? parts.at(-2) : leaf)?.trim() || null
}

/** Refresh the repository and worktree label on every daemon connection. */
export function watchTerminalRepository(
  client: WakuClient,
  cwd: string,
  publish: (repository: TerminalRepository | null) => void,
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
      .then(async (response) => {
        if (stopped || current !== generation || !client.connected) return
        if (response.type !== 'workspace' || response.result.type !== 'branchMetadata') return
        const metadata = response.result.snapshot
        if (!metadata) return
        const fallback = metadata.current?.trim() || null
        publish({ root: metadata.repository, name: fallback })
        try {
          const listing = await client.request({
            type: 'workspace',
            operation: { type: 'listWorktrees', cwd, skip_status: true },
          })
          if (stopped || current !== generation || !client.connected) return
          if (listing.type !== 'workspace' || listing.result.type !== 'repoWorktrees') return
          const root = metadata.repository.replace(/\/+$/, '') || '/'
          const entry = listing.result.entries?.find(
            (item) => (item.path.replace(/\/+$/, '') || '/') === root,
          )
          if (entry && !entry.isMain)
            publish({ root: metadata.repository, name: worktreeName(root) ?? fallback })
        } catch {
          // Older daemons may not support listing worktrees; retain the branch label.
        }
      })
      .catch(() => {})
  })
  return () => {
    stopped = true
    generation++
    unsubscribe()
  }
}
