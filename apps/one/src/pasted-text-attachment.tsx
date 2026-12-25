import { DesktopFilesPanel } from './desktop-files-panel'
import type { MessageAttachment, WakuClient } from '@waku/client'
import { Tabs, TextArea, Tooltip } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { AttachmentPreview } from './attachment-preview'
import { readPastedText } from './attachments'
import styles from './pasted-text-attachment.style'
import panelStyles from './git-panel.style'
import { AttachmentContextMenu } from './attachment-context-menu.macos'

export type OpenPastedTextPanel = (
  client: WakuClient, attachment: MessageAttachment, current: () => boolean, restoreFocus: () => void,
) => void

export type PastedTextTab = {
  id: string
  client: WakuClient
  attachment: MessageAttachment
  current: () => boolean
  restoreFocus: () => void
}

function PastedTextDocument({ client, attachment }: PastedTextTab) {
  const [text, setText] = useState<string>()
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let current = true
    void readPastedText(client, attachment).then(
      (value) => { if (current) setText(value) },
      () => { if (current) setFailed(true) },
    )
    return () => { current = false }
  }, [client, attachment])
  return text !== undefined
    ? <TextArea aria-label="Pasted text content" value={text} readOnly className={styles.panelText} />
    : <div role="status">{failed ? 'Could not load pasted text.' : 'Loading pasted text…'}</div>
}

export function PastedTextPanel({ tabs, active, select, close }: {
  tabs: PastedTextTab[]
  active: string
  select: (id: string) => void
  close: (id: string) => void
}) {
  const activeTab = useRef<HTMLElement | null>(null)
  useEffect(() => { activeTab.current?.focus() }, [active])
  return (
    <DesktopFilesPanel
      aria-label="Pasted text"
      className={panelStyles.panel + ' ' + styles.panel}
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing) return
        event.preventDefault()
        event.stopPropagation()
        close(active)
      }}
    >
      <Tabs.Root className={styles.tabs} value={active} onValueChange={select}>
        <Tabs.List aria-label="Pasted text tabs" className={styles.tabList}>
          {tabs.map((tab, index) => (
            <Tabs.Tab
              key={tab.id}
              value={tab.id}
              ref={tab.id === active ? activeTab : undefined}
              className={styles.tab}
              aria-label={'Pasted text ' + (index + 1)}
              closeLabel={'Close pasted text ' + (index + 1)}
              onClose={() => close(tab.id)}
            >
              Pasted text
            </Tabs.Tab>
          ))}
        </Tabs.List>
        {tabs.map((tab) => (
          <Tabs.Panel key={tab.id} value={tab.id} keepMounted className={styles.tabPanel}>
            <PastedTextDocument {...tab} />
          </Tabs.Panel>
        ))}
      </Tabs.Root>
    </DesktopFilesPanel>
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
            Pasted text
          </Tooltip.Trigger>
          <Tooltip.Popup side="top" sideOffset={4} className={styles.preview}>
            {attachment.pasted_text_preview}
          </Tooltip.Popup>
        </Tooltip.Root>
      </AttachmentContextMenu>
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
