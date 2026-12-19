import type { WakuClient } from '@waku/client'
import { One } from 'one'
import { ProcessInfo } from 'one/macos/Foundation'
import { useEffect, useRef, useState } from 'react'
import type { ManagedListener } from './managed-listener'
import shared from './daemon-settings-page.style'
import styles from './listener-details.style'

function Icon({ name }: { name: 'link' | 'key' | 'eye' | 'hide' | 'copy' | 'check' | 'alert' }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'link' && (
        <path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.8 1.8M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.8-1.8" />
      )}
      {name === 'key' && <path d="M14 14a6 6 0 1 0-4-4L2 18v4h4v-3h3v-3h3zM16 8h.01" />}
      {(name === 'eye' || name === 'hide') && (
        <>
          <path d="M2 12Q12 -5 22 12Q12 29 2 12Z" />
          <circle cx="12" cy="12" r="3" />
        </>
      )}
      {name === 'hide' && <path d="M2 2l20 20" />}
      {name === 'copy' && (
        <>
          <rect x="8" y="8" width="13" height="13" rx="2" />
          <path d="M15 5V3H3v12h2" />
        </>
      )}
      {name === 'check' && <path d="m4 12 5 5 11-11" />}
      {name === 'alert' && <path d="M12 3 2 21h20zM12 9v5m0 3h.01" />}
    </svg>
  )
}

export function ListenerDetails({
  listener,
  client,
  port,
  regenerate,
  searching,
}: {
  listener: ManagedListener
  client: WakuClient
  port: string
  regenerate(): void
  searching: boolean
}) {
  const [hostname, setHostname] = useState('')
  const [revealed, setRevealed] = useState(false)
  const [copied, setCopied] = useState<'url' | 'token' | 'failed' | null>(null)
  const attempt = useRef(0)
  useEffect(() => {
    setHostname(ProcessInfo.processInfo.hostName.trim() || 'this-mac')
    return () => {
      attempt.current++
    }
  }, [])
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(null), 1800)
    return () => clearTimeout(timer)
  }, [copied])
  const url = hostname ? 'ws://' + hostname + ':' + port : ''
  async function copy(kind: 'url' | 'token') {
    const id = ++attempt.current
    setCopied(null)
    try {
      const value = kind === 'url' ? url : listener.credential(client)
      if (!value || !(await One.Clipboard.setString(value))) throw new Error()
      if (id === attempt.current) setCopied(kind)
    } catch {
      if (id === attempt.current) setCopied('failed')
    }
  }
  function copyButton(kind: 'url' | 'token') {
    const done = copied === kind
    return (
      <button
        type="button"
        className={styles.button}
        aria-label={kind === 'url' ? 'Copy WebSocket URL' : 'Copy token'}
        disabled={kind === 'url' && !url}
        onClick={() => void copy(kind)}
      >
        <Icon name={done ? 'check' : 'copy'} />
        {done ? 'Copied' : 'Copy'}
      </button>
    )
  }
  return (
    <section className={styles.card}>
      <h2 className={shared.label}>Connection details</h2>
      <div className={shared.description}>
        Enter these in Goddard Web. The URL uses this machine’s local network hostname.
      </div>
      <div className={styles.rows}>
        <div className={styles.row}>
          <Icon name="link" />
          <span className={styles.label}>WebSocket URL</span>
          <span className={styles.value}>{url}</span>
          {copyButton('url')}
        </div>
        <div className={styles.row}>
          <Icon name="key" />
          <span className={styles.label}>Token</span>
          <span className={styles.value}>
            {revealed ? listener.credential(client) : '•'.repeat(32)}
          </span>
          <button
            type="button"
            className={styles.toggle}
            aria-label={revealed ? 'Hide token' : 'Reveal token'}
            onClick={() => setRevealed(!revealed)}
          >
            <Icon name={revealed ? 'hide' : 'eye'} />
          </button>
          {copyButton('token')}
          <button
            type="button"
            className={styles.button}
            onClick={() => {
              setRevealed(false)
              regenerate()
            }}
          >
            Regenerate
          </button>
        </div>
      </div>
      {copied === 'failed' && (
        <div role="alert" className={shared.retry}>
          Could not copy to clipboard.
        </div>
      )}
      {!searching && (
        <div className={styles.warning}>
          <Icon name="alert" />
          <span>
            The token grants full access to tasks, files, Git, attachments, and coding agents on
            this machine. Use WSS through a trusted TLS proxy outside a private network.
          </span>
        </div>
      )}
    </section>
  )
}
