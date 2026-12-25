import type { AgentSession, TranscriptWindow, WakuClient } from '@waku/client'

// The daemon caps transcript windows at 512 KiB. Retry only an empty page
// with this ceiling; ordinary reads remain at the smaller 256 KiB budget.
const WINDOW_BYTES = 256 * 1024
const MAX_WINDOW_BYTES = 512 * 1024

export type SavedTranscript =
  { kind: 'window'; window: TranscriptWindow } | { kind: 'legacy'; session: AgentSession }

// The daemon advertises bounded reads in its handshake. Older daemons need
// full hydration; never interpret an RPC failure as an empty transcript.
export async function readSavedTranscript(
  client: WakuClient,
  sessionId: string,
  knownRevision?: number,
): Promise<SavedTranscript> {
  if (client.transcriptWindowsAvailable) {
    const request = {
      type: 'readTranscriptWindow',
      request: {
        sessionId,
        target: { kind: 'latest' },
        maxEntries: 64,
        maxBytes: WINDOW_BYTES,
        ...(knownRevision === undefined ? {} : { knownRevision }),
      },
    } as const
    let response = await client.request(request)
    if (
      response.type === 'transcriptWindow' &&
      response.window.sessionId === sessionId &&
      !response.window.invalidCursor &&
      !response.window.unchanged &&
      response.window.entryCount > 0 &&
      response.window.entries.length === 0
    ) {
      response = await client.request({
        ...request,
        request: { ...request.request, maxBytes: MAX_WINDOW_BYTES },
      })
    }
    if (
      response.type !== 'transcriptWindow' ||
      response.window.sessionId !== sessionId ||
      response.window.invalidCursor ||
      (response.window.unchanged &&
        (knownRevision === undefined || response.window.revision !== knownRevision))
    ) {
      throw new Error('The daemon returned an invalid transcript window.')
    }
    if (
      !response.window.unchanged &&
      response.window.entryCount > 0 &&
      response.window.entries.length === 0
    ) {
      throw new Error('The transcript could not be displayed within the history size limit.')
    }
    return { kind: 'window', window: response.window }
  }
  const response = await client.request({ type: 'hydrateSession', sessionId })
  if (response.type !== 'session' || !response.session || response.session.id !== sessionId) {
    throw new Error('The daemon could not load this task.')
  }
  return { kind: 'legacy', session: response.session }
}

/** Fetch an earlier page. A structural rewrite invalidates the old cursor,
 * so callers must replace the entire snapshot before showing more history. */
export async function readEarlierTranscriptPage(
  client: WakuClient,
  current: TranscriptWindow,
): Promise<TranscriptWindow> {
  if (!current.hasMoreBefore || !current.previous) {
    throw new Error('No earlier transcript page is available.')
  }
  const request = {
    type: 'readTranscriptWindow',
    request: {
      sessionId: current.sessionId,
      target: { kind: 'before', cursor: current.previous },
      maxEntries: 64,
      maxBytes: WINDOW_BYTES,
    },
  } as const
  let response = await client.request(request)
  if (
    response.type === 'transcriptWindow' &&
    response.window.sessionId === current.sessionId &&
    !response.window.invalidCursor &&
    !response.window.unchanged &&
    response.window.revision === current.revision &&
    response.window.entries.length === 0
  ) {
    response = await client.request({
      ...request,
      request: { ...request.request, maxBytes: MAX_WINDOW_BYTES },
    })
  }
  if (response.type !== 'transcriptWindow' || response.window.sessionId !== current.sessionId) {
    throw new Error('The daemon returned an invalid transcript page.')
  }
  const page = response.window
  if (page.invalidCursor || page.revision !== current.revision) {
    throw new Error('The transcript changed. Reload it before reading earlier history.')
  }
  if (page.unchanged || (page.hasMoreBefore && !page.previous)) {
    throw new Error('The daemon returned an incomplete transcript page.')
  }
  // A Before cursor always excludes an existing entry and points above at
  // least one earlier entry. The daemon can return an empty page when even
  // one compact entry exceeds the byte budget; it is not the end of history.
  if (page.entries.length === 0) {
    throw new Error('Earlier history could not be displayed within the history size limit.')
  }
  const firstCurrent = current.entries[0]?.seq
  if (firstCurrent !== undefined && page.entries.some((entry) => entry.seq >= firstCurrent)) {
    throw new Error('The daemon returned overlapping transcript pages.')
  }
  return page
}

export async function readEarlierTranscript(
  client: WakuClient,
  current: TranscriptWindow,
): Promise<TranscriptWindow> {
  const page = await readEarlierTranscriptPage(client, current)
  // Each page carries metadata for its own turns (and often the latest
  // turn). Keep the current snapshot's version when the same turn appears.
  const turns = new Map((page.turns ?? []).map((turn) => [turn.id, turn]))
  for (const turn of current.turns ?? []) turns.set(turn.id, turn)
  return {
    ...current,
    entries: [...page.entries, ...current.entries],
    turns: [...turns.values()],
    previous: page.previous,
    hasMoreBefore: page.hasMoreBefore,
    messageBase: page.messageBase,
  }
}

/** Load a bounded page containing a search hit, or hydrate on older daemons. */
export class MissingTranscriptEntry extends Error {
  constructor() {
    super('The matching transcript entry is no longer available.')
  }
}

export async function readTranscriptAround(
  client: WakuClient,
  sessionId: string,
  messageId: string,
): Promise<SavedTranscript> {
  if (!client.transcriptWindowsAvailable) {
    const data = await readSavedTranscript(client, sessionId)
    if (
      data.kind !== 'legacy' ||
      (!data.session.messages.some((message) => message.id === messageId) &&
        !data.session.transcript_blocks.some(
          (block) =>
            block.content.kind === 'activities' &&
            block.content.data.some((activity) => activity.id === messageId),
        ))
    )
      throw new Error('The matching transcript entry is no longer available.')
    return data
  }
  const request = {
    type: 'readTranscriptWindow',
    request: {
      sessionId,
      target: { kind: 'around', entryId: messageId },
      maxEntries: 64,
      maxBytes: WINDOW_BYTES,
    },
  } as const
  let response = await client.request(request)
  if (
    response.type === 'transcriptWindow' &&
    !response.window.entries.length &&
    !response.window.invalidCursor
  )
    response = await client.request({
      ...request,
      request: { ...request.request, maxBytes: MAX_WINDOW_BYTES },
    })
  // An invalid Around cursor means this session no longer contains the entry.
  if (
    response.type === 'transcriptWindow' &&
    response.window.sessionId === sessionId &&
    response.window.invalidCursor
  )
    throw new MissingTranscriptEntry()
  if (
    response.type !== 'transcriptWindow' ||
    response.window.sessionId !== sessionId ||
    response.window.unchanged ||
    !response.window.entries.some((entry) =>
      entry.data.kind === 'message'
        ? entry.data.message.id === messageId
        : entry.data.activity.id === messageId,
    )
  )
    throw new Error('The matching transcript entry is no longer available.')
  return { kind: 'window', window: response.window }
}
