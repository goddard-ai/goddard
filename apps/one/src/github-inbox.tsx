import type { NotificationThread, WakuClient } from '@waku/client'
import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useSyncExternalStore,
  type ReactNode,
} from 'react'
import { createGithubInboxStore, unreadNotificationSubjects } from './github-inbox-store'
export { unreadNotificationSubjects } from './github-inbox-store'

/** Match the desktop inbox's host-independent owner/repository and PR number key. */
export function pullRequestNotificationKey(url: string): string | null {
  const match = /^[^:]+:\/\/[^/]+\/([^/]+)\/([^/]+)\/pull\/(\d+)(?:[/?#]|$)/.exec(url)
  if (!match) return null
  const number = Number(match[3])
  if (!Number.isSafeInteger(number)) return null
  return `${match[1]!.toLowerCase()}/${match[2]!.toLowerCase()}#${number}`
}

export function usePullRequestUnread(urls: readonly string[] | undefined): boolean {
  const { snapshot } = useGithubInbox()
  const subjects = snapshot.subjects
  return (
    urls?.some((url) => {
      const key = pullRequestNotificationKey(url)
      return key !== null && subjects.has(key)
    }) ?? false
  )
}

const InboxStore = createContext<ReturnType<typeof createGithubInboxStore> | null>(null)

export function useGithubInbox() {
  const store = useContext(InboxStore)
  const snapshot = useSyncExternalStore(
    store?.subscribe ?? emptySubscribe,
    store?.getSnapshot ?? emptySnapshot,
  )
  return { store, snapshot }
}

const emptySubscribe = () => () => {}
const emptyInbox = {
  threads: [],
  subjects: new Set<string>(),
  availability: null,
  loaded: false,
  showRead: false,
  mutating: false,
  error: null,
} as const
const emptySnapshot = () => emptyInbox

/** Compatibility adapter for consumers that only need unread subjects. */
export function startGithubInboxPolling(
  client: WakuClient,
  publish: (subjects: ReadonlySet<string>) => void,
) {
  const store = createGithubInboxStore(client)
  const unsubscribe = store.subscribe(() => {
    const snapshot = store.getSnapshot()
    if (snapshot.loaded) publish(unreadNotificationSubjects(snapshot.threads))
  })
  store.start()
  return () => {
    unsubscribe()
    store.stop()
  }
}

export function GithubInboxProvider({
  client,
  enabled,
  children,
}: {
  client: WakuClient | null
  enabled: boolean
  children: ReactNode
}) {
  const store = useMemo(() => (client ? createGithubInboxStore(client) : null), [client])
  useEffect(() => {
    if (!store || !enabled) return
    store.start()
    return () => store.stop()
  }, [store, enabled])
  return <InboxStore.Provider value={enabled ? store : null}>{children}</InboxStore.Provider>
}
