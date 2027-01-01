import { DesktopSidePanel } from './desktop-side-panel'
import type { MessageAttachment, WakuClient } from '@waku/client'
import { TextArea, Tooltip } from 'one/ui'
import { DesktopLanguage, desktopText } from './desktop-language'
import { useContext, useEffect, useState } from 'react'
import { AttachmentPreview } from './attachment-preview'
import { readPastedText } from './attachments'
import styles from './pasted-text-attachment.style'
import type { PastedTextTab } from './panel-tabs'
import { SurfaceStrip } from './surface-chooser'
import { AttachmentContextMenu } from './attachment-context-menu.macos'

export type OpenPastedTextPanel = (
  client: WakuClient, source: PastedTextTab['source'], current: () => boolean, restoreFocus: () => void,
) => void

function PastedTextDocument(tab: PastedTextTab) {
  const locale = useContext(DesktopLanguage)
  return 'messageId' in tab.source || 'revision' in tab.source
    ? <TextArea aria-label={desktopText(locale, 'a11y.pasted_text')} value={tab.source.text} readOnly className={styles.panelText} />
    : <BlobDocument client={tab.client} attachment={tab.source} current={tab.current} />
}

function BlobDocument({ client, attachment, current: valid }: {
  client: WakuClient
  attachment: MessageAttachment
  current: () => boolean
}) {
  const locale = useContext(DesktopLanguage)
  const [text, setText] = useState<string>()
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let current = true
    void readPastedText(client, attachment).then(
      (value) => { if (current && valid()) setText(value) },
      () => { if (current && valid()) setFailed(true) },
    )
    return () => { current = false }
  }, [client, attachment])
  return text !== undefined
    ? <TextArea aria-label={desktopText(locale, 'a11y.pasted_text')} value={text} readOnly className={styles.panelText} />
    : <div className={styles.status} role="status">{failed ? 'Could not load pasted text.' : 'Loading pasted text…'}</div>
}

export function PastedTextPanel({ tabs, active, close }: {
  tabs: PastedTextTab[]
  active?: string
  close: (tab: PastedTextTab) => void
}) {
  const locale = useContext(DesktopLanguage)
  const selected = tabs.find(tab => tab.id === active)
  return (
    <DesktopSidePanel
      surface="paste"
      data-pasted-text-panel=""
      hidden={!selected}
      aria-label={desktopText(locale, 'a11y.pasted_text')}
      className={styles.panel}
      onKeyDown={(event) => {
        if (!selected || event.defaultPrevented || event.key !== 'Escape' || event.nativeEvent.isComposing) return
        event.preventDefault()
        event.stopPropagation()
        close(selected)
      }}
    >
      {selected && <SurfaceStrip focusActive />}
      {tabs.map(tab => (
        <div key={tab.id} hidden={tab !== selected} className={styles.tabPanel}>
          <PastedTextDocument {...tab} />
        </div>
      ))}
    </DesktopSidePanel>
  )
}

export function PastedTextAttachment({
  client, attachment, canReveal = false,
}: {
  client: WakuClient | null
  attachment: MessageAttachment
  canReveal?: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const [open, setOpen] = useState(false)
  const [result, setResult] = useState<{
    client: WakuClient | null
    reference: MessageAttachment['blob_reference']
    path: string
    text: string | null
  } | null>(null)
  const { blob_reference: reference, path } = attachment
  useEffect(() => {
    if (!open) return
    let current = true
    setResult(null)
    const finish = (text: string | null) => {
      if (current) setResult({ client, reference, path, text })
    }
    if (client?.connected) void readPastedText(client, attachment).then(finish, () => finish(null))
    else finish(null)
    return () => { current = false }
  }, [open, client, reference, path])
  const loaded = result?.client === client && result.reference === reference && result.path === path
    ? result : null
  return (
    <div className={styles.root}>
      <AttachmentContextMenu path={path} canReveal={canReveal && !!client?.connected}>
        <Tooltip.Root disabled={!attachment.pasted_text_preview}>
          <Tooltip.Trigger
            className={styles.chip}
            aria-expanded={open}
            onClick={() => {
              setResult(null)
              setOpen(!open)
            }}
          >
            <AttachmentPreview client={client} attachment={attachment} transcript />
            {desktopText(locale, 'composer.pasted_block')}
          </Tooltip.Trigger>
          <Tooltip.Popup side="top" sideOffset={4} className={styles.preview}>
            {attachment.pasted_text_preview}
          </Tooltip.Popup>
        </Tooltip.Root>
      </AttachmentContextMenu>
      {open && (
        loaded?.text != null
          ? <pre className={styles.body} tabIndex={0} aria-label={desktopText(locale, 'a11y.pasted_text')}>{loaded.text}</pre>
          : <div className={styles.body} role="status">
              {loaded ? 'Could not load pasted text.' : 'Loading pasted text…'}
            </div>
      )}
    </div>
  )
}
