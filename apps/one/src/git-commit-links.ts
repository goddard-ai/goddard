import type { WakuClient } from '@waku/client'
import { watchGitCheckout } from './git-operation'

export function githubRemoteBase(origin: string | null) {
  if (!origin) return null
  const match =
    /^(?:(?:https?|ssh|git):\/\/(?:[^/@\s]+@)?github\.com(?::\d+)?\/|(?:[^/@:\s]+@)?github\.com:)([\w-]+)\/([\w.-]+)\/?$/i.exec(
      origin.trim(),
    )
  if (!match) return null
  const repo = match[2]!.replace(/\.git$/, '')
  if (!repo || repo === '.' || repo === '..') return null
  return 'https://github.com/' + match[1] + '/' + repo
}

export function commitIssueParts(text: string, base: string) {
  const parts: Array<string | { label: string; url: string }> = []
  let start = 0
  for (const match of text.matchAll(/(^|[^\w])#(\d+)(?!\w)/g)) {
    const number = match[2]!.replace(/^0+(?=\d)/, '')
    if (number.length > 20 || (number.length === 20 && number > '18446744073709551615')) continue
    const index = match.index + match[1]!.length
    if (index > start) parts.push(text.slice(start, index))
    parts.push({ label: '#' + match[2], url: base + '/issues/' + number })
    start = match.index + match[0].length
  }
  if (start < text.length) parts.push(text.slice(start))
  return parts
}

// Transcript references can resolve to an earlier worktree on a remote host.
// Only look up origin when the user opens that commit, never while rendering rows.
export async function commitGithubBase(client: WakuClient, cwd: string) {
  if (!client.connected) return null
  const visit = watchGitCheckout(client, () => client.connected)
  try {
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd, base: null },
    })
    if (!visit.current() || reply.type !== 'workspace' || reply.result.type !== 'gitPanel')
      return null
    return githubRemoteBase(reply.result.snapshot?.origin_url ?? null)
  } catch {
    // Missing origin metadata must not block the diff.
    return null
  } finally {
    visit.stop()
  }
}
