import { One } from 'one'
import { desktopStorage } from './desktop-storage'

if (!('localStorage' in globalThis)) {
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: desktopStorage(One.Storage),
  })
}
