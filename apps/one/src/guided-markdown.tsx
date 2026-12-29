import { Markdown, type MarkdownProps } from 'one/markdown'
import { useMemo } from 'react'
import { useSnapshot } from 'onyxia/valtio'
import { guidedReading } from './guided-reading'
import { guidedProse } from './guided-prose'
import styles from './guided-markdown.style'

export function GuidedMarkdown(props: MarkdownProps) {
  const { enabled, fixation, saccade } = useSnapshot(guidedReading)
  const source = useMemo(
    () => (enabled ? guidedProse(props.source, fixation, saccade) : props.source),
    [props.source, enabled, fixation, saccade],
  )
  // Never dim an entire document if there are no safe fixation points.
  if (source === props.source) return <Markdown {...props} />
  return (
    <Markdown
      {...props}
      source={source}
      className={[props.className, styles.guided].filter(Boolean).join(' ')}
    />
  )
}
