import type { AgentSession, TranscriptWindow, WakuClient } from '@waku/client'

export type SavedTranscript =
  | { kind: 'window'; window: TranscriptWindow }
  | { kind: 'legacy'; session: AgentSession }

// The daemon advertises bounded reads in its handshake. Older daemons need
// full hydration; never interpret an RPC failure as an empty transcript.
export async function readSavedTranscript(client: WakuClient, sessionId: string, knownRevision?: number): Promise<SavedTranscript> {
  if (client.transcriptWindowsAvailable) {
    const response = await client.request({
      type: 'readTranscriptWindow',
      request: { sessionId, target: { kind: 'latest' }, maxEntries: 64, maxBytes: 262144, ...(knownRevision === undefined ? {} : { knownRevision }) },
    })
    if (response.type !== 'transcriptWindow' || response.window.sessionId !== sessionId || response.window.invalidCursor || (response.window.unchanged && (knownRevision === undefined || response.window.revision !== knownRevision))) {
      throw new Error('The daemon returned an invalid transcript window.')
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
export async function readEarlierTranscript(client: WakuClient, current: TranscriptWindow): Promise<TranscriptWindow> {
  if (!current.hasMoreBefore || !current.previous) {
    throw new Error('No earlier transcript page is available.')
  }
  const response = await client.request({
    type: 'readTranscriptWindow',
    request: {
      sessionId: current.sessionId,
      target: { kind: 'before', cursor: current.previous },
      maxEntries: 64,
      maxBytes: 262144,
    },
  })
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
  const firstCurrent = current.entries[0]?.seq
  if (firstCurrent !== undefined && page.entries.some((entry) => entry.seq >= firstCurrent)) {
    throw new Error('The daemon returned overlapping transcript pages.')
  }
  return {
    ...current,
    entries: [...page.entries, ...current.entries],
    previous: page.previous,
    hasMoreBefore: page.hasMoreBefore,
    messageBase: page.messageBase,
  }
}
