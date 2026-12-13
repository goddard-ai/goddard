import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import styles from './image-viewer.style'

type Image = { source: string; name: string }
const ViewerContext = createContext<(image: Image) => void>(() => {})
const ViewerOpenContext = createContext(false)
export const useImageViewer = () => useContext(ViewerContext)
export const useImageViewerOpen = () => useContext(ViewerOpenContext)

export function ImageViewerProvider({ children }: { children: ReactNode }) {
  const [image, setImage] = useState<Image | null>(null)
  const returnFocus = useRef<HTMLElement | null>(null)
  const closeButton = useRef<HTMLButtonElement | null>(null)
  const open = useCallback((next: Image) => {
    returnFocus.current =
      typeof document !== 'undefined' ? (document.activeElement as HTMLElement | null) : null
    setImage(next)
  }, [])
  const close = useCallback(() => {
    setImage(null)
    const target = returnFocus.current
    returnFocus.current = null
    target?.focus()
  }, [])
  useEffect(() => {
    if (!image) return
    closeButton.current?.focus()
    const onKeyDown = (raw: Event) => {
      const event = raw as unknown as KeyboardEvent
      if (event.key === 'Escape') {
        event.preventDefault()
        close()
      }
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [image, close])
  return (
    <ViewerContext.Provider value={open}>
      <ViewerOpenContext.Provider value={image !== null}>
        {children}
        {image && (
          <div
            className={styles.backdrop}
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) close()
            }}
          >
            <section
              role="dialog"
              aria-modal="true"
              aria-label={`Image preview: ${image.name}`}
              className={styles.content}
              onKeyDown={(event) => {
                if (event.key === 'Tab') {
                  event.preventDefault()
                  closeButton.current?.focus()
                }
              }}
            >
              <div className={styles.imageArea} onMouseDown={close}>
                <img className={styles.image} src={image.source} alt={image.name} />
              </div>
              <div className={styles.name}>{image.name}</div>
              <button
                ref={closeButton}
                className={styles.close}
                type="button"
                aria-label="Close preview"
                onClick={close}
              >
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  aria-hidden="true"
                >
                  <path d="m6 6 12 12M18 6 6 18" />
                </svg>
              </button>
            </section>
          </div>
        )}
      </ViewerOpenContext.Provider>
    </ViewerContext.Provider>
  )
}

export function ImagePreviewTrigger({
  source,
  name,
  children,
}: {
  source: string
  name: string
  children: ReactNode
}) {
  const open = useImageViewer()
  return (
    <button
      type="button"
      className={styles.trigger}
      aria-label={`Preview ${name}`}
      onClick={() => open({ source, name })}
    >
      {children}
    </button>
  )
}
