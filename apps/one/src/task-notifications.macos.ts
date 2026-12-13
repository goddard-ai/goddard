import { One } from 'one'
import { NSApplication } from 'one/macos/AppKit'
import type { AgentSession, Project } from '@waku/client'
import { playCompletionSound } from './completion-sound.macos'

type Preferences = {
  notifyTurnFinished: boolean
  notifyWaitingInput: boolean
  completionSoundEnabled: boolean
  completionSound: string
  completionSoundVolume: number
  starredCompletionSound: boolean
}

/** Notify on observed task transitions, not on the initial workspace snapshot. */
export function createTaskNotifications(preferences: () => Preferences, daemonIdentity: string) {
  let previous: Map<string, AgentSession['status']> | undefined
  let generation = 0
  let permissionRequest: Promise<boolean> | undefined
  function ensurePermission(): Promise<boolean> {
    if (permissionRequest) return permissionRequest
    const request = (async () => {
      const current = await One.Notifications.getPermissions()
      if (current.granted) return true
      if (current.status !== 'undetermined' || !current.canAskAgain) return false
      const result = await One.Notifications.requestPermissions({
        ios: { allowAlert: true, allowSound: true },
      })
      return result.granted
    })()
    permissionRequest = request
    void request
      .finally(() => {
        if (permissionRequest === request) permissionRequest = undefined
      })
      .catch(() => {})
    return request
  }
  function reset() {
    previous = undefined
    generation++
  }
  function observe(
    tasks: readonly AgentSession[],
    projects: readonly Project[],
    selectedTaskId: string | null,
  ) {
    const before = previous
    previous = new Map(tasks.map((task) => [task.id, task.status]))
    if (!before) return
    for (const task of tasks) {
      const old = before.get(task.id)
      if (!old || old === task.status) continue
      const waiting = task.status === 'waiting' && preferences().notifyWaitingInput
      const settled =
        ['connecting', 'working', 'waiting', 'background'].includes(old) &&
        (task.status === 'idle' || task.status === 'failed')
      const finished = settled && preferences().notifyTurnFinished
      const prefs = preferences()
      if (
        settled &&
        prefs.completionSoundEnabled &&
        task.id !== selectedTaskId &&
        !task.boss_managed &&
        !task.queued_messages?.length
      ) {
        const starred = projects.some(
          (project) => project.id === task.project_id && project.starred,
        )
        const sound = starred && prefs.starredCompletionSound ? 'crystal' : prefs.completionSound
        void playCompletionSound(sound, prefs.completionSoundVolume).catch(() => {})
      }
      if (!waiting && !finished) continue
      const request = generation
      void (async () => {
        const app = await NSApplication.shared
        if (
          (await app.isActive) ||
          request !== generation ||
          previous?.get(task.id) !== task.status
        )
          return
        const granted = await ensurePermission()
        if (
          !granted ||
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
