import { useRef, useState, type KeyboardEvent } from 'react'
import { AlertDialog, Input, TextArea } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { fileOfferCommand, type FileOffer } from './friend-transfers'
import { openEditorFile } from './workspace-open-in.macos'
import { AttachmentContextMenu } from './attachment-context-menu.macos'
import styles from './friend-file-dialog.style'
import actions from './archive-dialog.style'

const Action = createButton(() => actions.row)
const paths = {
  send: 'M22 2 15 22l-4-9-9-4ZM11 13 22 2',
  cancel: 'm6 6 12 12M18 6 6 18',
  file: 'M14 2H5v20h14V7ZM14 2v6h5',
  folder: 'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2Z',
}
function Icon({ name, size = 15 }: { name: keyof typeof paths; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={paths[name]} />
    </svg>
  )
}

export function FriendFileDialog({
  offer,
  close,
  send,
}: {
  offer: FileOffer
  close(): void
  send(command: ReturnType<typeof fileOfferCommand>): void
}) {
  const file = offer.path.split('/').filter(Boolean).at(-1) || offer.path
  const [title, setTitle] = useState(file)
  const [note, setNote] = useState('')
  const [failed, setFailed] = useState(false)
  const finished = useRef(false)
  function finish(confirm: boolean) {
    if (finished.current) return
    finished.current = true
    close()
    if (confirm) send(fileOfferCommand(offer, title, note))
  }
  function submitKey(
    event: Pick<
      KeyboardEvent,
      | 'key'
      | 'shiftKey'
      | 'altKey'
      | 'defaultPrevented'
      | 'repeat'
      | 'preventDefault'
      | 'stopPropagation'
    > & { nativeEvent: { isComposing?: boolean } },
  ) {
    if (
      event.nativeEvent.isComposing ||
      event.defaultPrevented ||
      event.key !== 'Enter' ||
      event.shiftKey ||
      event.altKey
    )
      return
    event.preventDefault()
    event.stopPropagation()
    if (!event.repeat) finish(true)
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) finish(false)
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup
          className={styles.card}
          onKeyDown={(event) => {
            if (event.metaKey || event.ctrlKey) submitKey(event)
          }}
        >
          <AlertDialog.Title className={styles.heading}>
            <Icon name="send" />
            <span className={styles.label}>
              Send to {offer.friend.nickname || offer.friend.name}
            </span>
          </AlertDialog.Title>
          <AttachmentContextMenu path={offer.path} canReveal>
            <button
              type="button"
              className={styles.file}
              onClick={() =>
                void openEditorFile(offer.path, undefined).catch(() => setFailed(true))
              }
            >
              <Icon name={offer.directory ? 'folder' : 'file'} size={13} />
              <span className={styles.label}>{file}</span>
            </button>
          </AttachmentContextMenu>
          {failed && <div role="alert">Could not open the file.</div>}
          <Input
            onKeyDown={submitKey}
            autoFocus
            className={styles.title}
            aria-label="Title"
            placeholder={file}
            value={title}
            onValueChange={setTitle}
          />
          <TextArea
            onKeyDown={submitKey}
            className={styles.note}
            aria-label="Message"
            placeholder="Add a message (optional)"
            value={note}
            onValueChange={setNote}
          />
          <div className={actions.buttons}>
            <Action type="button" onClick={() => finish(true)}>
              <Icon name="send" />
              Send
            </Action>
            <Action type="button" onClick={() => finish(false)}>
              <Icon name="cancel" />
              Cancel
            </Action>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
