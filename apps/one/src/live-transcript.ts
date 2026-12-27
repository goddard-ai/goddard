import { acceptLiveSteer, type SteerLookup } from './live-steer'
import { observeWait, type CompactionWait } from './compaction-wait'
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
import { providers } from './sidebar-model-detail'

export type LiveTranscript = {
  sandboxSetup?: string
  compactionWait?: CompactionWait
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

// Launch progress belongs to one runtime. Never persist it in session history
// or carry it into a replacement process after reconnecting.
function sandboxSetup(current: LiveTranscript, event: SequencedEvent) {
  const { kind, payload } = event.event
  if (kind !== 'sandboxSetup') {
    const cursor = current.session.runtime_event_cursor
    return cursor?.runtime_id === event.runtimeId && cursor.epoch === event.epoch
      ? current.sandboxSetup : undefined
  }
  if (!payload || typeof payload !== 'object' || !('state' in payload)) return
  switch (payload.state) {
    case 'downloadingImage': return 'Setting up the sandbox — downloading the VM image'
    case 'buildingToolchain':
      if ('toolchain' in payload && typeof payload.toolchain === 'string')
        return 'Setting up the sandbox — installing ' + payload.toolchain
      return
    case 'bootingVm': return 'Setting up the sandbox — booting the VM'
    case 'needsAuth': return 'Sign in to ' + providers[current.session.provider].name + ' in the sandbox'
    case 'ready': return
  }
}

/** Apply a live event to the materialized slice, leaving paging metadata intact. */
export function applyLiveTranscriptEvent(
  current: LiveTranscript,
  event: SequencedEvent,
  steerLookup?: SteerLookup,
): { transcript: LiveTranscript; result: RuntimeEventResult } {
  if (event.sessionId !== current.session.id)
    throw new Error('The runtime event belongs to another task.')
  const previous = current.session.messages.at(-1)
  const turn = current.session.turns.at(-1)
  const delta = event.event.kind === 'textDelta' ? event.event.payload : null
  const lastBlock = current.session.transcript_blocks.at(-1)
  const boundary = lastBlock?.turn_id === turn?.id &&
    lastBlock?.after_message === current.session.messages.length
  const firstCharacter = typeof delta === 'string' ? Array.from(delta.slice(0, 2))[0] : undefined
  if (firstCharacter && !(boundary && /^\p{Uppercase}$/u.test(firstCharacter)) &&
    previous?.role === 'assistant' &&
    turn?.status === 'running' && previous.turn_id === turn.id) {
    const content = current.payloads
      .get(previous.id)
      ?.find((payload) => payload.field === 'content')
    if (content && utf8Length(previous.content) < content.bytes) {
      throw new Error('Load the complete streaming message before applying more output.')
    }
  }
  const compactionWait = observeWait(current.compactionWait, current.session, event, performance.now())
  const result = reduceRuntimeEvent(current.session, event)
  if (event.event.kind === 'steerAccepted')
    acceptLiveSteer(result.session, event.event.payload, steerLookup)
  const setup = result.removeRuntime || result.settled || result.error
    ? undefined : sandboxSetup(current, event)
  return { transcript: { ...current, session: result.session, sandboxSetup: setup, compactionWait }, result }
}

/** Prepend a fetched page without replacing output received while it loaded. */
export function prependLiveHistory(
  current: LiveTranscript,
  window: TranscriptWindow,
): LiveTranscript {
  const prefixLength = window.entries.length - current.window.entries.length
  if (prefixLength <= 0 || window.revision !== current.window.revision)
    throw new Error('The transcript page no longer matches the live task.')
  const prefixWindow = { ...window, entries: window.entries.slice(0, prefixLength) }
  const prefix = materializeLiveTranscript(current.session, prefixWindow)
  const shift = prefix.session.messages.length
  const blocks = current.session.transcript_blocks.map((block) => ({
    ...block,
    after_message: block.after_message + shift,
  }))
  const earlier = prefix.session.transcript_blocks.slice()
  const lastEntry = prefixWindow.entries.at(-1)
  const nextEntry = current.window.entries[0]
  const lastBlock = earlier.at(-1)
  const firstBlock = blocks[0]
  if (
    lastEntry?.data.kind === 'activity' &&
    nextEntry?.data.kind === 'activity' &&
    lastEntry.blockIndex != null &&
    lastEntry.blockIndex === nextEntry.blockIndex &&
    lastBlock?.content.kind === 'activities' &&
    firstBlock?.content.kind === 'activities' &&
    lastBlock.after_message === firstBlock.after_message
  ) {
    earlier[earlier.length - 1] = {
      ...lastBlock,
      content: {
        kind: 'activities',
        data: [...lastBlock.content.data, ...firstBlock.content.data],
      },
    }
    blocks.shift()
  }
  return {
    sandboxSetup: current.sandboxSetup,
    compactionWait: current.compactionWait,
    session: {
      ...current.session,
      messages: [...prefix.session.messages, ...current.session.messages],
      transcript_blocks: [...earlier, ...blocks],
      turns: [
        ...new Map(
          [...prefix.session.turns, ...current.session.turns].map((turn) => [turn.id, turn]),
        ).values(),
      ].sort((a, b) => a.turn_count - b.turn_count),
    },
    window,
    entrySequences: new Map([...prefix.entrySequences, ...current.entrySequences]),
    payloads: new Map([...prefix.payloads, ...current.payloads]),
  }
}
