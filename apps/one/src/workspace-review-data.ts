import { reviewLanguages } from './git-attributes'
import type { AgentSession, ReviewDiffData, ReviewDiffSource, WakuClient } from '@waku/client'

export type WorkspaceReviewSource = Exclude<ReviewDiffSource, 'commit'>
export type LastTurnReviewSource = Extract<ReviewDiffSource, { lastTurn: unknown }>
export type TurnReviewRequest = {
  id: string
  client: WakuClient
  cwd: string
  source: LastTurnReviewSource
  path?: string
}
export type TaskReviewRequest = TurnReviewRequest | {
  id: string
  client: WakuClient
  cwd: string
  taskId: string
  source: 'uncommitted' | 'branch'
  path?: never
}

export function matchesTaskReview(request: TaskReviewRequest, client: WakuClient, cwd: string, taskId: string) {
  return request.client === client && request.cwd === cwd &&
    ('taskId' in request ? request.taskId : request.source.lastTurn.session_id) === taskId
}

export type ReviewChange = {
  status: 'added' | 'deleted' | 'modified' | 'binary'
  additions: number | null
  deletions: number | null
}
export type ReviewFile = { language?: string; label: string; patch: string; change?: ReviewChange }
export type ReviewTarget = { source: 'staged' | 'unstaged'; path: string }

export function reviewTarget(path: string, staged: boolean): ReviewTarget {
  return { source: staged ? 'staged' : 'unstaged', path }
}

export async function readSelectedFileReview(
  client: WakuClient,
  cwd: string,
  target: ReviewTarget,
): Promise<ReviewDiffData> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'fileDiff', cwd, path: target.path, staged: target.source === 'staged' },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'reviewDiff' ||
    response.result.data.source !== target.source
  )
    throw new Error('Could not load the selected file diff.')
  return response.result.data
}

export function latestReviewTurn(task: AgentSession): LastTurnReviewSource | null {
  for (let index = task.turns.length - 1; index >= 0; index--) {
    const turn = task.turns[index]!
    if (turn.turn_count > 0 && turn.checkpoint?.status === 'ready')
      return { lastTurn: { session_id: task.id, turn_id: turn.id, turn_count: turn.turn_count } }
  }
  return null
}

export async function readLatestReviewTurn(
  client: WakuClient,
  taskId: string,
  active: () => boolean = () => true,
): Promise<LastTurnReviewSource | null> {
  if (client.transcriptWindowsAvailable) {
    const response = await client.request({
      type: 'readTranscriptWindow',
      request: {
        sessionId: taskId,
        target: { kind: 'latest' },
        maxEntries: 1,
        maxBytes: 4096,
        deferNavigation: true,
      },
    })
    if (!active()) return null
    if (
      response.type !== 'transcriptWindow' ||
      response.window.sessionId !== taskId ||
      response.window.invalidCursor ||
      response.window.unchanged
    )
      throw new Error('Could not load task checkpoints.')
    // The window always includes the latest turn, but its array is not
    // ordered. One turn proves it is the latest; otherwise hydrate so an
    // earlier ready checkpoint is not mistaken for the latest one.
    if (response.window.turns.length === 1) {
      const turn = response.window.turns[0]!
      if (turn.turn_count > 0 && turn.checkpoint?.status === 'ready')
        return { lastTurn: { session_id: taskId, turn_id: turn.id, turn_count: turn.turn_count } }
    }
  }
  const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
  if (!active()) return null
  if (
    response.type !== 'session' ||
    !response.session ||
    response.session.id !== taskId ||
    response.session.detail_loaded === false
  )
    throw new Error('Could not load task checkpoints.')
  return latestReviewTurn(response.session)
}

export function sameReviewSource(a: ReviewDiffSource, b: ReviewDiffSource): boolean {
  if (typeof a === 'string' || typeof b === 'string') return a === b
  return (
    a.lastTurn.session_id === b.lastTurn.session_id &&
    a.lastTurn.turn_id === b.lastTurn.turn_id &&
    a.lastTurn.turn_count === b.lastTurn.turn_count
  )
}

export function decodeGitPath(value: string): string | null {
  if (!value.startsWith('"')) return value.endsWith('\t') ? value.slice(0, -1) : value
  if (!value.endsWith('"') || value.length < 2) return null
  const raw = value.slice(1, -1)
  const bytes: number[] = []
  const encoder = new TextEncoder()
  for (let index = 0; index < raw.length;) {
    if (raw[index] === '\\') {
      const octal = /^[0-7]{1,3}/.exec(raw.slice(index + 1))
      if (octal) {
        const byte = parseInt(octal[0], 8)
        if (byte > 255) return null
        bytes.push(byte)
        index += octal[0].length + 1
        continue
      }
      const escaped = raw[index + 1]
      if (escaped === undefined) return null
      const control: Record<string, string> = {
        t: '\t',
        n: '\n',
        r: '\r',
        b: '\b',
        f: '\f',
        v: '\v',
        a: '\x07',
        '\\': '\\',
        '"': '"',
      }
      if (!(escaped in control)) return null
      bytes.push(...encoder.encode(control[escaped]!))
      index += 2
    } else {
      const character = String.fromCodePoint(raw.codePointAt(index)!)
      bytes.push(...encoder.encode(character))
      index += character.length
    }
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(bytes))
  } catch {
    return null
  }
}

