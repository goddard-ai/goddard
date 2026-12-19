import type { AgentSession, ReviewDiffData, ReviewDiffSource, WakuClient } from '@waku/client'

export type WorkspaceReviewSource = Exclude<ReviewDiffSource, 'commit'>
export type LastTurnReviewSource = Extract<ReviewDiffSource, { lastTurn: unknown }>
export type ReviewFile = { label: string; patch: string }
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
): Promise<LastTurnReviewSource | null> {
  const response = await client.request({ type: 'hydrateSession', sessionId: taskId })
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

function reviewLabel(header: string): string {
  const quoted = header.lastIndexOf(' "b/')
  const plain = header.lastIndexOf(' b/')
  if (quoted <= plain && plain >= 0) return header.slice(plain + 3)
  if (quoted < 0) return header
  const raw = header.slice(quoted + 4, header.endsWith('"') ? -1 : undefined)
  const bytes: number[] = []
  const encoder = new TextEncoder()
  for (let index = 0; index < raw.length;) {
    if (raw[index] === '\\') {
      const octal = /^[0-7]{1,3}/.exec(raw.slice(index + 1))
      if (octal) {
        bytes.push(parseInt(octal[0], 8))
        index += octal[0].length + 1
        continue
      }
      const escaped = raw[index + 1]
      if (escaped === undefined) return header
      const control: Record<string, string> = {
        t: '\t',
        n: '\n',
        r: '\r',
        b: '\b',
        f: '\f',
        v: '\v',
        a: '\x07',
      }
      bytes.push(...encoder.encode(control[escaped] ?? escaped))
      index += 2
    } else {
      const character = String.fromCodePoint(raw.codePointAt(index)!)
      bytes.push(...encoder.encode(character))
      index += character.length
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes))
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

/** Split only at Git file headers, retaining each section verbatim for raw fallback. */
export async function splitReviewPatch(
  patch: string,
  active: () => boolean,
): Promise<ReviewFile[] | null> {
  const matches = patch.matchAll(/^diff --git .*$/gm)
  const starts: { offset: number; label: string }[] = []
  for (const match of matches) {
    if (!active()) return null
    const header = match[0]
    starts.push({ offset: match.index, label: reviewLabel(header) })
    if (starts.length % 128 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  if (!active()) return null
  if (!starts.length || starts[0]!.offset !== 0) return patch ? [{ label: 'Changes', patch }] : []
  return starts.map((start, index) => ({
    label: start.label,
    patch: patch.slice(start.offset, starts[index + 1]?.offset),
  }))
}
