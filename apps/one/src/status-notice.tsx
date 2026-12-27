import type { ProviderKind } from '@waku/client'
import { Tooltip } from 'one/ui'
import { ProviderMark } from './provider-mark'
import { providers } from './sidebar-model-detail'
import { noticeParts, type noticeLayout } from './transcript-notice'
import styles from './status-notice.style'
import transcript from './transcript-view.style'

type Layout = NonNullable<ReturnType<typeof noticeLayout>>
const octagon = 'M8 2h8l6 6v8l-6 6H8l-6-6V8Z'
const circle = 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0Z'
const alert = 'M12 8v5m0 3v.1'
const paths = {
  stopped:
    'M7 12V5a1.5 1.5 0 0 1 3 0v6-8a1.5 1.5 0 0 1 3 0v8-7a1.5 1.5 0 0 1 3 0v7-5a1.5 1.5 0 0 1 3 0v9a7 7 0 0 1-12 5l-5-7a2 2 0 0 1 3-2l2 2Z',
  completed: circle + 'M8 12l3 3 5-6',
  stoppedBeforeResponse: octagon + 'M9 9l6 6m0-6-6 6',
  outOfContext: 'M2 6h17v12H2ZM22 10v4M6 10v4',
  declined: circle + 'M5 5l14 14',
  stoppedWithReason: octagon + alert,
  exited: 'M12 5l2-2m3 4 2-2M8 12l4 4-4 4-4-4ZM4 20l-2 2M14 10l-2 2m-2-4-3 3M16 2l6 6M2 2l20 20',
  interrupted: octagon + alert,
  startFailed: circle + alert,
  error: 'M12 3 1 21h22Z M12 10v4m0 3v.1',
  goal: 'M21 12a9 9 0 1 1-9-9M17 12a5 5 0 1 1-5-5M12 12l9-9m-5 1v4h4',
  projectSwitched: 'M2 5h7l2 2h11v13H2Z',
} satisfies Record<Exclude<Layout['status'], 'modelSwitched' | undefined>, string>
const cacheInfo = "The prompt cache usually can't be reused across models, which can increase cost."

function Mark({
  status,
  provider,
  size,
}: {
  status: NonNullable<Layout['status']>
  provider: ProviderKind
  size: number
}) {
  if (status === 'modelSwitched')
    return <ProviderMark name={providers[provider].icon} className={styles.icon} size={size} />
  return (
    <svg
      aria-hidden="true"
      className={styles.icon}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      stroke="currentColor"
      fill="none"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={paths[status]} />
    </svg>
  )
}

export function StatusNotice({
  centered,
  status,
  content,
  provider,
  open,
}: Layout & { content: string; provider: ProviderKind; open?: (url: string) => void }) {
  const row = (
    <div className={centered ? styles.pill : styles.assistant}>
      {status && <Mark status={status} size={centered ? 11 : 12} provider={provider} />}
      <div className={styles.text} style={{ userSelect: 'text' }}>
        {noticeParts(content).map(({ text, link }, index) =>
          link && open ? (
            <span
              key={index}
              role="link"
              tabIndex={0}
              className={styles.link}
              onClick={() => open(text)}
              onKeyDown={(event) => {
                if (event.key !== 'Enter' && event.key !== ' ') return
                event.preventDefault()
                event.stopPropagation()
                open(text)
              }}
            >
              {text}
            </span>
          ) : (
            text
          ),
        )}
      </div>
      {status === 'modelSwitched' && (
        <Tooltip.Root>
          <Tooltip.Trigger className={styles.info} aria-label={cacheInfo}>
            <svg
              width="12"
              height="12"
              aria-hidden="true"
              viewBox="0 0 24 24"
              stroke="currentColor"
              fill="none"
              strokeWidth="2"
              strokeLinecap="round"
            >
              <path d={circle + 'M12 11v5M12 8v.1'} />
            </svg>
          </Tooltip.Trigger>
          <Tooltip.Popup className={transcript.tooltip}>{cacheInfo}</Tooltip.Popup>
        </Tooltip.Root>
      )}
    </div>
  )
  return centered ? <div className={styles.center}>{row}</div> : row
}
