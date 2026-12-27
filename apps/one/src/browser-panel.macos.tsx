import { SurfaceMenu } from './surface-chooser'
import { useEffect, useRef, useState } from 'react'
import { macOS } from 'one/macos'
import { useSDKProperty } from 'one/ios-runtime'
import { NSWorkspace } from 'one/macos/AppKit'
import { URLRequest } from 'one/macos/Foundation'
import { WKWebView, WKWebViewConfiguration } from 'one/macos/WebKit'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { browserAddress, type BrowserTab } from './browser-tabs'
import { DesktopSidePanel } from './desktop-side-panel'
import styles from './browser-panel.style'

const Button = createButton(styles.button)
const paths = {
  back: 'M19 12H5m7 7-7-7 7-7',
  forward: 'M5 12h14m-7-7 7 7-7 7',
  reload: 'M3 12a9 9 0 1 1 2.6 6.4M3 4v8h8',
  close: 'M6 6l12 12M6 18 18 6',
  external: 'M15 3h6v6M21 3 10 14M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5',
  lock: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3',
  globe: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M3 12h18M12 3q-8 9 0 18 8-9 0-18',
}
function Icon({ name, large }: { name: keyof typeof paths; large?: boolean }) {
  const size = large ? 24 : name === 'lock' || name === 'globe' ? 11 : 14
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={paths[name]} />
    </svg>
  )
}

export function BrowserPage({
  tab,
  active,
  tabs,
  rename,
  select,
  close,
}: {
  tab: BrowserTab
  active: boolean
  tabs: BrowserTab[]
  rename: (id: string, label: string) => void
  select: (tab: BrowserTab) => void
  close: (tab: BrowserTab) => void
}) {
  const [view, setView] = useState<WKWebView | null>(null)
  const [error, setError] = useState('')
  const [draft, setDraft] = useState<string | null>(null)
  const address = useRef<HTMLInputElement>(null)
  const url = useSDKProperty(view, 'url').value ?? tab.url
  const [requested, setRequested] = useState(!!tab.url)
  useEffect(() => {
    if (active && !requested && view) address.current?.focus()
  }, [active, requested, view])
  const title = useSDKProperty(view, 'title').value
  useEffect(() => {
    rename(tab.id, title?.trim() || url.replace(/^https:\/\//, '') || 'Browser')
  }, [rename, tab.id, title, url])
  const back = useSDKProperty(view, 'canGoBack').value
  const forward = useSDKProperty(view, 'canGoForward').value
  const loading = useSDKProperty(view, 'isLoading').value
  const progress = useSDKProperty(view, 'estimatedProgress').value ?? 0
  useEffect(() => {
    let disposed = false
    let page: WKWebView | undefined
    void (async () => {
      // Ordinary web pages must never share the terminal's script handlers.
      const config = await WKWebViewConfiguration.init()
      if (disposed) return
      page = await WKWebView.initFrameConfiguration({ x: 0, y: 0, width: 0, height: 0 }, config)
      if (disposed) return
      setView(page)
      if (tab.url) await page.load(URLRequest.init(tab.url))
    })().catch(() => {
      if (!disposed) setError('Browser unavailable')
    })
    return () => {
      disposed = true
      void page?.stopLoading().catch(() => {})
    }
  }, [tab.url])
  if (!active) return null
  function run(action: () => Promise<unknown>) {
    setError('')
    void Promise.resolve()
      .then(action)
      .catch(() => setError('Could not open URL.'))
  }
  return (
    <DesktopSidePanel
      surface="browser"
      aria-label="Browser"
      tabIndex={-1}
      className={styles.panel}
      onKeyDown={(event) => {
        if (event.isComposing || event.altKey || event.ctrlKey || !view) return
        if (event.key === 'Escape') {
          if (draft !== null) {
            setDraft(null)
            address.current?.blur()
          } else if (loading) run(() => view.stopLoading())
          else return
        } else if (!event.metaKey) return
        else if (event.code === 'KeyL') {
          address.current?.focus()
          address.current?.select?.()
        } else if (event.code === 'KeyR' && url)
          run(() => (event.shiftKey ? view.reloadFromOrigin() : view.reload()))
        else if (event.code === 'BracketLeft' && back) run(() => view.goBack())
        else if (event.code === 'BracketRight' && forward) run(() => view.goForward())
        else return
        event.preventDefault()
        event.stopPropagation()
      }}
    >
      <div className={styles.tabs}>
        {tabs.map((item) => {
          const current = item.id === tab.id
          const label = item.label || item.url.replace(/^https:\/\//, '') || 'Browser'
          return (
            <div key={item.id} className={styles.tab} data-active={current}>
              <button
                type="button"
                className={styles.title}
                aria-pressed={current}
                onClick={() => select(item)}
              >
                {label}
              </button>
              <Button type="button" aria-label={`Close ${label}`} onClick={() => close(item)}>
                <Icon name="close" />
              </Button>
            </div>
          )
        })}
        <SurfaceMenu />
      </div>
      <div className={styles.toolbar}>
        <Button
          type="button"
          aria-label="Back (⌘[)"
          disabled={!back}
          onClick={() => view && run(() => view.goBack())}
        >
          <Icon name="back" />
        </Button>
        <Button
          type="button"
          aria-label="Forward (⌘])"
          disabled={!forward}
          onClick={() => view && run(() => view.goForward())}
        >
          <Icon name="forward" />
        </Button>
        <Button
          type="button"
          aria-label={loading ? 'Stop loading (Esc)' : 'Reload (⌘R)'}
          disabled={!view || (!url && !loading)}
          onClick={() => view && run(() => (loading ? view.stopLoading() : view.reload()))}
        >
          <Icon name={loading ? 'close' : 'reload'} />
        </Button>
        <div className={styles.address}>
          <Icon name={url.startsWith('https://') ? 'lock' : 'globe'} />
          <Input
            ref={address}
            className={styles.input}
            aria-label="Browser address"
            value={draft ?? url.replace(/^https:\/\//, '')}
            onValueChange={setDraft}
            onFocus={() => setDraft(url)}
            onBlur={() => setDraft(null)}
            onKeyDown={(event) => {
              if (event.key !== 'Enter' || event.isComposing || !view) return
              event.preventDefault()
              event.stopPropagation()
              const target = browserAddress(draft ?? url)
              if (!target) {
                setError('Could not open URL.')
                return
              }
              setDraft(null)
              address.current?.blur()
              setRequested(true)
              run(() => view.load(URLRequest.init(target)))
            }}
          />
          {loading && (
            <div className={styles.progress} style={{ width: `${Math.max(4, progress * 100)}%` }} />
          )}
        </div>
        <Button
          type="button"
          aria-label="Open in default browser"
          disabled={!/^https?:\/\//i.test(url)}
          onClick={() => {
            if (!NSWorkspace.shared.open(url)) setError('Could not open URL.')
          }}
        >
          <Icon name="external" />
        </Button>
      </div>
      {error && (
        <div role="alert" className="error-message">
          {error}
        </div>
      )}
      {!requested && !error && (
        <div className={styles.start}>
          <Icon name="globe" large />
          <span className={styles.heading}>Browse the web</span>
          <span className={styles.hint}>
            Enter a URL or search above — ⌘L focuses the address bar
          </span>
        </div>
      )}
      {view && requested && <macOS.AppKitView view={view} style={{ flex: 1 }} />}
    </DesktopSidePanel>
  )
}
