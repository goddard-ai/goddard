import { Bundle, FileManager, ProcessInfo } from 'one/macos/Foundation'

/** Read the packaged bootstrap; its output may contain credentials and is never logged. */
export async function readMacSshResource(): Promise<unknown> {
  const path =
    ProcessInfo.processInfo.environment.GODDARD_ONE_SSH_ASSETS ||
    (Bundle.main.resourcePath ? `${Bundle.main.resourcePath}/ssh` : null)
  if (!path) throw new Error('The SSH bootstrap is unavailable.')
  const data = FileManager.default.contents(`${path}/bootstrap.json`)
  if (!data) throw new Error('The SSH bootstrap is unavailable.')
  try {
    return JSON.parse(new TextDecoder().decode(data))
  } catch {
    throw new Error('The SSH bootstrap is invalid.')
  }
}
