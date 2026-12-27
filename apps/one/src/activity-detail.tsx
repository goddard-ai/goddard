import type { ActivityDisclosureSection } from '@waku/client'
import { One, useReducedMotion } from 'one'
import { Markdown } from 'one/markdown'
import { Tooltip } from 'one/ui'
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { activityScroll, reasoningStart, type ActivityScroll } from './activity-viewport'
import styles from './activity-detail.style'
import transcript from './transcript-view.style'

function ActivityViewport({
  live,
  reasoning = false,
  children,
}: {
  live: boolean
  reasoning?: boolean
  children: ReactNode
}) {
  const viewport = useRef<HTMLDivElement>(null)
  const content = useRef<HTMLDivElement>(null)
  const position = useRef<ActivityScroll | undefined>(undefined)
  const [scrollable, setScrollable] = useState(false)
  useLayoutEffect(() => {
    const view = viewport.current
    if (!view || !content.current) return
    function measure() {
      if (!view) return
      const max = Math.max(0, view.scrollHeight - view.clientHeight)
      const next = activityScroll(position.current, view.scrollTop, max)
      position.current = next
      setScrollable(max > 0.5)
      if (live && next.following && max - next.top > 0.5) view.scrollTop = max
    }
    const observer = new ResizeObserver(measure)
    observer.observe(content.current)
    observer.observe(view)
    measure()
    return () => observer.disconnect()
  }, [live])
  return (
    <div
      ref={viewport}
      className={reasoning ? styles.reasoning : styles.output}
      tabIndex={scrollable ? 0 : undefined}
      aria-label={reasoning ? 'Reasoning' : 'Command output'}
      onScroll={(event) => {
        const view = event.currentTarget
        position.current = activityScroll(
          position.current,
          view.scrollTop,
          Math.max(0, view.scrollHeight - view.clientHeight),
        )
      }}
    >
      <div ref={content}>{children}</div>
    </div>
  )
}

export function ActivityReasoning({
  source,
  live,
  onLinkPress,
}: {
  source: string
  live: boolean
  onLinkPress?: (target: string) => void
}) {
  const reducedMotion = useReducedMotion()
  const anchor = useRef(0)
  const start = live ? reasoningStart(source, anchor.current) : 0
  useLayoutEffect(() => {
    anchor.current = start
  }, [start])
  return (
    <ActivityViewport live={live} reasoning>
      <Markdown
        key={start}
        source={source.slice(start)}
        streaming={live && !reducedMotion}
        userSelect="text"
        onLinkPress={onLinkPress}
      />
    </ActivityViewport>
  )
}

function SectionCopy({ label, content }: { label: string; content: string }) {
  const [feedback, setFeedback] = useState<{ message: string } | null>(null)
  useEffect(() => {
    if (!feedback) return
    const timer = setTimeout(() => setFeedback(null), 2000)
    return () => clearTimeout(timer)
  }, [feedback])
  const title = feedback?.message ?? 'Copy ' + label.toLowerCase()
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.copy}
        aria-label={title}
        onClick={() => {
          void One.Clipboard.setString(content).then(
            (copied) => setFeedback({ message: copied ? 'Copied' : 'Copy failed' }),
            () => setFeedback({ message: 'Copy failed' }),
          )
        }}
      >
        <svg
          width="11"
          height="11"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          {title === 'Copied' ? (
            <path d="m4 12 5 5L20 6" />
          ) : (
            <>
              <rect x="8" y="8" width="12" height="12" rx="2" />
              <path d="M16 4H6a2 2 0 0 0-2 2v10" />
            </>
          )}
        </svg>
      </Tooltip.Trigger>
      <Tooltip.Popup className={transcript.tooltip}>{title}</Tooltip.Popup>
    </Tooltip.Root>
  )
}

export function ActivitySection({
  section,
  command,
  live,
  children,
}: {
  section: ActivityDisclosureSection
  command: boolean
  live: boolean
  children?: ReactNode
}) {
  const { kind, label, content } = section
  const text = (
    <pre className={styles.text} style={{ userSelect: 'text' }}>
      {children ?? content}
    </pre>
  )
  if (kind === 'mcp-server' || kind === 'tool-name')
    return (
      <div className={styles.metadata}>
        <span className={styles.key}>{label}:</span>
        {text}
      </div>
    )
  return (
    <div className={styles.section}>
      {label && (
        <div className={styles.header}>
          {label}
          {content && <SectionCopy label={label} content={content} />}
        </div>
      )}
      {content &&
        (command && kind === 'output' ? (
          <ActivityViewport live={live}>{text}</ActivityViewport>
        ) : (
          text
        ))}
    </div>
  )
}

export function ActivityDetails({ children }: { children: ReactNode }) {
  return <div className={styles.details}>{children}</div>
}
