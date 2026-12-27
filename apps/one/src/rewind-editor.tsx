import { TextArea } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useState } from 'react'
import { rewindEditorKey } from './rewind-editor-key'
import styles from './rewind-editor.style'

const Cancel = createButton(() => styles.cancel)
const Send = createButton(() => styles.send)

export function RewindEditor({
  text,
  hasAttachments,
  busy,
  error,
  onChange,
  onCancel,
  onSubmit,
}: {
  text: string
  hasAttachments: boolean
  busy: boolean
  error: string | null
  onChange: (text: string) => void
  onCancel: () => void
  onSubmit: () => void
}) {
  const [emptySubmit, setEmptySubmit] = useState(false)
  const canSubmit = hasAttachments || !!text.trim()
  const notice = emptySubmit && !canSubmit ? 'The edited message cannot be empty' : error
  return (
    <div
      className={styles.editor}
      onPointerDown={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        if (rewindEditorKey(event, event.nativeEvent.isComposing) !== 'cancel') return
        event.preventDefault()
        event.stopPropagation()
        if (!busy) onCancel()
      }}
    >
      <TextArea
        autoFocus
        aria-label="Edit message"
        placeholder="Do anything…"
        rows={1}
        value={text}
        readOnly={busy}
        onValueChange={(value) => {
          setEmptySubmit(false)
          onChange(value)
        }}
        onKeyDown={(event) => {
          if (rewindEditorKey(event, event.nativeEvent.isComposing) !== 'submit') return
          event.preventDefault()
          event.stopPropagation()
          if (busy || event.repeat) return
          if (canSubmit) onSubmit()
          else setEmptySubmit(true)
        }}
        className={styles.input}
      />
      {notice && <div role="alert">{notice}</div>}
      <div className={styles.actions}>
        <Cancel type="button" disabled={busy} onClick={onCancel}>
          Cancel
        </Cancel>
        <Send type="button" disabled={busy || !canSubmit} onClick={onSubmit}>
          Send
        </Send>
      </div>
    </div>
  )
}
