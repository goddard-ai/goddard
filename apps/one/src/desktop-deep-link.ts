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

type DraftDestination = { store: object; projectId?: string }
export type DesktopLink = NonNullable<ReturnType<typeof desktopDeepLink>> & {
  expectedDraft?: DraftDestination | null
}

// Navigation can be superseded. A draft uses the preceding selection, so never
// coalesce across a new-task command or discard a prompt.
export function enqueueDesktopLink(
  pending: DesktopLink[],
  link: DesktopLink,
  destination?: DraftDestination,
) {
  // Capture selection before earlier links or draft loading can delay delivery.
  // A preceding task lookup replaces this provisional destination on completion.
  if (link.kind === 'new-task' && link.prompt && destination)
    return [...pending, { ...link, expectedDraft: destination }]
  return link.kind === 'task' && link.taskId && pending.at(-1)?.kind === 'task'
    ? [...pending.slice(0, -1), link]
    : [...pending, link]
}

// A prompt queued behind a task lookup must not fall back to the previously
// selected checkout if that lookup fails or the destination disappears.
export function finishDesktopLink(
  pending: DesktopLink[],
  completed: DesktopLink,
  opened?: DraftDestination,
) {
  if (pending[0] !== completed) return pending
  const next = pending.slice(1)
  // Creating a projectless draft gives the original selection a new project
  // ID. Carry only prompts for that selection to the new draft.
  if (completed.kind === 'task' || opened) {
    const previous = completed.expectedDraft
    for (let i = 0; i < next.length; i++) {
      const link = next[i]
      if (link.kind === 'task') break
      if (!link.prompt) continue
      const expected = link.expectedDraft
      const sameSelection = expected && previous &&
        expected.store === previous.store && expected.projectId === previous.projectId
      if (completed.kind === 'task' || sameSelection)
        next[i] = { ...link, expectedDraft: opened ?? null }
    }
  }
  return next
}

// Cold-launch links can arrive before the catalog supplies a selection.
export function bindWaitingPrompts(pending: DesktopLink[], destination: DraftDestination) {
  const next = pending.slice()
  for (let i = 0; i < next.length; i++) {
    const link = next[i]
    if (link.kind === 'task') break
    if (link.prompt && link.expectedDraft === undefined)
      next[i] = { ...link, expectedDraft: destination }
  }
  return next
}

