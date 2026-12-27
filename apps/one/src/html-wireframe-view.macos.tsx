import { macOS } from 'one/macos'
import { Bundle, FileManager, ProcessInfo } from 'one/macos/Foundation'
import {
  WKContentRuleListStore,
  WKWebsiteDataStore,
  WKWebView,
  WKWebViewConfiguration,
} from 'one/macos/WebKit'
import { useEffect, useState } from 'react'
import type { HtmlWireframe } from './html-wireframe'
import {
  scriptJson,
  wireframeReady,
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
  index,
  choose,
}: {
  model: HtmlWireframe
  index: number
  choose: (next: number) => void
}) {
  const [view, setView] = useState<WKWebView | null>(null)
  const [ready, setReady] = useState(false)
  const [error, setError] = useState(false)
  const screen = model.screens[index] ?? model.screens[0]
  useEffect(() => {
    if (error) return
    let disposed = false
    let page: WKWebView | undefined
    let handler: Awaited<WKWebViewConfiguration['userContentController']> | undefined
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
            void (async () => {
              if (disposed || !(await (await message.frameInfo).isMainFrame)) return
              if (!wireframeReady(await message.body, instance, model.id) || disposed) return
              clearTimeout(timer)
              setReady(true)
            })().catch(fail)
          },
        },
        'wireframe',
      )
      if (disposed) {
        await controller.removeScriptMessageHandlerForName('wireframe')
        return
      }
      handler = controller
      const html = wireframeShell(assets, model, instance, themeVariables())
      setView(page)
      await page.loadHTMLString(html, null)
    })().catch(fail)
    return () => {
      disposed = true
      clearTimeout(timer)
      void page?.stopLoading().catch(() => {})
      void handler?.removeScriptMessageHandlerForName('wireframe').catch(() => {})
    }
  }, [model, error])

  useEffect(() => {
    if (!view || !ready || error) return
    let active = true
    void view
      .evaluateJavaScript('window.goddardWireframe.selectScreen(' + scriptJson(screen.id) + ')')
      .catch(() => {
        if (active) setError(true)
      })
    return () => {
      active = false
    }
  }, [view, ready, error, screen.id])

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
            if (next >= 0) choose(next)
          }}
        >
          {model.screens.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      </div>
      {view && <macOS.AppKitView view={view} style={{ flex: 1 }} />}
    </>
  )
}
