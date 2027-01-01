import { useLayoutEffect, useRef, useState } from 'react'
import { macOS } from 'one/macos'
import { mountComposerEditor } from './composer-host.macos'
import { createComposerSession, type ComposerFieldProps } from './composer-session'
import type { ComposerSelection } from './composer-edit-history'
import { pastePreviewPosition, type PasteHover } from './paste-preview'
import styles from './composer.style'

function ChipPreview({ hover }: { hover: PasteHover }) {
  const card = useRef<HTMLDivElement>(null)
  const [position, setPosition] = useState({ left: hover.x + 2, top: hover.y + 4 })
  useLayoutEffect(() => {
    if (card.current)
      setPosition(pastePreviewPosition(hover, card.current.getBoundingClientRect(), window))
  }, [hover])
  return (
    <div
      ref={card}
      role="tooltip"
      className={styles.pastedTextPreview + ' ' + styles.hoverPreview}
      style={position}
    >
      {hover.text}
    </div>
  )
}

export function useComposerField(props: ComposerFieldProps) {
  const [hover, setHover] = useState<PasteHover | null>(null)
  const latest = useRef(props)
  const session = useRef<ReturnType<typeof createComposerSession> | null>(null)
  const [active, setActive] = useState<typeof session.current>(null)
  const restore = useRef<object | null>(null)
  const pending = useRef<{ owner: object; selection: ComposerSelection } | null>(null)
  const selection = useRef<ComposerSelection | null>(null)
  function restoreTextarea(editor: NonNullable<typeof session.current>) {
    if (!editor.focused) return
    restore.current = editor.owner
    selection.current = editor.selection()
  }
  useLayoutEffect(() => {
    latest.current = props
  })
  useLayoutEffect(() => {
    if (!props.enabled) return
    const editor = createComposerSession(
      mountComposerEditor,
      () => latest.current,
      () => {
        if (session.current !== editor) return
        if (props.input.current && props.input.current === document.activeElement)
          restore.current = props.owner
        setActive(editor)
      },
      () => {
        if (session.current !== editor) return
        restoreTextarea(editor)
        editor.detach()
        session.current = null
        setActive(null)
      },
      setHover,
    )
    // Undo can restore the first chip before the textarea applies its caret.
    if (pending.current?.owner === props.owner) editor.request(pending.current.selection)
    pending.current = null
    session.current = editor
    return () => {
      restoreTextarea(editor)
      editor.detach()
      session.current = null
      setActive(null)
    }
  }, [props.owner, props.enabled])
  useLayoutEffect(() => {
    session.current?.sync()
    if (restore.current === props.owner) {
      const field = props.input.current as HTMLTextAreaElement | null
      field?.focus()
      const range = selection.current
      if (range && field?.value === range.value) field.setSelectionRange(range.start, range.end)
    }
    selection.current = null
    restore.current = null
  })
  const editor = props.enabled && active?.owner === props.owner ? active : null
  return {
    sync: () => session.current?.sync(),
    focused: () => session.current?.focused ?? false,
    replacePaste: editor?.replacePaste,
    request(selection: ComposerSelection) {
      if (session.current) session.current.request(selection)
      else pending.current = selection.pastes?.length ? { owner: props.owner, selection } : null
    },
    element: editor && (
      <div ref={editor.attach} className={styles.input}>
        <macOS.AppKitView view={editor.view} style={{ flex: 1, minHeight: 56 }} />
        {hover && <ChipPreview hover={hover} />}
      </div>
    ),
  }
}
