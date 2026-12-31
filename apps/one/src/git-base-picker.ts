import type { WakuClient } from '@waku/client'
import { pendingGitOperation, watchGitOperation } from './git-operation'
import type { PaletteGit } from './palette-git'

export type BasePickerChoices = {
  names: string[]
  choose: (destination: string) => boolean
}

type Command = Pick<PaletteGit, 'checkout' | 'load' | 'choose'> & {
  client: Pick<WakuClient, 'connected' | 'subscribeConnectionState'>
  syncScope: Pick<PaletteGit['syncScope'], 'current'>
}

// A reconnect or a competing operation can start and finish between renders.
// The list and its callbacks belong to one uninterrupted visit to the picker.
export function watchBasePicker(
  command: Command,
  ready: (choices: BasePickerChoices) => void,
  failed: (message: string) => void,
  invalidate: () => void,
) {
  const { client, checkout } = command
  let active = true
  const stopOperation = watchGitOperation(checkout, expire)
  // Connection subscriptions immediately emit the current state.
  const stopConnection = client.subscribeConnectionState((state) => {
    if (state !== 'connected') expire()
  })
  let disposed = false
  function stop() {
    if (disposed) return
    disposed = true
    active = false
    stopOperation()
    stopConnection()
  }
  function expire() {
    if (!active) return
    active = false
    invalidate()
  }
  function current() {
    if (!active) return false
    if (!client.connected || pendingGitOperation(checkout) || !command.syncScope.current()) expire()
    return active
  }
  if (current()) {
    void command.load().then(
      ({ branch, names }) => {
        if (!current()) return
        ready({
          names,
          choose(destination) {
            if (!current() || !names.includes(destination)) return false
            // Dispatch takes the checkout lock itself.
            stop()
            void command.choose(branch, destination)
            return true
          },
        })
      },
      (error) => {
        if (current()) failed(error instanceof Error ? error.message : 'Could not load branches.')
      },
    )
  }
  return stop
}
