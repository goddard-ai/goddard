import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown } from 'mdast-util-gfm'
import { gfm } from 'micromark-extension-gfm'
import type { CommitEntry, ReferenceContext, TranscriptWindow, WakuClient } from '@waku/client'
import { earlierTranscriptReference } from './file-finder-links'

const shaPattern = /\b[0-9a-f]{7,40}\b/gi
export const transcriptCommitScheme = 'goddard-commit:'
type Candidate = { sha: string; start: number; end: number; label: string }
type Node = {
  type: string
  value?: string
  children?: readonly Node[]
  position?: { start: { offset?: number }; end: { offset?: number } }
}

export function transcriptCommitCandidates(source: string): Candidate[] {
  if (!source.match(shaPattern)) return []
  const candidates: Candidate[] = []
  const tree = fromMarkdown(source, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] })
  function visit(node: Node) {
    if (['link', 'linkReference', 'image', 'imageReference', 'definition', 'html', 'code', 'math', 'inlineMath'].includes(node.type)) return
    if (node.type === 'text' || node.type === 'inlineCode') {
      const start = node.position?.start.offset
      const end = node.position?.end.offset
      if (start === undefined || end === undefined) return
      const label = source.slice(start, end)
      if (node.type === 'inlineCode') {
        if (/^[a-f\d]{7,40}$/i.test(node.value ?? ''))
          candidates.push({ sha: node.value!.toLowerCase(), start, end, label })
        return
      }
      const excluded = [...label.matchAll(/\b[a-f\d]+(?:-[a-f\d]+)+\b|\$[^$\n]+\$/gi)]
      for (const match of label.matchAll(shaPattern)) {
        const offset = match.index
        if (excluded.some((token) => offset >= token.index && offset < token.index + token[0].length))
          continue
        candidates.push({ sha: match[0].toLowerCase(), start: start + offset,
          end: start + offset + match[0].length, label: match[0] })
      }
    }
    node.children?.forEach(visit)
  }
  visit(tree)
  return candidates
}

export function transcriptCommitLinks(
  source: string,
  candidates: readonly Candidate[],
  known: ReadonlyMap<string, unknown>,
  offset = 0,
) {
  let cursor = 0
  const parts: string[] = []
  for (const { sha, start, end, label } of candidates) {
    if (start < offset || end > offset + source.length || !known.has(sha)) continue
    parts.push(source.slice(cursor, start - offset), `[${label}](${transcriptCommitScheme}${sha})`)
    cursor = end - offset
  }
  return parts.length ? parts.join('') + source.slice(cursor) : source
}

export async function transcriptCommitCheckout(
  client: WakuClient,
  cwd: string,
  context?: ReferenceContext,
  clipped?: { window: TranscriptWindow; turnId: string; current: () => boolean },
) {
  if (clipped) {
    context = await earlierTranscriptReference(client, clipped.window, clipped.turnId, clipped.current, context)
    if (!clipped.current()) throw new Error('The transcript changed during commit lookup.')
  }
  if (!context) return cwd
  const reply = await client.request({
    type: 'workspace', operation: { type: 'resolveReferenceWorkspace', context },
  })
  if (reply.type !== 'workspace' || reply.result.type !== 'referenceWorkspace')
    throw new Error('Could not resolve the commit workspace.')
  return reply.result.path
}

export async function readTranscriptCommit(client: WakuClient, cwd: string, sha: string) {
  if (!/^[a-f\d]{7,40}$/i.test(sha)) return null
  const result = await client.request({
    type: 'workspace', operation: { type: 'commitEntry', cwd, sha },
  })
  if (result.type !== 'workspace' || result.result.type !== 'commitEntry' ||
      !result.result.entry.sha.toLowerCase().startsWith(sha.toLowerCase())) return null
  return result.result.entry
}

// Bound lookups across mounted messages on each daemon. A row has at most
// two workers waiting, so a long message cannot queue every hash ahead of others.
type Pool = { active: number; waiting: Array<() => void> }
const pools = new WeakMap<WakuClient, Pool>()

async function lookupSlot(client: WakuClient) {
  let pool = pools.get(client)
  if (!pool) {
    pool = { active: 0, waiting: [] }
    pools.set(client, pool)
  }
  const lane = pool
  if (lane.active < 4) lane.active++
  else await new Promise<void>((resolve) => lane.waiting.push(resolve))
  return () => {
    const next = lane.waiting.shift()
    if (next) next()
    else lane.active--
  }
}

export function transcriptHashKey(candidates: readonly Candidate[]) {
  return [...new Set(candidates.map(({ sha }) => sha))].join(',')
}

export async function resolveTranscriptCommits(
  client: WakuClient,
  cwd: string,
  hashes: string,
  current: () => boolean,
  publish: (entries: Map<string, CommitEntry>) => void,
) {
  const pending = hashes ? hashes.split(',') : []
  const entries = new Map<string, CommitEntry>()
  let next = 0
  let published = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  function flush() {
    timer = undefined
    if (!current() || entries.size === published) return
    published = entries.size
    publish(new Map(entries))
  }
  async function worker() {
    while (next < pending.length && current()) {
      const sha = pending[next++]!
      const release = await lookupSlot(client)
      try {
        if (!current()) return
        const entry = await readTranscriptCommit(client, cwd, sha)
        if (!entry || !current()) continue
        entries.set(sha, entry)
        // Batch Markdown updates while other candidates are still resolving.
        if (timer === undefined) timer = setTimeout(flush, 120)
      } catch {
        // Unknown hexadecimal tokens and failed reads leave the original text intact.
      } finally {
        release()
      }
    }
  }
  await Promise.all([worker(), worker()])
  clearTimeout(timer)
  flush()
}
