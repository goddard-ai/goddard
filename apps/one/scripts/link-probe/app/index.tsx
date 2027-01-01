import { One } from 'one'
import { useAppEvent } from 'one/desktop'
import { NSApplication } from 'one/macos/AppKit'
import { useEffect } from 'react'
import { desktopLinks } from '../../../src/desktop-deep-link'

const app = NSApplication.shared
void app.then((value) => value.setActivationPolicy('prohibited'))
desktopLinks.start(One.Linking)

let deliveries = 0
async function finish() {
  const application = await app
  console.log('LINK_ACTIVE', await application.isActive)
  await application.terminate(null)
}

// Leave time for duplicate events or router navigation after the last link.
function receive(url: string) {
  console.log('LINK_RECEIVED', url)
  if (++deliveries === 3) setTimeout(finish, 500)
}
const open = desktopLinks.desktopCallback(receive)
setTimeout(finish, 15000)

export default function Index() {
  useAppEvent('openURL', open)
  useEffect(() => {
    const stop = desktopLinks.listen(One.Linking, receive)
    return () => {
      console.log('LINK_UNMOUNT')
      stop()
    }
  }, [])
  return null
}
