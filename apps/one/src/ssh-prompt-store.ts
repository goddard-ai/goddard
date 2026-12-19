import { proxy } from 'onyxia/valtio'
import type { Askpass } from './ssh-askpass'

export function createSshPromptStore() {
  const state = proxy<{ current: { id: number; prompt: string } | null }>({ current: null })
  let next = 0
  let finish: ((answer: string | null) => void) | undefined
  function answer(id: number, value: string | null) {
    if (state.current?.id === id) finish?.(value)
  }
  const ask: Askpass = (prompt, signal) =>
    new Promise((resolve) => {
      if (signal.aborted || finish) return resolve(null)
      const id = ++next
      const abort = () => answer(id, null)
      finish = (value) => {
        signal.removeEventListener('abort', abort)
        finish = undefined
        state.current = null
        resolve(value)
      }
      signal.addEventListener('abort', abort, { once: true })
      state.current = { id, prompt }
    })
  return { state, ask, answer }
}

export const sshPrompts = createSshPromptStore()
