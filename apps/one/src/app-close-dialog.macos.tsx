import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react'
import { useAppEvent, useWindow } from 'one/desktop'
import { NSApplication } from 'one/macos/AppKit'
import type { AgentSession } from '@waku/client'
import {
  closeMessage,
  handleWindowClose,
  closeRequests,
  closeWarning,
  type CloseIntent,
  type CloseWarning,
} from './app-close'
import { CloseDialog } from './close-dialog'
import { DesktopLanguage } from './desktop-language'
import type { DesktopTerminal } from './terminal-layout'

export function AppCloseDialog(props: {
  managed: boolean
  tasks: readonly AgentSession[]
  panes: readonly DesktopTerminal[]
}) {
  const locale = useContext(DesktopLanguage)
  const desktop = useWindow()
  const current = useRef({ props, desktop })
  useLayoutEffect(() => {
    current.current = { props, desktop }
  }, [props, desktop])
  const [dialog, setDialog] = useState<{ warning: CloseWarning; open: boolean } | null>(null)
  const warning = dialog?.open ? dialog.warning : null
  const dismiss = useCallback(
    () => setDialog((previous) => previous && { ...previous, open: false }),
    [],
  )
  const requests = useMemo(closeRequests, [])
  useEffect(() => () => requests.cancel(), [requests])
  const request = useCallback(
    (intent: CloseIntent) => {
      const { managed, tasks, panes } = current.current.props
      const next = closeWarning(intent, managed, tasks, panes)
      if (next) setDialog({ warning: next, open: true })
      else dismiss()
      return requests.ask(next)
    },
    [requests, dismiss],
  )

  // Keep this handler stable while One iterates its listeners awaiting our reply.
  useAppEvent(
    'beforeQuit',
    useCallback(() => request('quit'), [request]),
  )
  useEffect(
    () =>
      current.current.desktop.onCloseRequest(() =>
        handleWindowClose(request('hide'), async () => (await NSApplication.shared).hide(null)),
      ),
    [request],
  )

  function answer(allowed: boolean) {
    if (requests.answer(warning, allowed)) dismiss()
  }
  useEffect(() => {
    if (warning?.intent !== 'quit') return
    let active = true
    void NSApplication.shared
      .then(async (app) => {
        if ((await app.isHidden) && active) await app.unhide(null)
        if (active && current.current.desktop.state.mode === 'minimized')
          await current.current.desktop.focus()
      })
      .catch(() => {
        if (active && requests.answer(warning, false)) dismiss()
      })
    return () => {
      active = false
    }
  }, [warning, requests, dismiss])

  if (!dialog) return null
  return (
    <CloseDialog
      kind="app"
      request={warning}
      {...closeMessage(locale, dialog.warning)}
      icon={dialog.warning.intent === 'quit' ? 'power' : 'hide'}
      confirm={() => answer(true)}
      cancel={() => answer(false)}
    />
  )
}
