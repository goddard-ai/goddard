import type { WakuClient } from '@waku/client'
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import type { GitFileTarget } from './git-file-content'
import {
  fitImage,
  imageBounds,
  watchFileImage,
  scrollImage,
  type ImageView,
  type Size,
} from './file-image'
import styles from './file-image-preview.style'

export function useFileImage(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  key: string,
  visible: boolean,
  revision: number,
  saved: string | null,
) {
  const [result, setResult] = useState<{
    key: string
    client: WakuClient
    root?: string
    source?: string
    error?: string
  } | null>(null)
  useEffect(() => {
    if (!visible) {
      setResult(null)
      return
    }
    return watchFileImage(client, cwd, target, (file) => setResult({ key, client, ...file }))
  }, [client, cwd, key, visible, revision, saved])
  return visible && result?.key === key && result.client === client ? result : null
}

export function FileImagePreview({
  name,
  source,
  error,
}: {
  name: string
  source?: string
  error?: string
}) {
  const locale = useContext(DesktopLanguage)
  const pane = useRef<HTMLDivElement>(null)
  const [viewport, setViewport] = useState<Size | null>(null)
  const [natural, setNatural] = useState<Size | null>(null)
  const [view, setView] = useState<ImageView | null>(null)
  const [failed, setFailed] = useState<string>()
  useLayoutEffect(() => {
    const element = pane.current!
    function measure() {
      const { width, height } = element.getBoundingClientRect()
      if (width > 0 && height > 0) setViewport({ width, height })
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  useLayoutEffect(() => {
    if (natural && viewport && !view) setView(fitImage(natural, viewport))
  }, [natural, viewport, view])
  const bounds = natural && viewport && view ? imageBounds(natural, viewport, view) : null
  function scroll(delta: number, y: number, zoom: boolean) {
    if (natural && viewport)
      setView((old) => old && scrollImage(natural, viewport, old, delta, y, zoom))
  }
  const message =
    error || (source && failed === source ? desktopText(locale, 'files.file_unavailable') : null)
  return (
    <div
      ref={pane}
      className={styles.viewport}
      tabIndex={0}
      aria-label={name}
      onWheel={(event) => {
        event.stopPropagation()
        event.preventDefault()
        const rect = event.currentTarget.getBoundingClientRect()
        const unit = event.deltaMode === 1 ? 20 : event.deltaMode === 2 ? rect.height : 1
        scroll(-event.deltaY * unit, event.clientY - rect.top, event.metaKey || event.ctrlKey)
      }}
      onKeyDown={(event) => {
        if (
          !viewport ||
          !natural ||
          event.defaultPrevented ||
          event.metaKey ||
          event.ctrlKey ||
          event.altKey
        )
          return
        const y = viewport.height / 2
        switch (event.key) {
          case 'ArrowUp':
            scroll(20, y, false)
            break
          case 'ArrowDown':
            scroll(-20, y, false)
            break
          case '+':
          case '=':
            scroll(20, y, true)
            break
          case '-':
            scroll(-20, y, true)
            break
          case '0':
            setView(fitImage(natural, viewport))
            break
          default:
            return
        }
        event.preventDefault()
        event.stopPropagation()
      }}
    >
      {message || !source ? (
        <span className={styles.message} role={message ? 'alert' : 'status'}>
          {message ?? desktopText(locale, 'files.loading_file')}
        </span>
      ) : (
        <img
          src={source}
          alt={name}
          className={styles.image}
          style={bounds ?? { width: '100%', height: '100%' }}
          onLoad={(event) => {
            const { naturalWidth: width, naturalHeight: height } = event.currentTarget
            if (width > 0 && height > 0) setNatural({ width, height })
          }}
          onError={() => setFailed(source)}
        />
      )}
    </div>
  )
}
