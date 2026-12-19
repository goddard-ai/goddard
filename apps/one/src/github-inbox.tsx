import type { NotificationThread, WakuClient } from '@waku/client'
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'

const emptySubjects: ReadonlySet<string> = new Set()
const InboxSubjects = createContext<ReadonlySet<string>>(emptySubjects)

/** Match the desktop inbox's host-independent owner/repository and PR number key. */
export function pullRequestNotificationKey(url: string): string | null {
  const match = /^[^:]+:\/\/[^/]+\/([^/]+)\/([^/]+)\/pull\/(\d+)(?:[/?#]|$)/.exec(url)
  if (!match) return null
  const number = Number(match[3])
  if (!Number.isSafeInteger(number)) return null
  return `${match[1]!.toLowerCase()}/${match[2]!.toLowerCase()}#${number}`
}

export function unreadNotificationSubjects(
  threads: readonly NotificationThread[],
): ReadonlySet<string> {
  const subjects = new Set<string>()
  for (const thread of threads) {
    if (thread.unread && thread.number != null)
      subjects.add(`${thread.repo.toLowerCase()}#${thread.number}`)
  }
  return subjects
}

export function usePullRequestUnread(urls: readonly string[] | undefined): boolean {
  const subjects = useContext(InboxSubjects)
  return (
    urls?.some((url) => {
      const key = pullRequestNotificationKey(url)
      return key !== null && subjects.has(key)
    }) ?? false
  )
}

/** One local-daemon poll for the entire sidebar, respecting GitHub's cadence. */
export function startGithubInboxPolling(
  client: WakuClient,
  publish: (subjects: ReadonlySet<string>) => void,
) {
  let active = true
  let timer: ReturnType<typeof setTimeout> | undefined
  let etag: string | null = null
  let modified: string | null = null
  let interval = 60_000
  async function poll() {
    try {
      const response = await client.request(
        {
          type: 'workspace',
          operation: { type: 'listNotifications', all: false, etag, if_modified_since: modified },
        },
        undefined,
        undefined,
        { timeoutMs: 15000 },
      )
      if (!active) return
      if (response.type === 'workspace' && response.result.type === 'notifications') {
        const result = response.result.poll
        if (result.status !== 'unavailable') {
          const seconds = result.poll_interval_seconds
          interval = Math.min(600, Math.max(30, seconds ?? 60)) * 1000
          if (result.status === 'changed') {
            etag = result.etag ?? etag
            modified = result.last_modified ?? modified
            publish(unreadNotificationSubjects(result.threads))
          }
        }
      }
    } catch {
      // Keep the last successful page and retry on the established cadence.
    } finally {
      if (active) timer = setTimeout(poll, interval)
    }
  }
  void poll()
  return () => {
    active = false
    if (timer) clearTimeout(timer)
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
  const [snapshot, setSnapshot] = useState<{
    client: WakuClient
    subjects: ReadonlySet<string>
  } | null>(null)
  useEffect(() => {
    if (!client || !enabled) {
      setSnapshot(null)
      return
    }
    return startGithubInboxPolling(client, (subjects) => setSnapshot({ client, subjects }))
  }, [client, enabled])
  const subjects = enabled && snapshot?.client === client ? snapshot.subjects : emptySubjects
  return <InboxSubjects.Provider value={subjects}>{children}</InboxSubjects.Provider>
}
