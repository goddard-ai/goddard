import { AlertDialog, Input } from 'one/ui'
import { useState } from 'react'
import { promptTemplateDirectory, savePromptTemplate } from './prompt-template-files.macos'
import { promptTemplateName } from './prompt-template-name'
import styles from './prompt-template-dialog.style'

export function PromptTemplateDialog({ body, close, saved }: {
  body: string
  close(): void
  saved(name: string): void
}) {
  const [name, setName] = useState('')
  const [error, setError] = useState<string | null>(null)
  const slug = promptTemplateName(name)
  function save() {
    try {
      saved(savePromptTemplate(promptTemplateDirectory(), name, body))
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not save the prompt template.')
    }
  }
  return (
    <AlertDialog.Root open onOpenChange={(open) => { if (!open) close() }}>
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup className={styles.popup}>
          <AlertDialog.Title>Save as prompt template</AlertDialog.Title>
          <Input
            autoFocus
            aria-label="Prompt name"
            placeholder="Name this prompt…"
            value={name}
            onValueChange={(text) => { setName(text); setError(null) }}
            onKeyDown={(event) => {
              if (event.key !== 'Enter' || event.nativeEvent.isComposing || !slug) return
              event.preventDefault()
              save()
            }}
          />
          {slug && <p>/{slug}</p>}
          {error && <p role="alert">{error}</p>}
          <div className={styles.actions}>
            <AlertDialog.Close>Cancel</AlertDialog.Close>
            <button type="button" disabled={!slug} onClick={save}>Save</button>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
