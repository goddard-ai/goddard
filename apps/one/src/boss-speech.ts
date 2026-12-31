import type { BossSpeechRequest, WakuClient } from '@waku/client'

type Source = Pick<WakuClient, 'subscribeBossSpeech' | 'connected'>

// A supervisor may broadcast the same request over more than one connection.
// Remember IDs across task changes, including when no transcript is selected.
export function bossSpeechEvents() {
  const seen = new Set<string>()
  function subscribe<T extends Source>(
    source: T,
    current: () => boolean,
    receive: (source: T, request: BossSpeechRequest) => void,
  ) {
    let active = true
    const release = source.subscribeBossSpeech((request) => {
      if (!active || !source.connected || !current() || seen.has(request.requestId)) return
      seen.add(request.requestId)
      if (seen.size > 64) seen.delete(seen.values().next().value!)
      receive(source, request)
    })
    return () => {
      active = false
      release()
    }
  }
  return { subscribe }
}
