import { createQueueSaveJournal, type QueueSaveJournal } from './queue-save-journal'

type RemoteJournal = {
  journal: QueueSaveJournal
  setScope(scope: string): void
}

const journals = new WeakMap<object, RemoteJournal>()

/** Share one recovery journal between a remote composer's draft and queue. */
export function remoteQueueJournal(identity: object): RemoteJournal {
  const existing = journals.get(identity)
  if (existing) return existing
  let scope: string | undefined
  let delegate: QueueSaveJournal | undefined
  const requireJournal = () => {
    if (!delegate) throw new Error('Remote follow-up recovery is loading.')
    return delegate
  }
  const result: RemoteJournal = {
    journal: {
      read: () => requireJournal().read(),
      begin: (task, entry) => requireJournal().begin(task, entry),
      attempted: (task) => delegate?.attempted(task),
      remove: (task, message) => requireJournal().remove(task, message),
    },
    setScope(next) {
      if (scope && scope !== next) throw new Error('The remote recovery scope changed.')
      if (!delegate) {
        scope = next
        delegate = createQueueSaveJournal(JSON.stringify(['remote', next]))
      }
    },
  }
  journals.set(identity, result)
  return result
}
