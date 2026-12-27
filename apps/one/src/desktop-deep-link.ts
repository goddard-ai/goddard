import { subscribe } from 'onyxia/valtio'
import type { createComposerDraftStore } from './composer-draft-store'
import type { RemoteWorkspace } from './remote-workspace-mount'
import { transcriptTaskLink } from './transcript-task-link'

export const previewLinkScheme = 'goddard-preview'

export function desktopDeepLink(target: string) {
  let url: URL
  try {
    url = new URL(target)
  } catch {
    return null
  }
  if (!['goddard:', `${previewLinkScheme}:`].includes(url.protocol)) return null
  if (url.hostname === 'task') {
    // URL encodes braces in the task path, so try the original spelling too.
    const raw = transcriptTaskLink(`goddard:${target.slice(target.indexOf(':') + 1)}`)
    const link = transcriptTaskLink(`goddard://task${url.pathname}${url.search}`)
    return {
      kind: 'task' as const,
      taskId: raw?.taskId ?? link?.taskId,
      messageId: raw?.messageId ?? link?.messageId,
    }
  }
  if (url.hostname === 'new-task') {
    const prompt = url.searchParams.get('prompt')
    return { kind: 'new-task' as const, prompt: prompt?.trim() ? prompt : undefined }
  }
  return null
}

type DesktopLink = NonNullable<ReturnType<typeof desktopDeepLink>>

// Navigation can be superseded. A draft uses the preceding selection, so never
// coalesce across a new-task command or discard a prompt.
export function enqueueDesktopLink(pending: DesktopLink[], link: DesktopLink) {
  return link.kind === 'task' && link.taskId && pending.at(-1)?.kind === 'task'
    ? [...pending.slice(0, -1), link]
    : [...pending, link]
}

type DraftDestination = { store: object; projectId?: string }

export function linkedDraftReadiness(
  waiting: DraftDestination | null,
  destination: DraftDestination,
  status: ReturnType<typeof createComposerDraftStore>['status'],
) {
  if (waiting && (waiting.store !== destination.store || waiting.projectId !== destination.projectId))
    return 'changed'
  if (status === 'error' || status === 'offline') return 'unavailable'
  return status === 'ready' || status === 'disabled' ? 'ready' : 'wait'
}

export function appendDeepLinkPrompt(existing: string, prompt: string) {
  return existing.trim() ? `${existing.trimEnd()}\n\n${prompt}` : prompt
}

type NativeLinks = {
  initialURL(): Promise<string | null>
  subscribe(receive: (url: string) => void): () => void
}

// macOS retains the first Apple event, even when it arrived after startup.
// Read it once per runtime so remounting the workspace never reopens a draft.
export function createDesktopLinkListener() {
  let initialized = false
  return (links: NativeLinks, receive: (url: string) => void) => {
    if (initialized) return links.subscribe(receive)

    let active = true
    const pending: string[] = []
    const unsubscribe = links.subscribe((url) => {
      if (initialized) receive(url)
      else pending.push(url)
    })
    function ready(initial: string | null) {
      if (!active) return
      initialized = true
      if (initial && initial !== pending[0]) receive(initial)
      for (const url of pending) receive(url)
      pending.length = 0
    }
    void links.initialURL().then(ready, () => ready(null))
    return () => {
      active = false
      unsubscribe()
    }
  }
}

export const listenForDesktopLinks = createDesktopLinkListener()

// A first SSH bootstrap can outlast the daemon's five-second handshake.
// Watch only the hosts already connecting, without starting retries or login prompts.
export async function waitForLinkedTask(
  remotes: RemoteWorkspace['remotes'],
  taskId: string,
  signal?: AbortSignal,
) {
  const { hosts } = remotes.state
  const pending = new Map(
    Object.keys(hosts)
      .filter((id) => hosts[id]?.phase === 'connecting')
      .map((id) => [id, remotes.identityFor(id)]),
  )
  if (!pending.size || signal?.aborted) return
  await new Promise<void>((resolve) => {
    function finish() {
      signal?.removeEventListener('abort', finish)
      unsubscribe()
      clearTimeout(timeout)
      resolve()
    }
    const unsubscribe = subscribe(remotes.state, () => {
      for (const [id, identity] of pending) {
        const host = hosts[id]
        if (host?.phase === 'connecting' && remotes.identityFor(id) === identity) continue
        pending.delete(id)
        if (host?.phase === 'connected' && host.catalog?.sessions.some((task) => task.id === taskId)) {
          finish()
          return
        }
      }
      if (!pending.size) finish()
    })
    // Bound queue stalls if the transport itself hangs.
    const timeout = setTimeout(finish, 120_000)
    signal?.addEventListener('abort', finish)
  })
}
