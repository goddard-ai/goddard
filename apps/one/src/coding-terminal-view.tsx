import { useSnapshot } from 'onyxia/valtio'
import { createButton } from 'onyxia/pandacss'
import { useContext, useMemo } from 'react'
import type { ProviderKind, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AccessIcon } from './workspace-keyboard-picker'
import { TerminalView } from './terminal-view.macos'
import type { CodingTerminals } from './coding-terminal'
import styles from './coding-terminal-view.style'

const Close = createButton(() => styles.close)
const ignore = () => {}
export function CodingTerminalView({
  client,
  kind,
  terminals,
  visible,
}: {
  client: WakuClient
  kind: ProviderKind
  terminals: CodingTerminals
  visible: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const actions = useMemo(() => new Map(), [])
  const run = useSnapshot(terminals.state).runs[kind]
  if (!run) return null
  const { id, cwd, shell, command, focus, started } = run
  const current = () => terminals.current(kind, id)
  const close = () => terminals.close(kind, id)
  return (
    <div className={styles.frame} aria-label={command.name ?? undefined}>
      {run.error && (
        <div role="alert" className={styles.error}>
          {run.error}
        </div>
      )}
      {cwd && shell && (
        <TerminalView
          key={id}
          client={client}
          id={id}
          command={command}
          commandTerminal
          cwd={cwd}
          shell={shell}
          active={visible}
          focusPane={visible}
          focusRequest={focus}
          commandTask={() => null}
          historyScope={null}
          historyId={id}
          historyAllowed={() => false}
          resume={started}
          retain={() => !!current()?.started}
          docked={false}
          escapeDeadline={0}
          terminalActions={actions}
          onStarted={() => {
            const live = current()
            if (live) live.started = true
          }}
          onTitle={ignore}
          onMissing={close}
          onShortcut={(key) => {
            if (key === 'close') close()
          }}
          onEscape={ignore}
          onFocusChange={ignore}
          onShellEvent={(event) => terminals.event(kind, id, event)}
          onExit={() => terminals.close(kind, id, true)}
          onError={(message) => {
            const live = current()
            if (live) live.error = message
          }}
          onRecovered={() => {
            const live = current()
            if (live) delete live.error
          }}
          onDisposed={ignore}
        />
      )}
      <Close type="button" aria-label={desktopText(locale, 'common.close')} onClick={close}>
        <AccessIcon icon="x" size={12} />
      </Close>
    </div>
  )
}
