import {
  reduceRuntimeEvent,
  type AgentSession,
  type PayloadDescriptor,
  type RuntimeEventResult,
  type SequencedEvent,
  type TranscriptBlock,
  type TranscriptWindow,
} from '@waku/client'
import { utf8Length } from './utf8'

export type LiveTranscript = {
  session: AgentSession
  window: TranscriptWindow
  entrySequences: Map<string, number>
  payloads: Map<string, PayloadDescriptor[]>
}

/** Materialize the loaded slice while retaining its absolute paging metadata. */
export function materializeLiveTranscript(
  base: AgentSession,
  window: TranscriptWindow,
): LiveTranscript {
  if (
    base.id !== window.sessionId ||
    (window.sessionHeader && window.sessionHeader.id !== base.id)
  ) {
    throw new Error('The transcript belongs to another task.')
  }
  const messages: AgentSession['messages'] = []
  const blocks: TranscriptBlock[] = []
  const blockSlots = new Map<string, number>()
  const entrySequences = new Map<string, number>()
  const payloads = new Map<string, PayloadDescriptor[]>()
  for (const entry of window.entries) {
    const data = entry.data
    const id = data.kind === 'message' ? data.message.id : data.activity.id
    entrySequences.set(id, entry.seq)
    payloads.set(id, data.payloads ?? [])
    if (data.kind === 'message') {
      messages.push(data.message)
      continue
    }
    const key = `${entry.afterMessage}:${entry.turnId ?? ''}`
    let slot = blockSlots.get(key)
    if (slot === undefined) {
      slot = blocks.length
      blockSlots.set(key, slot)
      blocks.push({
        after_message: Math.max(0, entry.afterMessage - window.messageBase),
        turn_id: entry.turnId,
        content: { kind: 'activities', data: [] },
      })
    }
    const content = blocks[slot]!.content
    if (content.kind === 'activities') content.data.push(data.activity)
  }
  const header = window.sessionHeader ?? base
  const turns = new Map((base.turns ?? []).map((turn) => [turn.id, turn]))
  for (const turn of window.turns) turns.set(turn.id, turn)
  const session: AgentSession = {
    ...header,
    messages,
    transcript_blocks: blocks,
    turns: [...turns.values()].sort((left, right) => left.turn_count - right.turn_count),
    queued_messages: window.queuedMessages,
    runtime_event_cursor: window.eventCursor ?? header.runtime_event_cursor,
    detail_loaded: true,
  }
  return { session, window, entrySequences, payloads }
}

/** Apply a live event to the materialized slice, leaving paging metadata intact. */
export function applyLiveTranscriptEvent(
  current: LiveTranscript,
  event: SequencedEvent,
): { transcript: LiveTranscript; result: RuntimeEventResult } {
  if (event.sessionId !== current.session.id)
    throw new Error('The runtime event belongs to another task.')
  const previous = current.session.messages.at(-1)
  if (event.event.kind === 'textDelta' && previous?.role === 'assistant' && previous.streaming) {
    const content = current.payloads
      .get(previous.id)
      ?.find((payload) => payload.field === 'content')
    if (content && utf8Length(previous.content) < content.bytes) {
      throw new Error('Load the complete streaming message before applying more output.')
    }
  }
  const result = reduceRuntimeEvent(current.session, event)
  return { transcript: { ...current, session: result.session }, result }
}
