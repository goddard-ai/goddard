import {
  atomPayloadContent,
  isContextCompaction,
  type AgentSession,
  type ProviderKind,
} from '@waku/client'
import { providers } from './sidebar-model-detail'

type Item = { id: string; text: string; turn?: number; always: boolean }
type Answers = Record<string, { type: string; noul?: number }>
type Boundary = { messages: number; blocks: number }
const bytes = new TextEncoder()
function clip(text: string, cap: number) {
  let n = 0,
    offset = 0
  for (const char of text) {
    if (n++ === cap) return text.slice(0, offset) + ' […]'
    offset += char.length
  }
  return text
}

// IDs refer to absolute positions even when the receiving provider already saw a prefix.
export function handoffItems(task: AgentSession, boundary: Boundary = { messages: 0, blocks: 0 }) {
  const turns = new Map(task.turns.map((turn) => [turn.id, turn.turn_count]))
  const blocks = new Map<number, number[]>()
  task.transcript_blocks.forEach((block, i) => {
    if (i < boundary.blocks) return
    const group = blocks.get(block.after_message) ?? []
    group.push(i)
    blocks.set(block.after_message, group)
  })
  const items: Item[] = []
  let turn: number | undefined
  for (let i = 0; i <= task.messages.length; i++) {
    for (const index of blocks.get(i) ?? []) {
      const { turn_id, content } = task.transcript_blocks[index]!
      if (content.kind !== 'activities') continue
      content.data.forEach((activity, j) => {
        if (activity.reasoning || isContextCompaction(activity)) return
        const fields = [activity.detail, activity.arguments, activity.output]
          .map((field) => field?.trim())
          .filter(Boolean)
        const text = [activity.title, ...fields].join('\n    ').trim()
        if (text)
          items.push({
            id: 'b' + index + '.' + j,
            text: clip(text, 2000),
            turn: turns.get(turn_id ?? '') ?? turn,
            always: false,
          })
      })
    }
    const message = task.messages[i]
    if (!message) continue
    turn = turns.get(message.turn_id ?? '') ?? turn
    const visible = message.display_content ?? message.content
    if (i < boundary.messages || message.hidden || !visible.trim()) continue
    const role =
      message.role === 'user' ? 'User' : message.role === 'assistant' ? 'Assistant' : 'System'
    items.push({
      id: 'm' + i,
      text: role + ': ' + atomPayloadContent(visible, message.atoms).trim(),
      turn,
      always: message.role === 'user',
    })
  }
  return items
}

function spans(item: Item) {
  const result: { id: string; text: string; always: false }[] = []
  for (const line of item.text.split(/\r?\n/)) {
    const parts = clip(line.trim(), 320) === line.trim() ? [line] : line.split(/(?<=[.!?])/)
    for (const part of parts)
      if (part.trim())
        result.push({
          id: item.id + '.' + result.length,
          text: clip(part.trim(), 320),
          always: false,
        })
  }
  return result
}

const spanInstruction =
  "This span is from an agent coding session migrating to a different provider. The new agent starts fresh but can pull any turn's full transcript on demand. Answer true when the span is worth indexing as a pointer: a decision, requirement, file change and its path, an error and how it was resolved, a command's outcome, or a fact the new agent cannot re-derive from the repository. Answer false for acknowledgements, pleasantries, and superseded attempts."
const itemInstruction =
  'This item is from an agent coding session being migrated to a different provider. Answer true when the new agent must see it verbatim to continue correctly: requirements and decisions, file edits and their paths, errors and how they were resolved, command outcomes, or facts that cannot be re-derived from the repository. Answer false for acknowledgements, pleasantries, and superseded attempts.'

