import { openManagedChat } from './managed-chats'
import type { AgentSession, WakuClient } from '@waku/client'

type Source = Pick<AgentSession, 'provider' | 'model' | 'runtime_mode'>

// Opening can create a new Boss chat. Only do it while the original visit
// still owns navigation, and never retry the approval if opening fails.
export async function openPlanBoss(client: WakuClient, source: Source, current: () => boolean) {
  return (await openManagedChat(client, 'boss', source, current))?.session
}
