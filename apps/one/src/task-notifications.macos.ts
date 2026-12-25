import { remoteTaskNotificationId } from './task-notification-target'
import { One } from 'one'
import { NSApplication } from 'one/macos/AppKit'
import type { AgentSession, Project, SequencedEvent, WakuClient } from '@waku/client'
import { playCompletionSound } from './completion-sound.macos'

type Preferences = {
  notifyTurnFinished: boolean
  notifyWaitingInput: boolean
  completionSoundEnabled: boolean
  completionSound: string
  completionSoundVolume: number
  starredCompletionSound: boolean
}

type TaskSummary = Pick<AgentSession, 'id' | 'project_id' | 'status' | 'title' | 'auto_title' | 'boss_managed'>
type ProjectSummary = Pick<Project, 'id' | 'starred'>

/** Notify on observed task transitions, not on the initial workspace snapshot. */
export function createTaskNotifications(
  preferences: () => Preferences,
  daemonIdentity?: string,
  remote?: { hostId: string; scope: () => Promise<string | null> },
) {
  let previous: Map<string, AgentSession['status']> | undefined
  let generation = 0
  let currentTasks = new Map<string, TaskSummary>()
  const transitions = new Map<string, number>()
  let transitionSequence = 0
  let currentProjects: readonly ProjectSummary[] = []
  let selected: string | null = null
  let focusedProject: string | null = null
  const seenRequests = new Set<string>()
  const pendingRequests = new Set<string>()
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
    currentTasks.clear()
    transitions.clear()
    currentProjects = []
    selected = null
    focusedProject = null
    pendingRequests.clear()
    generation++
  }
  function observe(
    tasks: readonly TaskSummary[],
    projects: readonly ProjectSummary[],
    selectedTaskId: string | null,
    client: WakuClient,
    focusedProjectId: string | null,
  ) {
    const before = previous
    currentTasks = new Map(tasks.map((task) => [task.id, task]))
    for (const id of transitions.keys()) if (!currentTasks.has(id)) transitions.delete(id)
    currentProjects = projects
    selected = selectedTaskId
    focusedProject = focusedProjectId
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
      const version = ++transitionSequence
      transitions.set(task.id, version)
      if (
        settled &&
        preferences().completionSoundEnabled &&
        task.id !== selected &&
        !task.boss_managed
      ) {
        const request = generation
        void (async () => {
          const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
          if (
            request !== generation ||
            transitions.get(task.id) !== version ||
            response.type !== 'session' ||
            !response.session
          )
            return
          const latest = response.session
          const prefs = preferences()
          if (
            !prefs.completionSoundEnabled ||
            latest.id === selected ||
            (focusedProject != null && latest.project_id !== focusedProject) ||
            latest.archived_at ||
            latest.boss_managed ||
            latest.queued_messages?.length ||
            latest.status !== task.status ||
            !currentTasks.has(task.id)
          )
            return
          const starred = currentProjects.some(
            (project) => project.id === latest.project_id && project.starred,
          )
          const sound = starred && prefs.starredCompletionSound ? 'crystal' : prefs.completionSound
          await playCompletionSound(sound, prefs.completionSoundVolume)
        })().catch(() => {})
      }
      if ((!daemonIdentity && !remote) || (!waiting && !finished)) continue
      const request = generation
      void (async () => {
        const app = await NSApplication.shared
        if (
          (await app.isActive) ||
          request !== generation ||
          transitions.get(task.id) !== version
        )
          return
        const remoteScope = await remote?.scope()
        if ((remote && !remoteScope) || request !== generation || transitions.get(task.id) !== version) return
        const granted = await ensurePermission()
        if (
          !granted ||
          (await app.isActive) ||
          request !== generation ||
          transitions.get(task.id) !== version ||
          (waiting && focusedProject !== null && task.project_id !== focusedProject) ||
          (waiting ? !preferences().notifyWaitingInput : !preferences().notifyTurnFinished)
        )
          return
        await One.Notifications.schedule({
          identifier: remoteScope ? remoteTaskNotificationId(remoteScope, task.id) : `task-${task.id}`,
          content: {
            title: task.title.trim() || task.auto_title?.trim() || 'New task',
            body: waiting
              ? 'Waiting for input'
              : task.status === 'idle'
                ? 'Turn completed'
                : 'Stopped',
            data: remote && remoteScope
              ? { taskId: task.id, remoteHostId: remote.hostId, remoteScope }
              : { taskId: task.id, daemonIdentity },
            sound: true,
          },
          trigger: null,
        })
      })().catch(() => {})
    }
  }
  function observeControl(event: SequencedEvent, client: WakuClient) {
    const prefix = `${event.epoch}:${event.runtimeId}:`
    if (event.event.kind === 'processExited') {
      for (const key of pendingRequests) if (key.startsWith(prefix)) pendingRequests.delete(key)
      return
    }
    const payload = event.event.payload
    if (
      !payload ||
      typeof payload !== 'object' ||
      Array.isArray(payload) ||
      typeof payload.requestId !== 'string'
    )
      return
    const key = `${prefix}${payload.requestId}`
    if (event.event.kind === 'requestSettled') {
      pendingRequests.delete(key)
      return
    }
    if (event.event.kind !== 'permission' || seenRequests.has(key)) return
    seenRequests.add(key)
    pendingRequests.add(key)
    if (seenRequests.size > 1000) {
      const oldest = seenRequests.values().next().value!
      seenRequests.delete(oldest)
      pendingRequests.delete(oldest)
    }
    const task = currentTasks.get(event.sessionId)
    if (!task || task.id === selected || task.boss_managed) return
    const request = generation
    void (async () => {
      // Catalog projections omit queued messages. Re-read detail before deciding
      // whether the desktop's attention sound is eligible.
      const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
      if (
        request !== generation ||
        !pendingRequests.has(key) ||
        response.type !== 'session' ||
        !response.session
      )
        return
      const latest = response.session
      const prefs = preferences()
      if (
        !prefs.completionSoundEnabled ||
        latest.archived_at ||
        latest.id === selected ||
        (focusedProject != null && latest.project_id !== focusedProject) ||
        latest.boss_managed ||
        latest.queued_messages?.length
      )
        return
      const starred = currentProjects.some(
        (project) => project.id === latest.project_id && project.starred,
      )
      const sound = starred && prefs.starredCompletionSound ? 'crystal' : prefs.completionSound
      await playCompletionSound(sound, prefs.completionSoundVolume)
    })().catch(() => {})
  }
  return { observe, observeControl, reset }
}
