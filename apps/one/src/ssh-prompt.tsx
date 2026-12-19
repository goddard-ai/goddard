import { AlertDialog, Input } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef } from 'react'
import { sshPrompts } from './ssh-prompt-store'
import styles from './ssh-prompt.style'

export function SshPrompt() {
  const { current } = useSnapshot(sshPrompts.state)
  return current ? <PromptCard key={current.id} {...current} /> : null
}

function PromptCard({ id, prompt }: { id: number; prompt: string }) {
  const password = useRef('')
  useEffect(
    () => () => {
      password.current = ''
      sshPrompts.answer(id, null)
    },
    [id],
  )
  function respond(cancel: boolean) {
    sshPrompts.answer(id, cancel ? null : password.current)
    password.current = ''
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) respond(true)
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup className={styles.card}>
          <div
            onKeyDown={(event) => {
              event.stopPropagation()
              if (event.key === 'Escape') {
                event.preventDefault()
                respond(true)
              }
            }}
          >
            <AlertDialog.Title className={styles.title}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <rect x="2" y="2" width="20" height="8" rx="2" />
                <rect x="2" y="14" width="20" height="8" rx="2" />
                <path d="M6 6h.01M6 18h.01" />
              </svg>
              SSH authentication
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {prompt}
            </AlertDialog.Description>
            <div className={styles.field}>
              <Input
                type="password"
                autoFocus
                aria-label="Password or passphrase"
                placeholder="Password or passphrase"
                className={styles.input}
                onValueChange={(value) => {
                  password.current = value
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                    event.preventDefault()
                    respond(false)
                  }
                }}
              />
            </div>
            <div className={styles.buttons}>
              <button type="button" className={styles.button} onClick={() => respond(true)}>
                Cancel
              </button>
              <button type="button" className={styles.button} onClick={() => respond(false)}>
                Connect
              </button>
            </div>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}
