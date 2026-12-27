import { macOS } from 'one/macos'
import { Bundle, FileManager, ProcessInfo } from 'one/macos/Foundation'
import {
  WKContentRuleListStore,
  WKWebsiteDataStore,
  WKWebView,
  WKWebViewConfiguration,
} from 'one/macos/WebKit'
import { useEffect, useRef, useState } from 'react'
import type { WireframeCommentThread } from '@waku/client'
import type { Discussion, FeedbackTarget } from './wireframe-comments'
import { attachDiscussion } from './wireframe-discussion.macos'
import {
  scriptJson,
  wireframeEvent,
  wireframeRules,
  wireframeShell,
  type WireframeAssets,
} from './html-wireframe-shell'
import styles from './html-wireframe-view.style'

function themeVariables() {
  const root = document.documentElement
  if (!root) throw new Error('Wireframe theme is unavailable.')
  const style = getComputedStyle(root)
  const read = (key: string) => style.getPropertyValue('--' + key).trim()
  const mode =
    root.dataset.theme ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')
  return {
    '--wf-canvas': read('canvas'),
    '--wf-surface': read('raised'),
    '--wf-inset': read('inset') || read('canvas'),
    '--wf-text': read('text'),
    '--wf-secondary': read('text-secondary'),
    '--wf-border': read('hairline'),
    '--wf-info': read('info'),
    '--wf-accent': read('accent'),
    '--wf-color-scheme': mode,
  }
}

function readAssets(): WireframeAssets {
  const path =
    ProcessInfo.processInfo.environment.GODDARD_ONE_WIREFRAME_ASSETS ||
    (Bundle.main.resourcePath ? Bundle.main.resourcePath + '/wireframe' : null)
  const data = path && FileManager.default.contents(path + '/shell.json')
  if (!data) throw new Error('Missing wireframe assets.')
  return JSON.parse(new TextDecoder().decode(data))
}

async function restrictedConfiguration() {
  const config = await WKWebViewConfiguration.init()
  await config.setWebsiteDataStore(await WKWebsiteDataStore.nonPersistent())
  await (await config.preferences).setJavaScriptCanOpenWindowsAutomatically(false)
  const store = await WKContentRuleListStore.default()
  const rules = await store?.compileContentRuleList('goddard-one-wireframe', wireframeRules)
  if (!rules) throw new Error('Could not restrict the wireframe preview.')
  const controller = await config.userContentController
  await controller.add(rules)
  return { config, controller }
}

