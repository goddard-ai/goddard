import Home from '../src/desktop-home'
import { ImageViewerProvider } from '../src/image-viewer'

export default function Index() {
  return (
    <ImageViewerProvider>
      <Home />
    </ImageViewerProvider>
  )
}
