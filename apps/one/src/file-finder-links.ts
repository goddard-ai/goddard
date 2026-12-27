import { readEarlierTranscriptPage } from './transcript-data'
import { atomVisibleText, type ActivityItem, type AgentSession, type ReferenceContext, type TranscriptWindow, type WakuClient } from '@waku/client'
import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown } from 'mdast-util-gfm'
import { gfm } from 'micromark-extension-gfm'
import { isWindowsWorkspacePath } from './file-finder-search'

type Node = { type: string; value?: string; url?: string; identifier?: string; children?: Node[] }

function stripLocation(value: string): string {
  return value.replace(/#L[1-9]\d*(?:C[1-9]\d*)?$/, '').replace(/(?::[1-9]\d*){1,2}$/, '')
}

/** Normalize lexically, retaining only paths inside the daemon workspace. */
function relativePath(root: string, raw: string): string | null {
  if (!raw || raw.includes('\0')) return null
  const windows = isWindowsWorkspacePath(root)
  const separator = (value: string) => (windows ? value.replace(/\\/g, '/') : value)
  const normalize = (value: string): string | null => {
    value = separator(value)
    const prefix = windows && /^[a-z]:\//i.test(value) ? value.slice(0, 2) : ''
    if (!prefix && !value.startsWith('/')) return null
    const parts: string[] = []
    for (const part of value.slice(prefix.length).split('/')) {
      if (!part || part === '.') continue
      if (part === '..') {
        if (!parts.length) return null
        parts.pop()
      } else parts.push(part)
    }
    return `${prefix}/${parts.join('/')}`
  }
  const base = normalize(root)
  if (!base) return null
  let candidate = separator(raw)
  if (windows && /^\/[a-z]:\//i.test(candidate)) candidate = candidate.slice(1)
  const absolute =
    candidate.startsWith('/') || (windows && /^[a-z]:\//i.test(candidate))
      ? candidate
      : `${base}/${candidate}`
  const path = normalize(absolute)
  if (!path) return null
  const compare = (value: string) => (windows ? value.toLowerCase() : value)
  const prefix = base.endsWith('/') ? base : `${base}/`
  if (!compare(path).startsWith(compare(prefix))) return null
  const relative = path.slice(prefix.length)
  return relative && relative !== '.' ? relative : null
}

/** The detail link opens the default app. The adjacent edit icon uses the
 * transcript viewer instead. Only a single named target can be a link. */
export function activityDetailPath(
  root: string | null | undefined,
  activity: Pick<ActivityItem, 'kind' | 'display_target' | 'file_changes'>,
) {
  if (!root) return null
  const path = activity.kind === 'fileRead' || activity.kind === 'fileList'
    ? activity.display_target?.trim()
    : activity.kind === 'fileChange' && activity.file_changes?.length === 1
      ? activity.file_changes[0]!.path
      : undefined
  return path ? relativePath(root, path) : null
}

/** Activity paths are literal filenames, even when they contain URL or line syntax. */
export function activityFileTarget(root: string, path: string) {
  if (!path || path.includes('\0')) return null
  const windows = isWindowsWorkspacePath(root)
  const base = windows ? root.replace(/\\/g, '/') : root
  const name = windows ? path.replace(/\\/g, '/') : path
  const absolute = name.startsWith('/') || (windows && /^[a-z]:\//i.test(name))
  const relative = absolute ? null : relativePath(root, name)
  if (!absolute && !relative) return null
  const target = absolute ? name : base.replace(/\/$/, '') + '/' + relative
  try {
    return target.split('/').map(encodeURIComponent).join('/')
  } catch {
    return null
  }
}

export function transcriptFilePath(target: string): string | null {
  let value = stripLocation(target.trim())
  if (/\.(?:md|markdown|mdx|mdown)#[^#]+$/i.test(value)) value = value.slice(0, value.lastIndexOf('#'))
  if (/^file:/i.test(value)) {
    try {
      const url = new URL(value)
      if (url.protocol !== 'file:' || (url.hostname && url.hostname !== 'localhost')) return null
      const path = decodeURIComponent(url.pathname)
      return path.includes('\0') ? null : path
    } catch {
      return null
    }
  }
  try {
    value = decodeURIComponent(value)
  } catch {
    return null
  }
  return !value.includes('\0') && (value.startsWith('/') || /^[a-z]:[\\/]/i.test(value))
    ? value
    : null
}

/** Resolve the file and caret location against the workspace that owns the transcript. */
export function transcriptWorkspaceFile(root: string, target: string) {
  const raw = target.trim()
  const path = transcriptFilePath(raw)
  const relative = path && relativePath(root, path)
  if (!relative) return null
  const position = /#L([1-9]\d*)(?:C([1-9]\d*))?$/.exec(raw) ??
    /:([1-9]\d*)(?::([1-9]\d*))?$/.exec(raw)
  const line = Number(position?.[1])
  const column = Number(position?.[2] ?? 1)
  const fragment = /#([^#]+)$/.exec(raw)?.[1]
  let heading: string | undefined
  if (!position && fragment && /\.(?:md|markdown|mdx|mdown)$/i.test(relative)) {
    try {
      heading = decodeURIComponent(fragment)
    } catch {
      heading = fragment
    }
  }
  return {
    path: relative,
    position: Number.isSafeInteger(line) && Number.isSafeInteger(column)
      ? { line, column }
      : heading ? { heading } : undefined,
  }
}

export function markdownPreviewWorkspaceFile(root: string, source: string, target: string) {
  const raw = target.trim()
  if (!raw || raw.startsWith('//') || raw.startsWith('\\\\')) return null
  if (transcriptFilePath(raw)) return transcriptWorkspaceFile(root, raw)
  if (/^[a-z][a-z\d+.-]*:/i.test(raw) && !/^[^/:]+:[1-9]\d*(?::[1-9]\d*)?$/.test(raw))
    return null
  const path = isWindowsWorkspacePath(root) ? source.replace(/\\/g, '/') : source
  const directory = path.slice(0, path.lastIndexOf('/') + 1)
  const base = root.replace(/[\\/]+$/, '')
  return transcriptWorkspaceFile(base || '/', `${base}/${raw.startsWith('#') ? path : directory}${raw}`)
}

/** Standalone Markdown documents use the containing directory as their file root. */
export function transcriptStandaloneFile(target: string, markdownOnly = true) {
  const path = transcriptFilePath(target)
  if (!path?.startsWith('/') || path.startsWith('//') ||
      (markdownOnly && !/\.(?:md|markdown|mdx|mdown)$/i.test(path))) return null
  const root = path.slice(0, path.lastIndexOf('/')) || '/'
  const file = transcriptWorkspaceFile(root, target)
  return file && { ...file, root }
}

export function transcriptReferencePath(target: string) {
  const absolute = transcriptFilePath(target)
  if (absolute) return absolute
  const path = stripLocation(target.trim()).split('#')[0]
  if (!path || path.includes('?') || /^[a-z][a-z\d+.-]*:/i.test(path)) return null
  try {
    const decoded = decodeURIComponent(path)
    return decoded.includes('\0') ? null : decoded
  } catch {
    return null
  }
}

/** Read backward within the same turn without growing the visible transcript. */
export async function earlierTranscriptReference(
  client: WakuClient,
  window: TranscriptWindow,
  turnId: string,
  current: () => boolean,
  context?: ReferenceContext,
) {
  let page = window
  while (page.hasMoreBefore && current()) {
    page = await readEarlierTranscriptPage(client, page)
    for (let index = page.entries.length - 1; index >= 0; index--) {
      const entry = page.entries[index]!
      if (entry.turnId && entry.turnId !== turnId) return context
      if (entry.turnId !== turnId || entry.data.kind !== 'message') continue
      const message = entry.data.message
      if (message.role === 'user') {
        context = message.reference_context ?? message.report_trigger?.referenceContext ?? undefined
      }
    }
  }
  return context
}

export async function resolveTranscriptReference(
  client: WakuClient,
  context: ReferenceContext,
  target: string,
  path: string,
) {
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'resolveReferenceFile', context, path },
  })
  if (result.type !== 'workspace' || result.result.type !== 'referenceWorkspace')
    throw new Error('Could not resolve the linked file.')
  const suffix = /#[^#]+$|(?::[1-9]\d*){1,2}$/.exec(target.trim())?.[0] ?? ''
  return encodeURIComponent(result.result.path).replaceAll('%2F', '/') + suffix
}

function collectMarkdown(source: string, root: string, paths: Set<string>): void {
  const tree = fromMarkdown(source, {
    extensions: [gfm()],
    mdastExtensions: [gfmFromMarkdown()],
  }) as Node
  const definitions = new Map<string, string>()
  const add = (path: string | null) => {
    if (!path) return
    const relative = relativePath(root, path)
    if (relative) paths.add(relative)
  }
  for (const node of tree.children ?? [])
    if (node.type === 'definition' && node.identifier && node.url)
      definitions.set(node.identifier, node.url)
  function collectRuns(node: Node): void {
    let text = ''
    const excluded: Array<[number, number]> = []
    function append(value: string, skip: boolean) {
      const start = text.length
      text += value
      if (skip) excluded.push([start, text.length])
    }
    function inline(item: Node, skip = false): void {
      if (item.type === 'link' || item.type === 'linkReference') {
        const target = item.url ?? (item.identifier ? definitions.get(item.identifier) : undefined)
        if (target) add(transcriptFilePath(target))
        for (const child of item.children ?? []) inline(child, true)
      } else if (item.type === 'text' || item.type === 'inlineCode') {
        append(item.value ?? '', skip || item.type === 'inlineCode')
      } else if (item.type === 'break') {
        append('\n', skip)
      } else if (item.type === 'image' || item.type === 'imageReference' || item.type === 'html') {
        append(' ', true)
      } else {
        for (const child of item.children ?? []) inline(child, skip)
      }
    }
    inline(node)
    const mentions = /(?:^|[^\p{L}\p{N}_@])(@\S+)/gu
    for (const match of text.matchAll(mentions)) {
      const token = match[1]?.replace(/[.,;:!?)\]}'"`]+$/g, '')
      if (!token || token.length <= 1) continue
      const start = (match.index ?? 0) + match[0].length - match[1]!.length
      const end = start + token.length
      if (excluded.some(([from, to]) => from < end && start < to)) continue
      add(token.slice(1))
    }
  }
  function visit(node: Node): void {
    if (node.type === 'paragraph' || node.type === 'heading' || node.type === 'tableCell') {
      collectRuns(node)
      return
    }
    if (['code', 'inlineCode', 'html', 'image', 'imageReference', 'definition'].includes(node.type))
      return
    for (const child of node.children ?? []) visit(child)
  }
  visit(tree)
}

/** Collect visible transcript links without reading files or walking the workspace. */
export async function transcriptFinderLinks(
  task: AgentSession,
  root: string,
  active: () => boolean,
): Promise<string[] | null> {
  const paths = new Set<string>()
  let count = 0
  for (const message of task.messages) {
    if (!active()) return null
    if (!message.hidden) {
      let text = message.display_content ?? message.content
      if (message.role === 'user') {
        const open = '<boss-session-rotation>'
        const close = '</boss-session-rotation>'
        let offset = text.indexOf(open)
        while (offset !== -1) {
          const end = text.indexOf(close, offset + open.length)
          if (end === -1) break
          text = text.slice(0, offset) + text.slice(end + close.length)
          offset = text.indexOf(open, offset)
        }
      }
      collectMarkdown(atomVisibleText(text), root, paths)
    }
    if (++count % 8 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  for (const block of task.transcript_blocks) {
    if (!active()) return null
    if (block.content.kind !== 'activities') continue
    for (const activity of block.content.data) {
      const path =
        activity.kind === 'fileRead' || activity.kind === 'fileList'
          ? activity.display_target?.trim()
          : activity.kind === 'fileChange' && activity.file_changes?.length === 1
            ? activity.file_changes[0]?.path
            : undefined
      if (path) {
        const relative = relativePath(root, transcriptFilePath(path) ?? path)
        if (relative) paths.add(relative)
      }
    }
    if (++count % 8 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return active() ? [...paths].sort() : null
}
