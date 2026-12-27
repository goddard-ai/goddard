import AppKit
import WebKit

@MainActor
final class TerminalSmoke: NSObject, WKScriptMessageHandler {
    var shortcuts: [String] = []
    var finished = false
    var failure: String?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !finished, let body = message.body as? [String: Any] else { return }
        if body["type"] as? String == "error" {
            failure = body["message"] as? String ?? "Terminal startup failed."
            finished = true
        }
        if body["type"] as? String == "shortcut", let shortcut = body["shortcut"] as? String {
            shortcuts.append(shortcut)
        }
        if body["type"] as? String == "ready" {
            guard let cols = body["cols"] as? Int, let rows = body["rows"] as? Int,
                  cols > 0, rows > 0, let webView = message.webView else {
                failure = "Terminal dimensions were invalid."
                finished = true
                return
            }
            webView.evaluateJavaScript("""
                (() => {
                    window.terminalWrite(btoa('One terminal smoke'));
                    if (!window.terminalScrollback().includes('One terminal smoke'))
                        return 'Terminal output was not present in scrollback.';
                    window.terminalWrite(btoa('\\x1b[?2004h'));
                    if (window.terminalMode() !== 'bracketed')
                        return 'The renderer did not report bracketed paste mode.';
                    window.terminalReset();
                    if (window.terminalMode() !== 'plain')
                        return 'Reset did not restore plain terminal mode.';
                    window.terminalRestore('Recovered terminal output');
                    const scrollback = window.terminalScrollback();
                    if (!scrollback.includes('Recovered terminal output') || scrollback.includes('One terminal smoke'))
                        return 'Reset and restore did not replace the previous terminal output.';
                    const press = (key, code, modifiers) => document.dispatchEvent(
                        new KeyboardEvent('keydown', { key, code, metaKey: true, cancelable: true, ...modifiers })
                    );
                    if (press('∂', 'KeyD', { altKey: true }) ||
                        press('Enter', 'Enter', { shiftKey: true }) ||
                        press('Enter', 'Enter', { shiftKey: true, repeat: true }))
                        return 'Terminal shortcut reached the shell.';
                    return '';
                })();
                """) { value, error in
                if let error {
                    self.failure = error.localizedDescription
                } else if let result = value as? String {
                    self.failure = result.isEmpty ? nil : result
                } else {
                    self.failure = "The terminal check returned an invalid result."
                }
                self.finished = true
            }
        }
    }
}

try MainActor.assumeIsolated {
    NSApplication.shared.setActivationPolicy(.prohibited)
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    let smoke = TerminalSmoke()
    config.userContentController.add(smoke, name: "terminal")
    let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 480), configuration: config)
    let html = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
    view.loadHTMLString(html, baseURL: nil)
    let deadline = Date().addingTimeInterval(15)
    while !smoke.finished && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.025))
    }
    if !smoke.finished || smoke.failure != nil {
        FileHandle.standardError.write(Data(((smoke.failure ?? "Terminal did not become ready.") + "\n").utf8))
        exit(1)
    }
    guard smoke.shortcuts == ["split", "maximize"] else {
        FileHandle.standardError.write(Data("Unexpected terminal shortcut dispatch.\n".utf8))
        exit(1)
    }
    print("WebKit terminal initialized, tracked paste mode, restored output and dispatched shortcuts.")
}
