import { foldRetries } from './prompt-retries'
import {
  activityGroupIsLive,
  isContextCompaction,
  type ActivityItem,
  type Message,
  type PayloadDescriptor,
} from '@waku/client'
import { groupReports, type ReportRow } from './transcript-reports'
import type { SavedTranscript } from './transcript-data'
import type { LiveTranscript } from './live-transcript'
import { utf8Length } from './utf8'

export type TranscriptRow =
  | ReportRow
  | {
      kind: 'message'
      key: string
      message: Message
      partial: boolean
      localAnchor?: string | null
      payload?: PayloadDescriptor
    }
  | {
      kind: 'activity-group'
      localAnchor?: string | null
      key: string
      turnId?: string | null
      live?: boolean
      liveReasoningId?: string
      items: Array<{ activity: ActivityItem; payloads: PayloadDescriptor[] }>
    }
  | { kind: 'reasoning'; turnId?: string | null; key: string; content: string }

export function transcriptRows(data: SavedTranscript): TranscriptRow[] {
  if (data.kind === 'window') {
    const rows: TranscriptRow[] = []
    for (const entry of data.window.entries) {
      if (entry.data.kind === 'activity') {
        const key =
          entry.blockIndex == null
            ? `activity-${entry.data.activity.id}`
            : `block-${entry.blockIndex}`
        const previous = rows.at(-1)
        const item = { activity: entry.data.activity, payloads: entry.data.payloads }
        if (previous?.kind === 'activity-group' && previous.key === key) previous.items.push(item)
        else rows.push({ kind: 'activity-group', turnId: entry.turnId, key, items: [item] })
        continue
      }
      const { message, payloads } = entry.data
      if (message.hidden) {
        if (message.report_trigger)
          rows.push({ kind: 'message', key: message.id, message, partial: false })
        continue
      }
      const field = message.display_content != null ? 'displayContent' : 'content'
      const payload = payloads?.find((descriptor) => descriptor.field === field)
      const text = message.display_content ?? message.content
      const partial = Boolean(payload && utf8Length(text) < payload.bytes)
      rows.push({ kind: 'message', key: `message-${message.id}`, message, partial, payload })
    }
    const tail = data.window.entries.at(-1)
    const turn = data.window.turns?.at(-1)
    if (
      tail?.data.kind === 'activity' &&
      !data.window.hasMoreAfter &&
      activityGroupIsLive(
        turn?.status === 'running' && tail.turnId === turn.id,
        true,
        tail.afterMessage,
        data.window.messageCount,
      )
    ) {
      markLive(rows.at(-1), data.window.sessionHeader?.status)
    }
    return withoutCompaction(groupReports(foldRetries(data.window.sessionId, rows, data.window.turns)))
  }
  return sessionRows(data.session)
}

/** Render live reducer state with the loaded window's payload descriptors. */
export function liveTranscriptRows(data: LiveTranscript): TranscriptRow[] {
  const blockKeys = new Map<string, string>()
  for (const entry of data.window.entries) {
    if (entry.data.kind === 'activity') {
      blockKeys.set(
        entry.data.activity.id,
        entry.blockIndex == null
          ? `activity-${entry.data.activity.id}`
          : `block-${entry.blockIndex}`,
      )
    }
  }
  return sessionRows(data.session, data.payloads, blockKeys, !data.window.hasMoreAfter)
}

