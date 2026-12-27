import { openBossSession, type AgentSession, type WakuClient } from '@waku/client'

type Source = Pick<AgentSession, 'provider' | 'model' | 'runtime_mode'>

// Opening can create a new Boss chat. Only do it while the original visit
// still owns navigation, and never retry the approval if opening fails.
export async function openPlanBoss(client: WakuClient, source: Source, current: () => boolean) {
  if (!current() || !client.connected) return
  const settings = await client.request({ type: 'getSettings' })
  if (!current() || !client.connected) return
  if (settings.type !== 'settings') throw new Error('Could not read Boss settings.')
  if (!settings.settings.boss_experiment_enabled) return
  const { session, project } = await openBossSession(client, {
    provider: source.provider,
    model: source.model,
    mode: source.runtime_mode,
  })
  if (!current() || !client.connected) return
  if (
    !session.boss_managed ||
    session.planning ||
    session.archived_at != null ||
    session.project_id !== project.id
  )
    throw new Error('The Boss chat is no longer available.')
  return session
}
