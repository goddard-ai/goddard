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
