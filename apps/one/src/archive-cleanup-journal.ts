import type { AgentSession, ResponsePayload } from '@waku/client'
import { isProjectlessPath } from './projectless'
import { explicitlySwept } from './archive-cleanup'

export type CleanupEntry = {
  receipt: AgentSession
  projectPath: string
  retirement?: 'sweep'
  // Only the current dialog authorizes discarding changes. After a restart
  // the ordinary snapshot path preserves any subsequent edits.
  committedOnly?: boolean
  recovered?: boolean
}

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>

function eligible(
  task: AgentSession,
  projectPath: string,
  root: string | null,
  retirement?: 'sweep',
) {
  if (
    (retirement === 'sweep' ? !explicitlySwept(task) : task.archived_at == null) ||
    task.boss_managed ||
    task.friend_peer_id ||
    task.side_chat_of
  )
    return false
  const workspace = task.workspace
  if (workspace?.kind === 'worktree') return !workspace.borrowed && !workspace.adoptedBy
  if (retirement === 'sweep') return false
  return (
    (!workspace || workspace.kind === 'local') &&
    !!root &&
    isProjectlessPath(projectPath, root) &&
    projectPath !== root
  )
}

// Never deserialize paths or task data into a cleanup request. Rebuild it from
// the daemon catalog and require an exact match to the original receipt.
function identity({ receipt, projectPath, retirement }: CleanupEntry) {
  const workspace = receipt.workspace
  return JSON.stringify([
    receipt.id,
    receipt.project_id,
    projectPath,
    receipt.archived_at,
    receipt.metadata_revision,
    workspace?.kind ?? 'local',
    workspace?.kind === 'worktree' ? workspace.path : null,
    ...(retirement === 'sweep' ? ['sweep', receipt.dormant_at, receipt.updated_at] : []),
  ])
}

export function createArchiveCleanupJournal(storage: Storage | null, scope: string) {
  const prefix = 'goddard.one.archive-cleanup.v1:' + encodeURIComponent(scope) + ':'
  const pending = new Map<string, CleanupEntry>()
  const staged = new Map<string, CleanupEntry>()
  const durable = new Set<string>()
  function stage(entry: CleanupEntry, root: string | null) {
    const { receipt, projectPath } = entry
    if (!eligible(receipt, projectPath, root, entry.retirement)) return
    const id = receipt.id
    if (receipt.incognito || receipt.metadata_revision == null) {
      forget(id)
      staged.set(id, entry)
      return
    }
    pending.delete(id)
    staged.set(id, entry)
    if (!storage) return
    storage.setItem(prefix + id, identity(entry))
    durable.add(id)
  }

  function finishBatch() {
    for (const [id, entry] of staged) pending.set(id, entry)
    staged.clear()
  }

  function recover(catalog: Catalog) {
    if (!storage) return false
    let awaitingCatalog = false
    const sessions = new Map(catalog.sessions.map((task) => [task.id, task]))
    const projects = new Map(catalog.projects.map((project) => [project.id, project.path]))
    for (let i = storage.length - 1; i >= 0; i--) {
      const key = storage.key(i)
      if (!key?.startsWith(prefix)) continue
      const id = key.slice(prefix.length)
      if (pending.has(id) || staged.has(id)) continue
      const receipt = sessions.get(id)
      const projectPath = receipt && projects.get(receipt.project_id)
      const retirement = receipt?.archived_at == null ? ('sweep' as const) : undefined
      const saved = storage.getItem(key)
      // A different app instance can save a receipt after this catalog was
      // read. Keep it until a catalog at least as new can validate it.
      try {
        const identity = saved && JSON.parse(saved)
        if (
          Array.isArray(identity) &&
          identity[0] === id &&
          Number.isSafeInteger(identity[4]) &&
          identity[4] >= 0 &&
          (!receipt || (receipt.metadata_revision ?? 0) < identity[4])
        ) {
          awaitingCatalog = true
          continue
        }
      } catch {}
      if (
        receipt &&
        projectPath &&
        !receipt.incognito &&
        receipt.metadata_revision != null &&
        eligible(receipt, projectPath, catalog.projectlessRoot, retirement) &&
        saved === identity({ receipt, projectPath, retirement })
      ) {
        pending.set(id, { receipt, projectPath, retirement, recovered: true })
        durable.add(id)
      } else storage.removeItem(key)
    }
    return awaitingCatalog
  }

  // A connection loss after dispatch has an unknown outcome. Never replay
  // a removal against a directory recreated after that request.
  function consume(ids: readonly string[]) {
    if (!storage) {
      for (const id of ids) pending.delete(id)
      return
    }
    for (const id of ids) {
      if (!durable.has(id)) continue
      const entry = pending.get(id)
      if (!entry || storage.getItem(prefix + id) !== identity(entry))
        throw new Error('The archive cleanup request changed elsewhere.')
    }
    for (const id of ids) {
      if (!durable.has(id)) continue
      storage.removeItem(prefix + id)
      durable.delete(id)
    }
    for (const id of ids) pending.delete(id)
  }
  function forget(id: string) {
    const entry = staged.get(id) ?? pending.get(id)
    staged.delete(id)
    pending.delete(id)
    if (storage && durable.delete(id) && entry && storage.getItem(prefix + id) === identity(entry))
      storage.removeItem(prefix + id)
  }
  return {
    pending,
    stage,
    finishBatch,
    recover,
    consume,
    forget,
    isStaged: (id: string) => staged.has(id),
  }
}
