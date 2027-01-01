import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { proxy } from 'onyxia/valtio'

type Directory = { path: string; parent: string | null; entries: WorkingTreeEntry[] }
type BrowserState = {
  entered: string
  directory: Directory | null
  error: string | null
  loading: boolean
  saving: boolean
}

export function createProjectBrowser(client: WakuClient) {
  const state = proxy<BrowserState>({
    entered: '',
    directory: null,
    error: null,
    loading: false,
    saving: false,
  })
  let generation = 0
  let connected = false

  function edit(value: string) {
    if (!connected || state.saving || value === state.entered) return
    // A pending browse no longer owns the input once the user types.
    generation++
    state.loading = false
    state.error = null
    state.entered = value
  }

  async function browse(path: string | null) {
    if (!connected || state.saving) return
    const request = ++generation
    state.loading = true
    state.error = null
    state.entered = path ?? ''
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: 'browseDirectory', path },
      })
      if (generation !== request) return
      if (response.type !== 'workspace' || response.result.type !== 'directory')
        throw new Error('Could not browse this folder.')
      state.directory = response.result
      state.entered = response.result.path
    } catch (cause) {
      if (generation !== request) return
      state.directory = null
      state.error = cause instanceof Error ? cause.message : 'Could not browse this folder.'
    } finally {
      if (generation === request) state.loading = false
    }
  }

  function listen() {
    const stop = client.subscribeConnectionState((status) => {
      generation++
      connected = status === 'connected'
      state.directory = null
      state.entered = ''
      state.saving = state.loading = false
      state.error = null
      if (connected) void browse(null)
    })
    return () => {
      connected = false
      generation++
      stop()
    }
  }

  async function open<T>(select: (path: string, current: () => boolean) => Promise<T>) {
    if (!connected || state.loading || state.saving || state.directory?.path !== state.entered)
      return
    const request = ++generation
    state.saving = true
    state.error = null
    const current = () => generation === request && client.connected
    try {
      const result = await select(state.entered, current)
      if (current()) return result
    } catch (cause) {
      if (current()) state.error = cause instanceof Error ? cause.message : 'Could not add project.'
    } finally {
      if (current()) state.saving = false
    }
  }

  return { state, listen, edit, browse, open }
}
