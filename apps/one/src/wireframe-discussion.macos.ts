import { NSApplication, type NSResponder } from 'one/macos/AppKit'
import type { WKWebView } from 'one/macos/WebKit'
import type { WireframeCommentThread } from '@waku/client'
import { scriptJson } from './html-wireframe-shell'
import {
  commentMutation,
  watchWireframeComments,
  type Discussion,
  type FeedbackTarget,
} from './wireframe-comments'

export function attachDiscussion(
  page: WKWebView,
  owner: Discussion,
  ui: {
    feedback(): FeedbackTarget | undefined
    threads(items: WireframeCommentThread[]): void
    select(index: number, commentMode: boolean): void
    fail(): void
  },
) {
  let disposed = false
  let threads: WireframeCommentThread[] = []
  let editing: number | null = null
  let previous: NSResponder | null = null
  const run = async (method: string, ...args: unknown[]) => {
    if (!disposed)
      await page.evaluateJavaScript(
        `window.goddardWireframe.${method}(${args.map(scriptJson).join(',')})`,
      )
  }
  const error = (message: string) => {
    void run('setError', message).catch(ui.fail)
  }
  const discussion = watchWireframeComments(owner, {
    async publish(items, key) {
      threads = items
      ui.threads(items)
      await run('setThreads', items, key)
    },
    async stage(text, focus) {
      const target = ui.feedback()
      if (!target || disposed) throw new Error('The planning task changed.')
      await target.stage(text, focus)
    },
    error,
  })

  async function receive(message: Record<string, unknown>) {
    if (disposed) return
    const { type, edit, state } = message
    if (type === 'viewState') {
      if (state && typeof state === 'object' && 'screen' in state) {
        const index = owner.model.screens.findIndex((item) => item.id === state.screen)
        if (index >= 0) ui.select(index, 'commentMode' in state && state.commentMode === true)
      }
      return
    }
    if (type === 'startEditing' || type === 'stopEditing' || type === 'focusComposer') {
      if (typeof edit !== 'number' || !Number.isSafeInteger(edit)) return
      const app = await NSApplication.shared
      const window = await app.keyWindow
      if (!window || disposed) return
      if (type === 'startEditing') {
        if (!(await app.isActive) || !(await window.isKeyWindow) || disposed) return
        previous = await window.firstResponder
        if (disposed || !(await window.makeFirstResponder(page as unknown as NSResponder))) return
        editing = edit
        await run('grantKeyboard', edit, [
          [{ key: 'l', platform: true, control: false, shift: false, alt: false }],
        ])
      } else if (editing === edit) {
        editing = null
        const restore = previous
        previous = null
        if (type === 'focusComposer') {
          await run('revokeKeyboard', edit)
          if (!disposed) ui.feedback()?.focus()
        } else if (restore && (await window.isKeyWindow) && !disposed)
          await window.makeFirstResponder(restore)
      }
      return
    }
    if (type === 'stage' && typeof message.thread === 'string') {
      discussion.stage(message.thread)
      return
    }
    const operation = commentMutation(message, owner.model, threads)
    if (!operation) return
    if (!ui.feedback() && operation.type !== 'read') {
      error('The planning task changed. Reopen the preview.')
      return
    }
    discussion.mutate(operation)
  }
  return {
    receive,
    stop() {
      disposed = true
      discussion.stop()
    },
  }
}
