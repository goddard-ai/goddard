import { NSApplication } from 'one/macos/AppKit'
import { useEffect, useLayoutEffect, useMemo, useRef } from 'react'
import { subscribe } from 'onyxia/valtio'
import type { AgentSession, WakuClient } from '@waku/client'
import { automaticBriefings } from './automatic-briefing'
import type { ManualBriefing } from './manual-briefing'
import type { RemoteWorkspace } from './remote-workspace-mount'
import type { VoiceBriefingSettings } from './voice-briefing-settings'

export function useAutomaticBriefings(
  desktop: WakuClient | null,
  player: ManualBriefing | null,
  settings: VoiceBriefingSettings,
  sessions: readonly AgentSession[] | undefined,
  workspace: RemoteWorkspace | null | undefined,
  client: WakuClient | null,
  id: string | undefined,
  history: number,
  scope: string,
) {
  const enabled = settings.voice_briefing_enabled && settings.voice_briefing_autoplay
  const tracker = useMemo(
    () => (desktop && player && enabled ? automaticBriefings({ desktop, player }) : null),
    [desktop, player, enabled],
  )
  const selected = useRef({ client, id, history })
  const active = useRef(false)
  useLayoutEffect(() => () => tracker?.reset(), [tracker])
  useLayoutEffect(() => {
    selected.current = { client, id, history }
    player?.configure(settings, scope)
    tracker?.configure(settings)
    tracker?.visit(client, id, history, active.current)
    tracker?.refresh()
  }, [tracker, client, id, history, player, settings, scope])
  useLayoutEffect(() => {
    if (!tracker) return
    let live = true
    let focused = false
    let receivedFocus = false
    function update(event?: Event) {
      if (event?.type === 'focus' || event?.type === 'blur') {
        receivedFocus = true
        focused = event.type === 'focus'
      }
      active.current = focused && document.visibilityState === 'visible'
      const { client, id, history } = selected.current
      tracker?.visit(client, id, history, active.current)
    }
    window.addEventListener('focus', update)
    window.addEventListener('blur', update)
    document.addEventListener('visibilitychange', update)
    void NSApplication.shared
      .then((app) => app.isActive)
      .then((value) => {
        if (!live || receivedFocus) return
        focused = value
        update()
      })
      .catch(() => {})
    return () => {
      live = false
      active.current = false
      window.removeEventListener('focus', update)
      window.removeEventListener('blur', update)
      document.removeEventListener('visibilitychange', update)
    }
  }, [tracker])
  useEffect(() => {
    if (!tracker || !settings.voice_briefing_sleep_window) return
    let timer: ReturnType<typeof setTimeout>
    function schedule() {
      timer = setTimeout(
        () => {
          tracker?.refresh()
          schedule()
        },
        60000 - (Date.now() % 60000),
      )
    }
    schedule()
    return () => clearTimeout(timer)
  }, [tracker, settings.voice_briefing_sleep_window])
  useEffect(() => {
    if (tracker && desktop && sessions) tracker.observe(desktop, sessions)
  }, [tracker, desktop, sessions])
  useEffect(() => {
    if (!tracker || !workspace) return
    const { remotes } = workspace
    let sources = new Set<WakuClient>()
    function observe() {
      const next = new Set<WakuClient>()
      for (const [hostId, host] of Object.entries(remotes.state.hosts)) {
        const source = remotes.clientFor(hostId)
        if (!source || host.phase !== 'connected' || !host.catalog || !('type' in host.catalog))
          continue
        next.add(source)
        tracker?.observe(source, host.catalog.sessions as readonly AgentSession[])
      }
      for (const source of sources) if (!next.has(source)) tracker?.disconnect(source)
      sources = next
    }
    const release = subscribe(remotes.state, observe, true)
    observe()
    return () => {
      release()
      for (const source of sources) tracker.disconnect(source)
    }
  }, [tracker, workspace])
}
