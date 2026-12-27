import { searchTerminal, type TerminalSearchRequest } from './find'

self.onmessage = ({ data }: MessageEvent<TerminalSearchRequest>) => {
  const result = searchTerminal(data)
  self.postMessage(result, { transfer: [result.offsets.buffer] })
}
