import type { MessageAttachment, WakuClient } from '@waku/client'
import { Tooltip } from 'one/ui'
import { useEffect, useState } from 'react'
import { AttachmentPreview } from './attachment-preview'
import { readPastedText } from './attachments'
import styles from './pasted-text-attachment.style'

export function PastedTextAttachment({
  client, attachment,
}: {
  client: WakuClient | null
  attachment: MessageAttachment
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
