import { SettingTitle } from './setting-title'
import { One } from 'one'
import { useEffect, useState } from 'react'
import styles from './build-card.style'
import shared from './daemon-settings-page.style'

function BuildRow({ name, value }: { name: string; value: string }) {
  const [feedback, setFeedback] = useState('Copy')
  useEffect(() => {
    if (feedback === 'Copy') return
    const timer = setTimeout(() => setFeedback('Copy'), 1800)
    return () => clearTimeout(timer)
  }, [feedback])
  async function copy() {
    try {
      setFeedback((await One.Clipboard.setString(value)) ? 'Copied' : 'Retry')
    } catch {
      setFeedback('Retry')
    }
  }
  return (
    <div className={styles.row}>
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        aria-hidden="true"
      >
        {name === 'App' ? (
          <path d="M4 17V4h16v13M2 20h20l-2-3H4z" />
        ) : (
          <>
            <rect x="2" y="2" width="20" height="8" rx="2" />
            <rect x="2" y="14" width="20" height="8" rx="2" />
            <path d="M6 6h1M6 18h1" />
          </>
        )}
      </svg>
      <span className={styles.label}>
        <SettingTitle>{name}</SettingTitle>
      </span>
      <span className={styles.value}>{value}</span>
      <button
        type="button"
        className={styles.copy}
        disabled={value === 'Disconnected'}
        aria-label={'Copy ' + name + ' build'}
        onClick={() => void copy()}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          {feedback === 'Copied' ? (
            <path d="m4 12 5 5 11-11" />
          ) : (
            <>
              <rect x="8" y="8" width="13" height="13" rx="2" />
              <path d="M15 5V3H3v12h2" />
            </>
          )}
        </svg>
        {feedback}
      </button>
    </div>
  )
}

export function BuildCard({ rows }: { rows: { name: string; value: string }[] }) {
  return (
    <section className={styles.card}>
      <div className={styles.header}>
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="m12 10-10 10 2 2 10-10M7 5l3-3 5 2 7 7-4 4-7-7z" />
        </svg>
        <div>
          <h2 className={shared.label}>
            <SettingTitle>Build</SettingTitle>
          </h2>
          <div className={shared.description}>
            The commits this app and the connected daemon were built from.
          </div>
        </div>
      </div>
      {rows.map((row) => (
        <BuildRow key={row.name + row.value} {...row} />
      ))}
    </section>
  )
}
