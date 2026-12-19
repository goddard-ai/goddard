import { sshPrompts } from './ssh-prompt-store'
import { createBatchSshPlatform } from './ssh-batch-platform'
import { readMacSshResource } from './ssh-resource.macos'
import { createMacSshSystem } from './ssh-system.macos'
import { createSshRemoteFactory } from './ssh-transport'

/** Direct hosts and SSH hosts share the remote registry's link boundary. */
export function createMacRemoteFactory() {
  return createSshRemoteFactory(
    createBatchSshPlatform(createMacSshSystem(), sshPrompts.ask),
    readMacSshResource,
  )
}
