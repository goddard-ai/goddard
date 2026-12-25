/** The development bundle contains a debug-profile daemon, which uses a
 * different environment variable from the One app for its data directory. */
export function managedDaemonEnvironment(
  environment: Record<string, string>,
  token: string,
  executable: string,
) {
  const result: Record<string, string> = {
    ...environment,
    GODDARD_DAEMON_TOKEN: token,
    GODDARD_APP_EXECUTABLE: executable,
  }
  const directory = environment.GODDARD_DEV_DATA_DIR?.trim()
  if (directory) {
    result.GODDARD_DEV_DATA_DIR = directory
    result.GODDARD_DATA_DIR = directory
  } else {
    // Task shells can inherit the serving daemon's debug directory. Only an
    // explicit desktop override may point a newly managed daemon there.
    delete result.GODDARD_DEV_DATA_DIR
    delete result.GODDARD_DATA_DIR
  }
  return result
}
