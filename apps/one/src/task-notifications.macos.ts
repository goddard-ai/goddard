import { One } from 'one'
import { NSApplication } from 'one/macos/AppKit'
import type { AgentSession } from '@waku/client'

type Preferences = { notifyTurnFinished: boolean; notifyWaitingInput: boolean }

/** Notify on observed task transitions, not on the initial workspace snapshot. */
export function createTaskNotifications(preferences: () => Preferences, daemonIdentity: string) {
  let previous: Map<string, AgentSession['status']> | undefined
  let generation = 0
  function reset() {
    previous = undefined
    generation++
  }
  function observe(tasks: readonly AgentSession[]) {
    const before = previous
    previous = new Map(tasks.map((task) => [task.id, task.status]))
    if (!before) return
    for (const task of tasks) {
      const old = before.get(task.id)
      if (!old || old === task.status) continue
      const waiting = task.status === 'waiting' && preferences().notifyWaitingInput
      const finished =
        ['connecting', 'working', 'waiting', 'background'].includes(old) &&
        (task.status === 'idle' || task.status === 'failed') &&
        preferences().notifyTurnFinished
      if (!waiting && !finished) continue
      const request = generation
      void (async () => {
        const app = await NSApplication.shared
        if (await app.isActive) return
        const permission = await One.Notifications.getPermissions()
        if (
          !permission.granted ||
          request !== generation ||
          previous?.get(task.id) !== task.status ||
          (waiting ? !preferences().notifyWaitingInput : !preferences().notifyTurnFinished) ||
          (await app.isActive)
        )
          return
        await One.Notifications.schedule({
          identifier: `task-${task.id}`,
          content: {
            title: task.title.trim() || task.auto_title?.trim() || 'New task',
            body: waiting
              ? 'Waiting for input'
              : task.status === 'idle'
                ? 'Turn completed'
                : 'Stopped',
            data: { taskId: task.id, daemonIdentity },
            sound: false,
          },
          trigger: null,
        })
      })().catch(() => {})
    }
  }
  return { observe, reset }
}
