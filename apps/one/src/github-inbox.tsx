import { inboxActions } from './inbox-action'
import type { AgentSession, NotificationThread, WakuClient } from '@waku/client'
import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useSyncExternalStore,
  type ReactNode,
} from 'react'
import { createGithubInboxStore, unreadNotificationSubjects } from './github-inbox-store'
import { createGithubInboxAlerts } from './github-inbox-alerts-core'
import { pullRequestNotificationKey } from './github-notification-key'
export { unreadNotificationSubjects } from './github-inbox-store'
export { pullRequestNotificationKey } from './github-notification-key'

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

export const InboxActions = createContext<{
  client: WakuClient
  actions: ReturnType<typeof inboxActions>
} | null>(null)
export const InboxEnabled = createContext(false)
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
  deliverAlert,
  tasks,
  children,
}: {
  client: WakuClient | null
  enabled: boolean
  tasks: () => readonly AgentSession[]
  deliverAlert: (thread: NotificationThread, current: () => boolean) => Promise<void>
  children: ReactNode
}) {
  const service = useMemo(() => {
    if (!client) return null
    let store: ReturnType<typeof createGithubInboxStore>
    const alerts = createGithubInboxAlerts(deliverAlert, (thread) =>
      store
        .getSnapshot()
        .threads.some(
          (candidate) =>
            candidate.id === thread.id &&
            candidate.updatedAt === thread.updatedAt &&
            candidate.unread,
        ),
    )
    store = createGithubInboxStore(client, (threads) => alerts.observe(threads))
    return {
      store,
      alerts,
      inbox: { client, actions: inboxActions(client, tasks, () => store.getSnapshot().threads) },
    }
  }, [client, deliverAlert, tasks])
  useEffect(() => {
    if (!service || !enabled) return
    service.alerts.start()
    service.store.start()
    return () => {
      service.inbox.actions.clear()
      service.alerts.stop()
      service.store.stop()
    }
  }, [service, enabled])
  return (
    <InboxStore.Provider value={enabled ? (service?.store ?? null) : null}>
      <InboxActions.Provider value={enabled ? (service?.inbox ?? null) : null}>
        <InboxEnabled.Provider value={enabled}>{children}</InboxEnabled.Provider>
      </InboxActions.Provider>
    </InboxStore.Provider>
  )
}