export function HtmlWireframeView({
  model,
  viewState,
  client,
  session,
  path,
  feedback,
  index,
  choose,
}: Discussion & {
  feedback?: FeedbackTarget
  viewState: { current: Record<string, unknown> | null }
  index: number
  choose: (next: number) => void
}) {
  const [view, setView] = useState<WKWebView | null>(null)
  const [ready, setReady] = useState(false)
  const [error, setError] = useState(false)
  const [threads, setThreads] = useState<WireframeCommentThread[]>([])
  const [commentMode, setCommentMode] = useState(viewState.current?.commentMode === true)
  const latest = useRef({ feedback, choose, index })
  latest.current = { feedback, choose, index }
  const screen = model.screens[index] ?? model.screens[0]
  useEffect(() => {
    if (error) return
    let disposed = false
    let page: WKWebView | undefined
    let handler: Awaited<WKWebViewConfiguration['userContentController']> | undefined
    let discussion: ReturnType<typeof attachDiscussion> | undefined
    let messages = Promise.resolve()
    const instance = crypto.randomUUID()
    const timer = setTimeout(() => {
      if (!disposed) setError(true)
    }, 20000)
    const fail = () => {
      if (!disposed) setError(true)
    }
    void (async () => {
      const assets = readAssets()
      const { config, controller } = await restrictedConfiguration()
      if (disposed) return
      page = await WKWebView.initFrameConfiguration({ x: 0, y: 0, width: 0, height: 0 }, config)
      await page.setAllowsLinkPreview(false)
      if (disposed) return
      await controller.addName(
        {
          userContentControllerDidReceive: (_sender, message) => {
            messages = messages
              .then(async () => {
                if (disposed || !(await (await message.frameInfo).isMainFrame)) return
                const event = wireframeEvent(await message.body, instance, model.id)
                if (!event || disposed || !page) return
                if (event.type === 'viewState' && event.state && typeof event.state === 'object') {
                  viewState.current = event.state as Record<string, unknown>
                }
                if (event.type === 'ready' && !discussion) {
                  clearTimeout(timer)
                  discussion = attachDiscussion(
                    page,
                    { client, session, path, model },
                    {
                      feedback: () => latest.current.feedback,
                      threads: setThreads,
                      select(next, mode) {
                        setCommentMode(mode)
                        if (next !== latest.current.index) latest.current.choose(next)
                      },
                      fail,
                    },
                  )
                  setReady(true)
                } else await discussion?.receive(event)
              })
              .catch(fail)
          },
        },
        'wireframe',
      )
      if (disposed) {
        await controller.removeScriptMessageHandlerForName('wireframe')
        return
      }
      handler = controller
      const html = wireframeShell(assets, model, instance, themeVariables(), {
        ...viewState.current,
        screen: model.screens[latest.current.index]?.id,
      })
      setView(page)
      await page.loadHTMLString(html, null)
    })().catch(fail)
    return () => {
      disposed = true
      discussion?.stop()
      clearTimeout(timer)
      void page?.stopLoading().catch(() => {})
      void handler?.removeScriptMessageHandlerForName('wireframe').catch(() => {})
    }
  }, [client, session, path, model, error, viewState])

  function invoke(
    method: 'selectScreen' | 'selectThread' | 'startComment' | 'setCommentMode',
    value: string | boolean | null,
  ) {
    if (!view || !ready) return
    void view
      .evaluateJavaScript('window.goddardWireframe.' + method + '(' + scriptJson(value) + ')')
      .catch(() => setError(true))
  }
  useEffect(() => {
    if (!view || !ready || error) return
    let active = true
    const update = () => {
      if (!active) return
      void view
        .evaluateJavaScript(
          'window.goddardWireframe.setTheme(' + scriptJson(themeVariables()) + ')',
        )
        .catch(() => {
          if (active) setError(true)
        })
    }
    const media = matchMedia('(prefers-color-scheme: dark)')
    const observer = new MutationObserver(update)
    if (document.documentElement)
      observer.observe(document.documentElement, {
        attributes: true,
        attributeFilter: ['data-theme', 'data-light-palette', 'data-dark-palette'],
      })
    media.addEventListener('change', update)
    update()
    return () => {
      active = false
      observer.disconnect()
      media.removeEventListener('change', update)
    }
  }, [view, ready, error])
  if (error)
    return (
      <div role="alert" className={styles.error}>
        Could not load the wireframe preview.
      </div>
    )
  return (
    <>
      <div className={styles.toolbar}>
        <select
          disabled={!ready}
          className={styles.screen}
          aria-label="Wireframe screen"
          value={screen.id}
          onChange={(event) => {
            const next = model.screens.findIndex((item) => item.id === event.target.value)
            if (next >= 0) invoke('selectScreen', model.screens[next].id)
          }}
        >
          {model.screens.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
        <select
          disabled={!ready || !feedback}
          className={styles.menu}
          aria-label="Add comment"
          value=""
          onChange={(event) => {
            const value = event.target.value
            if (value === 'toggle') invoke('setCommentMode', !commentMode)
            else if (value === 'screen') invoke('startComment', null)
            else if (value.startsWith('anchor:')) invoke('startComment', value.slice(7))
          }}
        >
          <option value="" disabled>
            Add comment
          </option>
          <option value="toggle">
            {commentMode ? 'Stop selecting an element' : 'Select an element in the preview'}
          </option>
          <option value="screen">Screen comment</option>
          {screen.anchors.map((anchor) => (
            <option key={anchor.id} value={'anchor:' + anchor.id}>
              {anchor.label || anchor.id}
            </option>
          ))}
        </select>
        <select
          disabled={!ready}
          className={styles.menu}
          aria-label="Comments"
          value=""
          onChange={(event) => {
            if (threads.some((thread) => thread.id === event.target.value))
              invoke('selectThread', event.target.value)
          }}
        >
          <option value="" disabled>
            Comments
          </option>
          {!threads.length && <option disabled>No comments yet</option>}
          {threads.map((thread) => (
            <option key={thread.id} value={thread.id}>
              {thread.unread ? 'Unread · ' : ''}
              {thread.label || 'Screen comment'}
            </option>
          ))}
        </select>
      </div>
      {view && <macOS.AppKitView view={view} style={{ flex: 1 }} />}
    </>
  )
}
