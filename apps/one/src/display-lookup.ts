// One 3.10 declares ColorSync but its macOS runtime omits the framework.
// Query only connected displays. No applications receive Apple events.
export const displayLookup = `
ObjC.import('AppKit')
ObjC.import('ColorSync')
function run() {
  const screens = $.NSScreen.screens
  const result = {}
  for (let i = 0; i < screens.count; i++) {
    const screen = screens.objectAtIndex(i)
    const id = screen.deviceDescription.objectForKey('NSScreenNumber').unsignedIntValue
    const uuid = $.CGDisplayCreateUUIDFromDisplayID(id)
    const key = ObjC.unwrap(ObjC.castRefToObject($.CFUUIDCreateString(null, uuid)))
    const frame = screen.frame
    result[key.toLowerCase()] = [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]
  }
  return JSON.stringify(result)
}`

type Frame = { x: number; y: number; width: number; height: number }

export function savedDisplay(uuid: string, output: string, screens: Frame[]) {
  try {
    const rect = JSON.parse(output)[uuid.toLowerCase()]
    if (!Array.isArray(rect)) return
    // An unplug or rearrangement during the query invalidates the old frame.
    return screens.find(
      ({ x, y, width, height }) =>
        x === rect[0] && y === rect[1] && width === rect[2] && height === rect[3],
    )
  } catch {
    return
  }
}
