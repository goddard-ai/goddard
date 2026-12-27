import type { WakuClient } from '@waku/client'
import { openGitFile, writeGitFile, type GitFileTarget } from './git-file-content'

type State = {
  root: string | null
  origin: 'worktree' | 'head' | 'base' | 'linked' | null
  base: string | null
  text: string
  loading: boolean
  saving: boolean
  uncertain: boolean
  submitted: string | null
  observed: string | null
  error: string | null
}

/** Holds unsaved file text across panel and task navigation for this app session. */
export function createGitFileEditor(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  pendingChanged?: (pending: boolean) => void,
) {
  let currentClient = client
  let loadGeneration = 0
  let reading = false
  let connectionGeneration = 0
  let unsubscribeConnection: (() => void) | undefined
  let watching = false
  let state: State = {
    root: null,
    origin: null,
    base: null,
    text: '',
    loading: true,
    saving: false,
    uncertain: false,
    submitted: null,
    observed: null,
    error: null,
  }
  const listeners = new Set<() => void>()
  let pending = false
  function update(patch: Partial<State>) {
    state = { ...state, ...patch }
    const next =
      state.saving || state.uncertain || (state.base !== null && state.text !== state.base)
    if (pending !== next) {
      pending = next
      pendingChanged?.(pending)
    }
    for (const listener of listeners) listener()
  }
  function cancelRefresh() {
    if (state.base === null || !reading) return
    loadGeneration++
    reading = false
  }
  function watchConnection() {
    if (typeof currentClient.subscribeConnectionState !== 'function') return
    let reconnecting = false
    unsubscribeConnection = currentClient.subscribeConnectionState((status) => {
      if (status === 'connected') {
        if (reconnecting && target.source === 'worktree') void reloadIfClean()
        reconnecting = false
        return
      }
      reconnecting = true
      cancelRefresh()
      connectionGeneration++
      if (state.observed !== null) update({ observed: null })
    })
  }
  async function load() {
    const generation = ++loadGeneration
    reading = true
    // A refresh must leave the mounted editor, selection and save shortcut intact.
    if (state.base === null) update({ loading: true, error: null })
    try {
      const file = await openGitFile(currentClient, cwd, target)
      if (generation !== loadGeneration) return
      if (state.root !== null && state.root !== file.root)
        throw new Error('The checkout changed. Reopen the file before saving.')
      if (state.base === file.content && state.origin === file.origin && !state.error) return
      update({
        root: file.root,
        origin: file.origin,
        base: file.content,
        text: file.content,
        loading: false,
        error: null,
      })
    } catch (cause) {
      if (generation !== loadGeneration) return
      update({
        loading: false,
        error: cause instanceof Error ? cause.message : 'Could not load the file.',
      })
    } finally {
      if (generation === loadGeneration) reading = false
    }
  }
  function reloadIfClean() {
    if (!pending && !reading && !state.loading) return load()
  }
  return {
    getSnapshot: () => state,
    hasSubscribers: () => listeners.size > 0,
    hasPendingChanges: () => pending,
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    setClient(next: WakuClient) {
      if (currentClient === next) return
      unsubscribeConnection?.()
      unsubscribeConnection = undefined
      currentClient = next
      cancelRefresh()
      connectionGeneration++
      if (state.observed !== null) update({ observed: null })
      if (watching) watchConnection()
      if (state.base === null) void load()
      else if (target.source === 'worktree') void reloadIfClean()
    },
    dispose() {
      cancelRefresh()
      unsubscribeConnection?.()
      unsubscribeConnection = undefined
      watching = false
    },
    start() {
      if (!watching) {
        watching = true
        watchConnection()
      }
      if (loadGeneration === 0) void load()
    },
    reloadIfClean,
    retryLoad() {
      if (state.base === null && !state.loading) void load()
    },
    edit(text: string) {
      if (state.base === null || target.source !== 'worktree' || state.text === text) return
      // Even a completed save can become clean again before a stale read returns.
      cancelRefresh()
      update({ text })
    },
    async save() {
      if (state.loading || state.saving || state.uncertain || state.base === null || !state.root)
        return
      const { base, root, text } = state
      if (text === base) return
      const origin = currentClient
      const connection = connectionGeneration
      let dispatched = false
      update({ saving: true, error: null })
      try {
        await writeGitFile(origin, cwd, target, root, base, text, () => {
          if (currentClient !== origin || connectionGeneration !== connection)
            throw new Error('The daemon connection changed.')
          dispatched = true
        })
        if (currentClient !== origin || connectionGeneration !== connection)
          throw new Error('The daemon connection changed.')
        update({ base: text, saving: false, submitted: null, observed: null })
      } catch (cause) {
        update({
          saving: false,
          uncertain: dispatched,
          submitted: dispatched ? text : null,
          observed: null,
          error: cause instanceof Error ? cause.message : 'Could not save the file.',
        })
      }
    },
    async reconcile() {
      if (!state.uncertain || state.saving || !state.root || state.submitted === null) return
      const { root, base, submitted } = state
      const origin = currentClient
      const connection = connectionGeneration
      update({ saving: true, error: null })
      try {
        const current = await openGitFile(origin, cwd, target)
        if (currentClient !== origin || connectionGeneration !== connection)
          throw new Error('The daemon connection changed.')
        if (current.root !== root)
          throw new Error('The checkout changed. Your edits have been kept.')
        if (current.content !== submitted && current.content !== base)
          throw new Error(
            'The file changed on disk. Your edits have been kept; inspect the file before continuing.',
          )
        update({ observed: current.content, saving: false })
      } catch (cause) {
        update({
          saving: false,
          error: cause instanceof Error ? cause.message : 'Could not check the file.',
        })
      }
    },
    acknowledge() {
      if (!state.uncertain || state.saving || state.observed === null) return
      update({ base: state.observed, uncertain: false, submitted: null, observed: null })
    },
  }
}
