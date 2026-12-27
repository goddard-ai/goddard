import type { AgentSession } from '@waku/client'
import { providerNativeId } from './provider-session-import'

export function taskIdentifiers(task: Pick<AgentSession, 'id' | 'provider_cursor'>) {
  const thread = task.provider_cursor && providerNativeId(task.provider_cursor)
  return [
    {
      id: 'task',
      value: task.id,
      label: 'environment.task_id',
      command: 'command_palette.copy_task_id',
      copied: 'command_palette.task_id_copied',
      keywords: 'copy task id uuid identifier session debug',
    },
    ...(thread?.trim()
      ? [
          {
            id: 'thread',
            value: thread,
            label: 'environment.agent_cli_thread_id',
            command: 'command_palette.copy_agent_cli_thread_id',
            copied: 'command_palette.agent_cli_thread_id_copied',
            keywords: 'copy agent cli thread id native session uuid identifier codex claude debug',
          } as const,
        ]
      : []),
  ] as const
}
export type TaskIdentifier = ReturnType<typeof taskIdentifiers>[number]
