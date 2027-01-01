import type { AgentSession, WakuClient } from '@waku/client'
import type { GitTabDraft } from './panel-tabs'
import type { ReviewedPatch } from './git-reviewed-patch'
import { inspectGitRoot } from './git-file-content'
import { gitPanelFor, pendingGitOperation } from './git-operation'

export type TerminalGitDraft = {
  current: GitTabDraft | null
  reviews: { current: readonly ReviewedPatch[] }
}

// One open panel in one pane. A cd temporarily unmounts Git while the
// daemon resolves the directory. Never carry text or reviews to a new root.
export function createTerminalGitDraft() {
  let saved: { key: string; draft: TerminalGitDraft } | null = null
  return {
    resolve(target: { daemon: string; cwd: string }, root: string | null) {
      const key = JSON.stringify([target.daemon, target.cwd, root])
      if (saved?.key !== key) saved = { key, draft: { current: null, reviews: { current: [] } } }
      return saved.draft
    },
    clear() {
      saved = null
    },
  }
}

export type TerminalGitRoot = {
  client: WakuClient
  scope: string
  root: string | null
  current: () => boolean
  refreshRoot: () => Promise<boolean>
  verifyRoot: () => Promise<boolean>
}

// Resolve on the terminal's daemon, including for SSH. A reconnect can
// replace the worktree behind an unchanged pane and shell directory.
export function watchTerminalGitRoot(
  client: WakuClient,
  scope: string,
  directory: string,
  publish: (value: TerminalGitRoot | null) => void,
) {
  let generation = 0
  let scan = 0
  let connected = false
  let active: TerminalGitRoot | null = null

  async function refresh() {
    if (!connected || !client.connected) return false
    const request = ++scan
    let root: string | null
    try {
      root = await inspectGitRoot(client, directory)
    } catch (cause) {
      if (request !== scan) return false
      throw cause
    }
    if (request !== scan || !connected || !client.connected) return false
    // An ordinary command only changes status. Keep the panel and its draft.
    if (active?.root === root) return true
    const visit = ++generation
    const current = () => visit === generation && client.connected
    const refreshRoot = async () => current() && (await refresh()) && current()
    // Never retarget an action that started before a nested git init.
    const verifyRoot = async () => (await refreshRoot()) && root !== null
    active = { client, scope, root, current, refreshRoot, verifyRoot }
    publish(active)
    return false
  }

  const unsubscribe = client.subscribeConnectionState((state) => {
    generation++
    scan++
    connected = state === 'connected'
    active = null
    publish(null)
    if (connected)
      void refresh().catch(() => {
        // Retry on the next shell completion. No target is authorized yet.
      })
  })
  function stop() {
    generation++
    scan++
    connected = false
    unsubscribe()
  }
  return { stop, refresh }
}

// Task panels key Git operations by host and project, including linked
// worktrees outside the project directory. Never guess from a path prefix.
export function remoteTerminalGitDaemon(
  hostId: string,
  root: string,
  catalog: {
    projects: readonly { id: string; path: string }[]
    sessions: readonly Pick<AgentSession, 'project_id' | 'workspace'>[]
  },
) {
  const projects = new Set(catalog.projects.filter((p) => p.path === root).map((p) => p.id))
  for (const task of catalog.sessions) {
    const tree = task.workspace
    if (tree?.kind === 'worktree' && !tree.adoptedBy && tree.path === root)
      projects.add(task.project_id)
  }
  if (!projects.size) return undefined
  const [id] = projects
  if (projects.size !== 1 || !catalog.projects.some((p) => p.id === id && p.path)) return null
  return JSON.stringify(['remote', hostId, id])
}

function pendingReceipt(storage: Pick<Storage, 'getItem'>, key: string) {
  return (
    storage.getItem('goddard.one.pending-commit:' + key) !== null ||
    storage.getItem('goddard.one.pending-sync:' + key) !== null ||
    storage.getItem('goddard.one.legacy-landing:' + key) !== null
  )
}

// Older standalone SSH operations have a transport-specific journal.
// Do not silently move a receipt or allow it to bypass a busy task panel.
export function terminalGitTarget(
  storage: Pick<Storage, 'getItem'>,
  standalone: string,
  directory: string,
  root: string,
  project?: string,
  ownedCheckout?: string,
) {
  const cwd = terminalGitDirectory(storage, standalone, directory, root, ownedCheckout)
  if (!cwd) return null
  if (!project) return { daemon: standalone, cwd }
  const old = JSON.stringify([standalone, cwd])
  const checkout = JSON.stringify([project, root])
  if (old !== ownedCheckout && pendingGitOperation(old)) return null
  if (checkout !== ownedCheckout && pendingGitOperation(checkout)) return null
  if (pendingReceipt(storage, old)) {
    if (gitPanelFor(checkout) || pendingReceipt(storage, checkout)) return null
    return { daemon: standalone, cwd }
  }
  return { daemon: project, cwd: root }
}

// Older terminal commands journaled the shell directory. Finish recovery
// there before starting new work at the shared repository root.
export function terminalGitDirectory(
  storage: Pick<Storage, 'getItem'>,
  daemon: string,
  directory: string,
  root: string,
  ownedCheckout?: string,
) {
  if (directory === root) return root
  const nested = JSON.stringify([daemon, directory])
  const checkout = JSON.stringify([daemon, root])
  if (nested !== ownedCheckout && pendingGitOperation(nested)) return null
  if (!pendingReceipt(storage, nested)) return root
  if (pendingGitOperation(checkout) || gitPanelFor(checkout) || pendingReceipt(storage, checkout))
    return null
  return directory
}

// A legacy receipt can temporarily select a different directory or SSH owner.
// Recheck after the daemon probe, ignoring only this action's own operation lock.
export function bindTerminalGit(
  storage: Pick<Storage, 'getItem'>,
  standalone: string,
  directory: string,
  visit: Pick<TerminalGitRoot, 'root' | 'verifyRoot'>,
  project?: string,
) {
  const { root } = visit
  if (!root)
    return {
      daemon: standalone,
      cwd: directory,
      verifyRoot: visit.verifyRoot,
      recovered: undefined,
    }
  const resolve = (owned?: string) =>
    terminalGitTarget(storage, standalone, directory, root, project, owned)
  const target = resolve()
  if (!target) return null
  const checkout = JSON.stringify([target.daemon, target.cwd])
  const legacy = target.cwd !== root || target.daemon !== (project ?? standalone)
  return {
    ...target,
    async verifyRoot() {
      if (!(await visit.verifyRoot())) return false
      const latest = resolve(checkout)
      return latest?.daemon === target.daemon && latest.cwd === target.cwd
    },
    recovered: legacy ? () => !pendingReceipt(storage, checkout) : undefined,
  }
}
