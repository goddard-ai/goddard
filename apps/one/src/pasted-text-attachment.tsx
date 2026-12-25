import type { MessageAttachment, WakuClient } from '@waku/client'
import { TextArea, Tooltip } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { AttachmentPreview } from './attachment-preview'
import { readPastedText } from './attachments'
import styles from './pasted-text-attachment.style'
import panelStyles from './git-panel.style'
import { PastedTextContextMenu } from './pasted-text-context-menu.macos'

export type OpenPastedTextPanel = (
  client: WakuClient, attachment: MessageAttachment, current: () => boolean, restoreFocus: () => void,
) => void

export function PastedTextPanel({ client, attachment, close }: {
  client: WakuClient
  attachment: MessageAttachment
  close: () => void
}) {
  const [text, setText] = useState<string>()
  const [failed, setFailed] = useState(false)
  const closeButton = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    closeButton.current?.focus()
    let current = true
    void readPastedText(client, attachment).then(
      (value) => { if (current) setText(value) },
      () => { if (current) setFailed(true) },
    )
    return () => { current = false }
  }, [client, attachment])
  return (
    <aside
      aria-label="Pasted text"
      className={`${panelStyles.panel} ${styles.panel}`}
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing) return
        event.preventDefault()
        event.stopPropagation()
        close()
      }}
    >
      <div className={styles.panelHeader}>
        <span>Pasted text</span>
        <button ref={closeButton} type="button" className="retry-button" onClick={close}
          aria-label="Close pasted text">
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" aria-hidden="true">
            <path d="M4 4l8 8M12 4l-8 8" />
          </svg>
        </button>
      </div>
      {text !== undefined
        ? <TextArea aria-label="Pasted text content" value={text} readOnly className={styles.panelText} />
        : <div role="status">{failed ? 'Could not load pasted text.' : 'Loading pasted text…'}</div>}
    </aside>
  )
}

export function PastedTextAttachment({
  client, attachment, canReveal = false,
}: {
  client: WakuClient | null
  attachment: MessageAttachment
  canReveal?: boolean
}) {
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
      <PastedTextContextMenu path={path} canReveal={canReveal && !!client?.connected}>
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
            Pasted text
          </Tooltip.Trigger>
          <Tooltip.Popup side="top" sideOffset={4} className={styles.preview}>
            {attachment.pasted_text_preview}
          </Tooltip.Popup>
        </Tooltip.Root>
      </PastedTextContextMenu>
      {open && (
        loaded?.text != null
          ? <pre className={styles.body} tabIndex={0} aria-label="Pasted text">{loaded.text}</pre>
          : <div className={styles.body} role="status">
              {loaded ? 'Could not load pasted text.' : 'Loading pasted text…'}
            </div>
      )}
    </div>
  )
}
