import AppKit
import CoreText

// Run inside a disposable background-only bundle so AppKit applies
// ATSApplicationFontsPath without starting the desktop client.
NSApplication.shared.setActivationPolicy(.prohibited)
let family = "JetBrains Mono"
guard NSFontManager.shared.availableFontFamilies.contains(family),
      let resources = Bundle.main.resourceURL else {
    print("AppKit did not list the bundled code family.")
    exit(1)
}

for face in CommandLine.arguments.dropFirst() {
    let name = "JetBrainsMono-" + face
    let expected = resources.appendingPathComponent("fonts/\(name).ttf")
    guard let font = NSFont(name: name, size: 13),
          font.familyName == family,
          let url = CTFontCopyAttribute(font, kCTFontURLAttribute) as? URL,
          url.resolvingSymlinksInPath() == expected.resolvingSymlinksInPath() else {
        print("AppKit did not resolve \(name) from the preview resources.")
        exit(1)
    }
}
print("AppKit resolved the bundled JetBrains Mono family and all four faces.")
