import '../src/install-desktop-storage'
import { One } from 'one'
import { desktopLinks } from '../src/desktop-deep-link'
import Home from '../src/desktop-home'
import { ImageViewerProvider } from '../src/image-viewer'

desktopLinks.start(One.Linking)

export default function Index() {
  return (
    <ImageViewerProvider>
      <Home />
    </ImageViewerProvider>
  )
}