export function handoffEvaluation(items: Item[], indexed: boolean) {
  const candidates = indexed ? items.flatMap((item) => (item.always ? [] : spans(item))) : items
  const task = indexed ? 'session-context-index' : 'session-context-extraction'
  const question = {
    type: 'noul' as const,
    instructions: indexed ? spanInstruction : itemInstruction,
  }
  const questions: Record<string, typeof question> = {}
  const kept: { id: string; text: string }[] = []
  // Account for mandatory user text before filling the remaining budget newest first.
  let size = bytes.encode(JSON.stringify({ state: { task, items: [] }, questions })).length
  for (const item of candidates)
    if (item.always)
      size += bytes.encode(JSON.stringify({ id: item.id, text: item.text })).length + 1
  let full = false
  for (let i = candidates.length - 1; i >= 0; i--) {
    const { id, text, always } = candidates[i]!
    if (!always) {
      if (full) continue
      size += bytes.encode(JSON.stringify({ id, text }) + JSON.stringify({ [id]: question })).length
      if (size > 256 * 1024) {
        full = true
        continue
      }
      questions[id] = question
    }
    kept.push({ id, text })
  }
  if (!Object.keys(questions).length) return
  return { state: { task, items: kept.reverse() }, questions }
}

export function handoffPlan(items: Item[], resumed: boolean, cli: boolean) {
  const small = items.reduce((sum, item) => sum + bytes.encode(item.text).length, 0) <= 16384
  return { indexed: cli && !resumed && !small, evaluate: resumed || !small }
}

export function handoffEnvelope(
  items: Item[],
  from: ProviderKind,
  resumed: boolean,
  cli: boolean,
  answers?: Answers,
) {
  const name = providers[from].name
  const source = from.toLowerCase()
  if (!handoffPlan(items, resumed, cli).indexed && !(resumed && cli && !answers)) {
    const intro = resumed
      ? `This task ran on ${name} while you were away. The work it did in the meantime follows verbatim; your own earlier context is still intact. Treat it as established history and continue the task.`
      : `This task was migrated to you from ${name}. The earlier conversation is not in your context — the essentials, extracted verbatim from its transcript, follow. Treat them as established history and continue the task from its current state.`
    const body = items
      .filter(
        (item) =>
          item.always ||
          answers?.[item.id]?.type !== 'noul' ||
          (answers[item.id]?.noul ?? 1) >= 0.5,
      )
      .map((item) => item.text)
      .join('\n\n')
    return (
      intro +
      '\n\n<goddard-session-context source="' +
      source +
      '" kind="' +
      (resumed ? 'delta' : 'full') +
      '">\n' +
      body +
      '\n</goddard-session-context>'
    )
  }
  const groups = new Map<number | undefined, { lines: string[]; scored: number }>()
  for (const item of items) {
    const lines = item.always
      ? [item.text]
      : answers
        ? spans(item)
            .filter(
              (span) => answers[span.id]?.type === 'noul' && (answers[span.id]?.noul ?? 0) >= 0.5,
            )
            .map((span) => '— ' + span.text)
        : []
    if (!lines.length) continue
    const group = groups.get(item.turn) ?? { lines: [], scored: 0 }
    for (const line of lines) if (item.always || group.scored++ < 6) group.lines.push(line)
    groups.set(item.turn, group)
  }
  let body = '',
    low = Infinity,
    high = -Infinity
  for (const [turn, group] of groups) {
    if (turn !== undefined) {
      body += 'turn ' + turn + '\n'
      low = Math.min(low, turn)
      high = Math.max(high, turn)
    }
    for (const line of group.lines) body += '  ' + line + '\n'
    body += '\n'
  }
  const range = low === Infinity ? '' : ' turns="' + low + (low === high ? '' : '-' + high) + '"'
  const intro = resumed
    ? 'This task ran on ' +
      name +
      ' while you were away. The turns it added are indexed below — read their full text with `goddard-agent read --turn N` before relying on details; your own earlier context is still intact.'
    : 'This task was migrated to you from ' +
      name +
      ". Its earlier conversation is not in your context — Goddard keeps it. `goddard-agent read` returns the transcript listing; `goddard-agent read --turn N` returns one turn's full messages and tool output. Below are the user's own words verbatim and an index of verbatim excerpts by turn — read a turn before relying on its details."
  return (
    intro +
    '\n\n<goddard-session-context source="' +
    source +
    '" kind="index"' +
    range +
    '>\n' +
    body +
    '</goddard-session-context>'
  )
}