/** Use explicit patch paths where possible; never guess an ambiguous file identity. */
export function reviewPath(section: string): string | null {
  if (!section.startsWith('diff --git ')) return null
  const headerEnd = section.indexOf('\n')
  const header = headerEnd < 0 ? section : section.slice(0, headerEnd)
  let oldPath: string | null = null
  let newPath: string | null = null
  let start = headerEnd < 0 ? section.length : headerEnd + 1
  while (start < section.length) {
    const end = section.indexOf('\n', start)
    const line = section.slice(start, end < 0 ? section.length : end)
    start = end < 0 ? section.length : end + 1
    if (line.startsWith('@@ ')) break
    if (line.startsWith('rename to ') || line.startsWith('copy to ')) {
      const path = decodeGitPath(line.slice(line.indexOf(' to ') + 4))
      if (path !== null) return path
    }
    if (line.startsWith('--- ')) oldPath = decodeGitPath(line.slice(4))
    if (line.startsWith('+++ ')) newPath = decodeGitPath(line.slice(4))
  }
  if (newPath?.startsWith('b/')) return newPath.slice(2)
  if (oldPath?.startsWith('a/')) return oldPath.slice(2)
  const prefix = 'diff --git a/'
  if (header.startsWith(prefix)) {
    const rest = header.slice(prefix.length)
    for (let at = rest.indexOf(' b/'); at >= 0; at = rest.indexOf(' b/', at + 1)) {
      if (rest.slice(0, at) === rest.slice(at + 3)) return rest.slice(0, at)
    }
  }
  // Quoted headers with identical paths are common for binary-only changes.
  const quoted = /^diff --git ("(?:[^"\\]|\\.)*") ("(?:[^"\\]|\\.)*")$/.exec(header)
  if (quoted) {
    const left = decodeGitPath(quoted[1]!)
    const right = decodeGitPath(quoted[2]!)
    if (left?.startsWith('a/') && right?.startsWith('b/') && left.slice(2) === right.slice(2))
      return right.slice(2)
  }
  return null
}

export async function readWorkspaceReview(
  client: WakuClient,
  cwd: string,
  source: WorkspaceReviewSource,
): Promise<ReviewDiffData> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'collectReviewDiff', cwd, source },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'reviewDiff' ||
    !sameReviewSource(response.result.data.source, source)
  )
    throw new Error('Could not load review changes.')
  return response.result.data
}

export async function readCommitReview(
  client: WakuClient,
  cwd: string,
  sha: string,
): Promise<ReviewDiffData> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'commitDiff', cwd, sha },
  })
  if (
    response.type !== 'workspace' ||
    response.result.type !== 'reviewDiff' ||
    response.result.data.source !== 'commit'
  )
    throw new Error('Could not load commit diff.')
  return response.result.data
}

async function describeReviewChange(
  patch: string,
  active: () => boolean,
): Promise<ReviewChange | null> {
  let status: ReviewChange['status'] = 'modified'
  let additions = 0
  let deletions = 0
  let inHunk = false
  let count = 0
  let start = 0
  while (start < patch.length) {
    if (!active()) return null
    const end = patch.indexOf('\n', start)
    const line = patch.slice(start, end < 0 ? patch.length : end)
    start = end < 0 ? patch.length : end + 1
    if (!inHunk && line.startsWith('new file mode ')) status = 'added'
    else if (!inHunk && line.startsWith('deleted file mode ')) status = 'deleted'
    else if (!inHunk && (line.startsWith('Binary files ') || line === 'GIT binary patch'))
      return { status: 'binary', additions: null, deletions: null }
    else if (line.startsWith('@@@')) return { status, additions: null, deletions: null }
    else if (line.startsWith('@@ ')) inHunk = true
    else if (inHunk && line.startsWith('+')) additions++
    else if (inHunk && line.startsWith('-')) deletions++
    else if (inHunk && line && !line.startsWith(' ') && !line.startsWith('\\ No newline'))
      return { status, additions: null, deletions: null }
    if (++count % 512 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return active() ? { status, additions, deletions } : null
}

/** Split only at Git file headers, retaining each section verbatim for raw fallback. */
export async function splitReviewPatch(
  patch: string,
  active: () => boolean,
): Promise<ReviewFile[] | null> {
  const matches = patch.matchAll(/^diff --git .*$/gm)
  const starts: number[] = []
  for (const match of matches) {
    if (!active()) return null
    starts.push(match.index)
    if (starts.length % 128 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  if (!active()) return null
  if (!starts.length || starts[0] !== 0) return patch ? [{ label: 'Changes', patch }] : []
  const files: ReviewFile[] = []
  for (let index = 0; index < starts.length; index++) {
    const start = starts[index]!
    const section = patch.slice(start, starts[index + 1])
    const change = await describeReviewChange(section, active)
    if (!active() || !change) return null
    files.push({
      label: reviewPath(section) ?? section.split('\n', 1)[0] ?? 'Changes',
      patch: section,
      change,
    })
  }
  return files
}

/** Resolve language overrides once for the patch, retaining them on files
 * that will only be parsed later when the user opens a paged diff. */
export async function workspaceReviewFiles(
  client: WakuClient,
  cwd: string,
  patch: string,
  active: () => boolean,
  selectedPath?: string,
) {
  const files = await splitReviewPatch(patch, active)
  if (!files || !active()) return null
  const paths = files.map(
    (file) => reviewPath(file.patch) ?? (files.length === 1 ? selectedPath : undefined),
  )
  const languages = await reviewLanguages(
    client,
    cwd,
    paths.filter((path): path is string => !!path),
    active,
  )
  if (!active()) return null
  for (const [index, file] of files.entries()) {
    const path = paths[index]
    const language = path && languages.get(path)
    if (language !== undefined) file.language = language
  }
  return files
}
