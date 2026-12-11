import type { AgentSession, TranscriptWindow, WakuClient } from '@waku/client'

export type SavedTranscript =
  | { kind: 'window'; window: TranscriptWindow }
  | { kind: 'legacy'; session: AgentSession }

// The daemon advertises bounded reads in its handshake. Older daemons need
// full hydration; never interpret an RPC failure as an empty transcript.
export async function readSavedTranscript(client: WakuClient, sessionId: string): Promise<SavedTranscript> {
  if (client.transcriptWindowsAvailable) {
    const response = await client.request({
      type: 'readTranscriptWindow',
      request: { sessionId, target: { kind: 'latest' }, maxEntries: 64, maxBytes: 262144 },
    })
    if (response.type !== 'transcriptWindow' || response.window.sessionId !== sessionId || response.window.invalidCursor) {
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
