import type { WakuClient } from '@waku/client'
import type { InboxDetail } from './github-inbox-detail-data'

type State = { draft: string; posting: boolean; error: string | null }

/** Keep drafts and in-flight posts alive while their detail view is closed. */
export function createGithubCommentStore() {
  let state: State = { draft: '', posting: false, error: null }
  const listeners = new Set<() => void>()
  function update(next: Partial<State>) {
    state = { ...state, ...next }
    for (const listener of listeners) listener()
  }
  return {
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    getSnapshot() {
      return state
    },
    edit(draft: string) {
      update({ draft })
    },
    async post(
      client: WakuClient,
      item: InboxDetail,
      repo: string,
      current: () => boolean,
    ): Promise<boolean> {
      const body = state.draft.trim()
      if (!body || state.posting || !current()) return false
      update({ posting: true, error: null })
      try {
        const response = await client.request(
          {
            type: 'workspace',
            operation: {
              type: 'resolveGitHubRepo',
              cwd: item.cwd,
            },
          },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        const result = response.type === 'workspace' ? response.result : null
        if (
          !current() ||
          result?.type !== 'gitHubRepo' ||
          !result.repo ||
          `${result.repo.owner}/${result.repo.name}`.toLowerCase() !== repo.toLowerCase()
        ) {
          update({ posting: false, error: 'The project no longer matches this GitHub item.' })
          return false
        }
      } catch {
        update({ posting: false, error: 'Could not check the project before posting.' })
        return false
      }
      try {
        const response = await client.request(
          {
            type: 'workspace',
            operation: {
              type: 'postWorkItemComment',
              cwd: item.cwd,
              kind: item.kind,
              number: item.detail.summary.number,
              body,
            },
          },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        if (response.type !== 'workspace' || response.result.type !== 'ack')
          throw new Error('Comment was not confirmed.')
        update({ draft: state.draft.trim() === body ? '' : state.draft, posting: false })
        return true
      } catch {
        update({
          posting: false,
          error: 'Could not confirm the comment was posted. Check GitHub before retrying.',
        })
        return false
      }
    },
  }
}

const stores = new Map<string, ReturnType<typeof createGithubCommentStore>>()
export function githubCommentStore(owner: string, item: InboxDetail) {
  const key = JSON.stringify([
    owner,
    item.projectId,
    item.cwd,
    item.kind,
    item.detail.summary.number,
  ])
  let store = stores.get(key)
  if (store) stores.delete(key)
  else store = createGithubCommentStore()
  stores.set(key, store)
  if (stores.size > 64) {
    for (const [oldKey, candidate] of stores) {
      const state = candidate.getSnapshot()
      if (!state.draft && !state.posting && oldKey !== key) stores.delete(oldKey)
      if (stores.size <= 64) break
    }
  }
  return store
}
