import { desktopText, type DesktopLocale } from './desktop-language'
import { notificationId, type NotificationProfile } from './notification-profile'
import { remoteTaskNotificationId } from './task-notification-target'
import type { One } from 'one'
import type { AgentSession, Project, SequencedEvent, WakuClient } from '@waku/client'

export type TaskNotificationPreferences = {
  notifyTurnFinished: boolean
  notifyWaitingInput: boolean
  completionSoundEnabled: boolean
  completionSound: string
  completionSoundVolume: number
  starredCompletionSound: boolean
}

export type TaskNotificationSettings = TaskNotificationPreferences & { locale?: DesktopLocale }
type BannerMessage =
  | 'status_markers.awaiting_input'
  | 'session.turn_completed'
  | 'session.stopped'
  | 'session.waiting_for_approval'
  | 'session.waiting_for_answer'

type TaskSummary = Pick<AgentSession, 'id' | 'project_id' | 'status' | 'title' | 'auto_title' | 'boss_managed'>
type ProjectSummary = Pick<Project, 'id' | 'starred'>

/** Notify on observed task transitions, not on the initial workspace snapshot. */
export function createTaskNotificationObserver(
  delivery: {
    notifications: Pick<typeof One.Notifications, 'getPermissions' | 'requestPermissions' | 'schedule'>
    isActive: () => Promise<boolean>
    playSound: (sound: string, volume: number) => Promise<void>
  },
  preferences: () => TaskNotificationSettings,
  profile?: NotificationProfile,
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
  const seenRequests = new Map<string, string>()
  const pendingRequests = new Set<string>()
  const latestRequest = new Map<string, { key: string; permission: boolean; delivered: boolean }>()
  let permissionRequest: Promise<boolean> | undefined
  function ensurePermission(): Promise<boolean> {
    if (permissionRequest) return permissionRequest
    const request = (async () => {
      const current = await delivery.notifications.getPermissions()
      if (current.granted) return true
      if (current.status !== 'undetermined' || !current.canAskAgain) return false
      const result = await delivery.notifications.requestPermissions({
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
    latestRequest.clear()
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
    for (const [id, entry] of latestRequest) {
      if (!pendingRequests.has(entry.key) || (entry.delivered && !currentTasks.has(id))) {
        latestRequest.delete(id)
      }
    }
    currentProjects = projects
    selected = selectedTaskId
    focusedProject = focusedProjectId
    previous = new Map(tasks.map((task) => [task.id, task.status]))
    for (const task of tasks) deliverRequest(task, client)
    if (!before) return
    for (const task of tasks) {
      const old = before.get(task.id)
      if (!old || old === task.status) continue
      const waiting = !client.taskViewsAvailable && task.status === 'waiting' && preferences().notifyWaitingInput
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
          await delivery.playSound(sound, prefs.completionSoundVolume)
        })().catch(() => {})
      }
      if (!waiting && !finished) continue
      const request = generation
      const message = waiting
        ? 'status_markers.awaiting_input'
        : task.status === 'idle' ? 'session.turn_completed' : 'session.stopped'
      postBanner(task, message, waiting, () =>
        request === generation && transitions.get(task.id) === version)
    }
  }
  function postBanner(task: TaskSummary, message: BannerMessage, waiting: boolean, current: () => boolean) {
    if (!profile && !remote) return
    function eligible() {
      return current() &&
        (focusedProject === null || currentTasks.get(task.id)?.project_id === focusedProject) &&
        (waiting ? preferences().notifyWaitingInput : preferences().notifyTurnFinished)
    }
    if (!eligible()) return
    void (async () => {
      if ((await delivery.isActive()) || !eligible()) return
      const remoteScope = await remote?.scope()
      const daemonIdentity = await profile
      if (!eligible()) return
      const identifier = remote
        ? remoteScope && remoteTaskNotificationId(remoteScope, task.id)
        : daemonIdentity && notificationId('task', task.id, daemonIdentity)
      if (!identifier) return
      if (!(await ensurePermission()) || (await delivery.isActive()) || !eligible()) return
      const latest = currentTasks.get(task.id)
      if (!latest) return
      const locale = preferences().locale ?? 'en'
      const title = latest.title.trim() && latest.title !== 'New task' ? latest.title : latest.auto_title
      await delivery.notifications.schedule({
        identifier,
        content: {
          title: title?.trim() && title !== 'New task' ? title : desktopText(locale, 'session.new_task'),
          body: desktopText(locale, message),
          data: remote && remoteScope
            ? { taskId: task.id, remoteHostId: remote.hostId, remoteScope }
            : { taskId: task.id, daemonIdentity },
          sound: true,
        },
        trigger: null,
      })
    })().catch(() => {})
  }
  function observeControl(event: SequencedEvent, client: WakuClient) {
    const prefix = `${event.sessionId}:${event.epoch}:${event.runtimeId}:`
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
    const permission = event.event.kind === 'permission'
    const question = event.event.kind === 'userInputRequested' &&
      Array.isArray(payload.questions) && payload.questions.length > 0
    if ((!permission && !question) || seenRequests.has(key)) return
    seenRequests.set(key, event.sessionId)
    pendingRequests.add(key)
    if (seenRequests.size > 1000) {
      const [oldest, owner] = seenRequests.entries().next().value!
      seenRequests.delete(oldest)
      pendingRequests.delete(oldest)
      if (latestRequest.get(owner)?.key === oldest) latestRequest.delete(owner)
    }
    latestRequest.set(event.sessionId, { key, permission, delivered: false })
    const task = currentTasks.get(event.sessionId)
    if (task) deliverRequest(task, client)
  }

  function deliverRequest(task: TaskSummary, client: WakuClient) {
    const entry = latestRequest.get(task.id)
    if (!entry || entry.delivered || !pendingRequests.has(entry.key)) return
    entry.delivered = true
    const { key, permission } = entry
    const request = generation
    if (client.taskViewsAvailable) postBanner(
      task, permission ? 'session.waiting_for_approval' : 'session.waiting_for_answer', true,
      () => request === generation && client.connected &&
        latestRequest.get(task.id) === entry && pendingRequests.has(key),
    )
    if (!permission || task.id === selected || task.boss_managed) return
    void (async () => {
      // Catalog projections omit queued messages. Re-read detail before deciding
      // whether the desktop's attention sound is eligible.
      const response = await client.request({ type: 'hydrateSession', sessionId: task.id })
      if (
        request !== generation ||
        !pendingRequests.has(key) ||
        latestRequest.get(task.id) !== entry ||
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
      await delivery.playSound(sound, prefs.completionSoundVolume)
    })().catch(() => {})
  }
  return { observe, observeControl, reset }
}