function sessionRows(
  session: Extract<SavedTranscript, { kind: 'legacy' }>['session'],
  payloads?: Map<string, PayloadDescriptor[]>,
  blockKeys?: Map<string, string>,
  includesTail = true,
): TranscriptRow[] {
  const { messages, transcript_blocks: blocks } = session
  const rows: TranscriptRow[] = []
  const byAnchor = new Map<number, Array<{ block: (typeof blocks)[number]; blockIndex: number }>>()
  blocks.forEach((block, blockIndex) => {
    const anchor = Math.min(block.after_message, messages.length)
    const group = byAnchor.get(anchor) ?? []
    group.push({ block, blockIndex })
    byAnchor.set(anchor, group)
  })
  for (let index = 0; index <= messages.length; index++) {
    for (const { block, blockIndex } of byAnchor.get(index) ?? []) {
      if (block.content.kind === 'reasoning')
        rows.push({
          kind: 'reasoning',
          turnId: block.turn_id,
          key: `reasoning-${blockIndex}`,
          content: block.content.data.content,
        })
      else if (block.content.data.length)
        rows.push({
          kind: 'activity-group',
          turnId: block.turn_id,
          key:
            blockKeys?.get(block.content.data[0]!.id) ??
            (blockKeys ? `live-block-${blockIndex}` : `block-${blockIndex}`),
          items: block.content.data.map((activity) => ({
            activity,
            payloads: payloads?.get(activity.id) ?? [],
          })),
        })
    }
    const message = messages[index]
    if (message?.hidden && message.report_trigger)
      rows.push({ kind: 'message', key: message.id, message, partial: false })
    if (message && !message.hidden) {
      const field = message.display_content != null ? 'displayContent' : 'content'
      const payload = payloads?.get(message.id)?.find((descriptor) => descriptor.field === field)
      const text = message.display_content ?? message.content
      rows.push({
        kind: 'message',
        key: `message-${message.id}`,
        message,
        partial: Boolean(payload && utf8Length(text) < payload.bytes),
        payload,
      })
    }
  }
  const tail = blocks.at(-1)
  const turn = session.turns?.at(-1)
  if (
    tail?.content.kind === 'activities' &&
    tail.content.data.length &&
    activityGroupIsLive(
      turn?.status === 'running' && tail.turn_id === turn.id,
      includesTail,
      tail.after_message,
      messages.length,
    )
  ) {
    markLive(rows.at(-1), session.status)
  }
  return withoutCompaction(groupReports(foldRetries(session.id, rows, session.turns)))
}

type ActivityGroup = Extract<TranscriptRow, { kind: 'activity-group' }>
type Item = ActivityGroup['items'][number]

function markLive(row: TranscriptRow | undefined, status?: string) {
  if (row?.kind !== 'activity-group') return
  row.live = true
  // The reducer completes reasoning when the next tool or answer starts.
  const last = row.items.at(-1)?.activity
  if (status === 'working' && last?.reasoning && !last.complete) row.liveReasoningId = last.id
}

function disclosed(expanded: ReadonlySet<string>, key: string, defaultOpen: boolean) {
  return expanded.has(key) || (defaultOpen && !expanded.has(`closed:${key}`))
}

export function groupOpen(expanded: ReadonlySet<string>, row: ActivityGroup) {
  return disclosed(
    expanded,
    row.key,
    !!row.live || row.items.some(({ activity }) => activity.tool_name === 'image_gen'),
  )
}

export function itemOpen(
  expanded: ReadonlySet<string>,
  row: ActivityGroup,
  { activity, payloads }: Item,
) {
  const image =
    activity.tool_name === 'image_gen' &&
    (!!activity.image_urls?.length ||
      payloads.some((p) => p.field === 'imageUrls' && p.available && !p.truncated && p.bytes > 0))
  return disclosed(expanded, `item-${activity.id}`, image || row.liveReasoningId === activity.id)
}

// Keep manual choices across stream updates, including collapse of an auto-open row.
export function setDisclosure(previous: ReadonlySet<string>, key: string, open: boolean) {
  const next = new Set(previous)
  next.delete(open ? `closed:${key}` : key)
  next.add(open ? key : `closed:${key}`)
  return next
}

export function hasActivityDetail({ activity, payloads }: Item, sectionCount: number) {
  if (
    sectionCount ||
    activity.reasoning?.content.trim() ||
    activity.file_changes?.length ||
    activity.image_urls?.length
  )
    return true
  return payloads.some((payload) => {
    const field = payload.field
    if (field === 'reasoning') return !activity.reasoning
    if (field === 'fileChanges' || field === 'imageUrls')
      return payload.available && !payload.truncated && payload.bytes > 0
    if (field === 'arguments' || field === 'output' || field === 'detail')
      return !payload.available || utf8Length(activity[field] ?? '') < payload.bytes
    return false
  })
}

// Filter after marking the live tail and assigning block keys. A bookkeeping-only
// block must not accidentally promote an older block to live status.
function withoutCompaction(rows: TranscriptRow[]) {
  return rows.filter((row) => {
    if (row.kind !== 'activity-group') return true
    row.items = row.items.filter(({ activity }) => !isContextCompaction(activity))
    return row.items.length > 0
  })
}
