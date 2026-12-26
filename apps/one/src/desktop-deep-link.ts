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
