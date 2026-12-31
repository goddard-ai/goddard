import type { WakuClient } from '@waku/client'
import {
  beginGitOperation,
  pendingGitOperation,
  watchGitOperation,
  type commitStatus,
} from './git-operation'

type Scope = {
  client: Pick<WakuClient, 'connected' | 'subscribeConnectionState'>
  checkout: string
  current: () => boolean
}

// A completed Git operation or a reconnected socket can look idle again by
// the time the next read resolves. Keep that interruption for this review.
export function watchCommitReview(scope: Scope, invalidate?: () => void) {
  const { client, checkout } = scope
  let active = true
  let stopped = false
  let acquiring = false
  function expire() {
    if (!active) return
    active = false
    invalidate?.()
  }
  const stopConnection = client.subscribeConnectionState((state) => {
    if (state !== 'connected') expire()
  })
  const stopOperation = watchGitOperation(checkout, () => {
    if (!acquiring && pendingGitOperation(checkout)) expire()
  })
  if (pendingGitOperation(checkout)) expire()
  function current() {
    return active && client.connected && scope.current()
  }
  return {
    current,
    begin(action: keyof typeof commitStatus) {
      if (!current()) return null
      // beginGitOperation notifies synchronously, including this observer.
      acquiring = true
      try {
        return beginGitOperation(checkout, action)
      } finally {
        acquiring = false
      }
    },
    stop() {
      if (stopped) return
      stopped = true
      active = false
      stopConnection()
      stopOperation()
    },
  }
}
