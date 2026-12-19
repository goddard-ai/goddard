import { useEffect, useState } from 'react'
import type { createRemoteDaemons } from './remote-daemons'
import type { TreeState, WorkspaceTreeState } from './workspace-tree-state'

type Entry = TreeState & { root: string }

function key(scope: string, task: string) {
  return `goddard.one.files-tree.v1:${JSON.stringify([scope, task])}`
}

function entries(storage: Storage, storageKey: string): Entry[] {
  const raw = storage.getItem(storageKey)
  if (raw === null) return []
  const value: unknown = JSON.parse(raw)
  if (!Array.isArray(value) || value.length > 256) throw new Error('Invalid file tree state.')
  for (const entry of value) {
    if (
      !entry ||
      typeof entry !== 'object' ||
      typeof entry.root !== 'string' ||
      typeof entry.visible !== 'boolean' ||
      typeof entry.width !== 'number' ||
      !Number.isFinite(entry.width) ||
      !Array.isArray(entry.expanded) ||
      entry.expanded.length > 4096 ||
      !entry.expanded.every((path: unknown) => typeof path === 'string')
    )
      throw new Error('Invalid file tree state.')
  }
  return value as Entry[]
}

/** Restore and save outside rendering; private tasks remove their saved tree state. */
export function persistWorkspaceTree(
  tree: WorkspaceTreeState,
  storage: Storage,
  scope: string,
  task: string,
  root: string,
  privateTask: boolean,
) {
  const storageKey = key(scope, task)
  if (privateTask) {
    try {
      storage.removeItem(storageKey)
    } catch {}
    return () => {}
  }
  try {
    const saved = entries(storage, storageKey).find((entry) => entry.root === root)
    if (saved) tree.restore(saved)
  } catch {
    // Do not overwrite an unreadable or malformed preference.
    return () => {}
  }
  let timer: ReturnType<typeof setTimeout> | undefined
  let dirty = false
  const flush = () => {
    if (!dirty) return
    try {
      const saved = entries(storage, storageKey).filter((entry) => entry.root !== root)
      if (saved.length >= 256) saved.shift()
      const snapshot = tree.getSnapshot()
      saved.push({ root, ...snapshot, expanded: snapshot.expanded.slice(0, 4096) })
      storage.setItem(storageKey, JSON.stringify(saved))
      dirty = false
    } catch {
      // Keep the tree usable in memory when persistence is unavailable.
    }
  }
  const unsubscribe = tree.subscribe(() => {
    dirty = true
    if (timer !== undefined) clearTimeout(timer)
    timer = setTimeout(() => {
      timer = undefined
      flush()
    }, 250)
  })
  return () => {
    unsubscribe()
    if (timer !== undefined) clearTimeout(timer)
    flush()
  }
}

export function useWorkspaceTreePersistence(
  tree: WorkspaceTreeState,
  scope: string | null,
  task: string,
  root: string,
  privateTask: boolean,
) {
  useEffect(() => {
    if (!scope) return
    try {
      return persistWorkspaceTree(tree, globalThis.localStorage, scope, task, root, privateTask)
    } catch {
      // The current panel remains usable without local storage.
    }
  }, [tree, scope, task, root, privateTask])
}

/** Resolve a stable remote owner and retry transient scope failures. */
export function useRemoteTreeScope(
  remotes: ReturnType<typeof createRemoteDaemons> | null,
  hostId: string | null,
  identity: object | null,
) {
  const [saved, setSaved] = useState<{ identity: object; hostId: string; scope: string } | null>(null)
  useEffect(() => {
    if (!remotes || !hostId || !identity) return
    const remote = remotes
    const host = hostId
    const owner = identity
    let active = true
    let timer: ReturnType<typeof setTimeout> | undefined
    async function resolve() {
      try {
        const scope = await remote.terminalScopeFor(host, owner)
        if (!active || remote.identityFor(host) !== owner) return
        if (scope) {
          setSaved({ identity: owner, hostId: host, scope: JSON.stringify(['remote', scope]) })
          return
        }
      } catch {}
      if (active && remote.identityFor(host) === owner)
        timer = setTimeout(() => void resolve(), 5000)
    }
    void resolve()
    return () => {
      active = false
      if (timer !== undefined) clearTimeout(timer)
    }
  }, [remotes, hostId, identity])
  return saved?.identity === identity && saved.hostId === hostId ? saved.scope : null
}
