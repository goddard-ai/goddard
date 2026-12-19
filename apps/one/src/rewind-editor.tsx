import { TextArea } from 'one/ui'
import styles from './rewind-editor.style'

export function RewindEditor({
  text,
  busy,
  error,
  onChange,
  onCancel,
  onSubmit,
}: {
  text: string
  busy: boolean
  error: string | null
  onChange: (text: string) => void
  onCancel: () => void
  onSubmit: () => void
}) {
  return (
    <div className={styles.editor}>
      <TextArea
        autoFocus
        aria-label="Edit message"
        value={text}
        readOnly={busy}
        onValueChange={onChange}
        onKeyDown={(event) => {
          if (event.key === 'Escape' && !busy) {
            event.preventDefault()
            onCancel()
          } else if (
            event.key === 'Enter' &&
            !event.shiftKey &&
            !event.altKey &&
            !event.nativeEvent.isComposing
          ) {
            event.preventDefault()
            if (!busy) onSubmit()
          }
        }}
        className={styles.input}
      />
      {error && <div role="alert">{error}</div>}
      <div className={styles.actions}>
        <button type="button" className="retry-button" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="retry-button" disabled={busy} onClick={onSubmit}>
          {busy ? 'Rewinding…' : 'Save and submit'}
        </button>
      </div>
    </div>
  )
}