export function linkedDraftReadiness(
  destination: DraftDestination,
  status: ReturnType<typeof createComposerDraftStore>['status'],
  expected?: DraftDestination | null,
) {
  if (expected === null) return 'unavailable'
  if (expected && (expected.store !== destination.store || expected.projectId !== destination.projectId))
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

// The macOS LinkingManager retains its first Apple event. Keep the lookup
// and both sources of live URLs together across workspace effect remounts.
export function createDesktopLinkListener() {
  let phase: 'idle' | 'starting' | 'ready' = 'idle'
  const workspaces: { receive: (url: string) => void; wasFocused: boolean }[] = []
  let appListening = false
  let unsubscribe: (() => void) | undefined
  let firstNative: string | undefined
  const pending: string[] = []

  function openURL(url?: string) {
    if (!url) return
    pending.push(url)
    drain()
  }

  // Opening a URL can take focus away from the app before delivery.
  // Keep focus order until a workspace closes, even while the app is inactive.
  function focus(handler: (url: string) => void) {
    const index = workspaces.findLastIndex((workspace) => workspace.receive === handler)
    if (index < 0) return
    const [workspace] = workspaces.splice(index, 1)
    workspace.wasFocused = true
    workspaces.push(workspace)
  }

  function destination() {
    return workspaces.findLast((workspace) => workspace.wasFocused) ?? workspaces.at(-1)
  }

  function drain() {
    if (phase !== 'ready') return
    while (workspaces.length && pending.length) destination()!.receive(pending.shift()!)
  }

  function ready(initial: string | null) {
    // A live Apple event can also be returned by initialURL. Suppress only
    // that launch copy, preserving intentional repeated opens of a prompt.
    if (initial && initial !== firstNative && initial !== pending[0]) pending.unshift(initial)
    firstNative = undefined
    phase = 'ready'
    drain()
  }

  function subscribeNative(links: NativeLinks) {
    try {
      unsubscribe ??= links.subscribe((url) => {
        if (phase !== 'ready') firstNative ??= url
        openURL(url)
      })
    } catch {
      // One's desktop openURL callback works independently of LinkingManager.
      // Retry the native subscription on the next workspace mount.
    }
  }

  // LinkingManager retains only the first URL. Subscribe before the first
  // workspace mounts and keep receiving events between windows. Defer the
  // initial URL lookup until mount so native startup can finish first.
  function start(links: NativeLinks) {
    appListening = true
    subscribeNative(links)
  }

  function listen(links: NativeLinks, handler: (url: string) => void) {
    // Before the first focus event, prefer the newest mounted workspace.
    const workspace = { receive: handler, wasFocused: false }
    workspaces.push(workspace)
    subscribeNative(links)
    if (phase === 'idle') {
      phase = 'starting'
      try {
        void links.initialURL().then(ready, () => ready(null))
      } catch {
        // The macOS adapter can throw before it returns a promise.
        ready(null)
      }
    } else if (phase === 'ready') {
      drain()
    }
    return () => {
      const index = workspaces.indexOf(workspace)
      if (index < 0) return
      workspaces.splice(index, 1)
      if (!appListening && !workspaces.length) {
        unsubscribe?.()
        unsubscribe = undefined
      }
    }
  }

  // One stores app callbacks in a Set and deletes them by identity on cleanup.
  // Each mount needs its own callback, but only the top workspace should enqueue.
  function desktopCallback(handler: (url: string) => void) {
    return (url?: string) => {
      if (destination()?.receive === handler) openURL(url)
    }
  }

  return { start, listen, focus, openURL, desktopCallback }
}

export const desktopLinks = createDesktopLinkListener()

type LocalTaskOpener = (
  link: { taskId?: string; messageId?: string },
  signal?: AbortSignal,
) => Promise<DraftDestination | undefined>

export type LocalTaskUpdate = (
  sessions: readonly { id: string }[],
  open: LocalTaskOpener,
) => void

// A first SSH bootstrap can outlast the daemon's five-second handshake.
// Only in-flight connections can extend the wait. An existing host may also
// publish the linked task during that window, without a new login or retry.
export async function waitForLinkedTask(
  remotes: RemoteWorkspace['remotes'],
  taskId: string,
  signal?: AbortSignal,
  localUpdates?: Set<LocalTaskUpdate>,
) {
  const { hosts } = remotes.state
  const ids = Object.keys(hosts)
  const pending = new Set(ids.filter((id) => hosts[id]?.phase === 'connecting'))
  if (!pending.size || signal?.aborted) return
  // The caller already checked these catalogs. Scan only replacements.
  const watched = ids.map((id) => ({
    id,
    identity: remotes.identityFor(id),
    catalog: hosts[id]?.phase === 'connected' ? hosts[id]?.catalog : null,
  }))
  let local: LocalTaskOpener | undefined
  await new Promise<void>((resolve) => {
    // The original workspace callback still sees the catalog from before
    // the wait. Return the new callback for the caller's navigation checks.
    const updated: LocalTaskUpdate = (sessions, open) => {
      if (!sessions.some((task) => task.id === taskId)) return
      local = open
      finish()
    }
    function finish() {
      localUpdates?.delete(updated)
      signal?.removeEventListener('abort', finish)
      unsubscribe()
      clearTimeout(timeout)
      resolve()
    }
    const unsubscribe = subscribe(remotes.state, () => {
      for (const owner of watched) {
        const host = hosts[owner.id]
        if (!host || remotes.identityFor(owner.id) !== owner.identity) {
          pending.delete(owner.id)
          continue
        }
        if (host.phase === 'connecting') continue
        pending.delete(owner.id)
        if (host.phase !== 'connected' || host.catalog === owner.catalog) continue
        owner.catalog = host.catalog
        if (host.catalog?.sessions.some((task) => task.id === taskId)) {
          finish()
          return
        }
      }
      if (!pending.size) finish()
    })
    // Bound queue stalls if the transport itself hangs.
    const timeout = setTimeout(finish, 120_000)
    localUpdates?.add(updated)
    signal?.addEventListener('abort', finish)
  })
  return local
}
