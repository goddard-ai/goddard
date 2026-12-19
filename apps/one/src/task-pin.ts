import type { AgentSession, WakuClient } from '@waku/client'

export async function applyTaskPin(
  client: WakuClient,
  task: Pick<
    AgentSession,
    'id' | 'metadata_revision' | 'dormant_at' | 'dormant_exempt_until' | 'pinned_at'
  >,
  clientId: string,
  generation: number,
) {
  const placement = {
    type: 'placement' as const,
    dormant_at: task.dormant_at ?? null,
    dormant_exempt_until: task.dormant_exempt_until ?? null,
    pinned_at: task.pinned_at ?? null,
  }
  const response = await client.request({
    type: 'applySidebarIntent',
    intent: {
      client_id: clientId,
      generation,
      operation_id: crypto.randomUUID(),
      expected_revision: task.metadata_revision ?? 0,
      expected: { type: 'task', id: task.id, edit: placement },
      edit: {
        type: 'task',
        id: task.id,
        edit: {
          ...placement,
          pinned_at: task.pinned_at == null ? Math.floor(Date.now() / 1000) : null,
        },
      },
    },
  })
  if (response.type !== 'sidebarIntent' || response.result.type !== 'task')
    throw new Error(
      response.type === 'sidebarIntent' && response.result.type === 'blocked'
        ? response.result.reason
        : 'Could not update the task pin.',
    )
}
