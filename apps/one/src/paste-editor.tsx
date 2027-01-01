import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { TextArea, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { commandIcons } from './command-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import type { PasteEditorTarget } from './composer-session'
import styles from './paste-editor.style'

const Remove = createButton(() => styles.remove)

export function PasteEditor({
  source,
  close,
}: {
  source: PasteEditorTarget
  close: (replacement?: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const label = desktopText(locale, 'a11y.pasted_text')
  const remove = desktopText(locale, 'composer.remove_pasted_block')
  const card = useRef<HTMLDivElement>(null)
  const [text, setText] = useState(source.text)
  const [height, setHeight] = useState(0)
  useLayoutEffect(() => {
    if (card.current) setHeight(card.current.getBoundingClientRect().height)
  }, [text])
  useLayoutEffect(() => {
    const outside = (event: Event) => {
      if (card.current?.contains(event.target as Node)) return
      close(text)
    }
    document.addEventListener('pointerdown', outside, true)
    return () => document.removeEventListener('pointerdown', outside, true)
  }, [close, text])
  const below = source.bottom + 6
  return (
    <div
      ref={card}
      className={styles.card}
      role="dialog"
      aria-label={label}
      style={{
        left: Math.max(8, Math.min(window.innerWidth - 368, source.left)),
        top:
          below + height + 8 <= window.innerHeight ? below : Math.max(8, source.top - height - 6),
      }}
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing) return
        event.preventDefault()
        event.stopPropagation()
        close()
      }}
    >
      <TextArea
        rows={1}
        autoFocus
        aria-label={label}
        className={styles.input}
        value={text}
        onValueChange={setText}
      />
      <Tooltip.Root>
        <Tooltip.Trigger
          render={<Remove type="button" aria-label={remove} onClick={() => close('')} />}
        >
          {commandIcons.trash(14)}
        </Tooltip.Trigger>
        <Tooltip.Popup side="top" sideOffset={4}>
          {remove}
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
  )
}
