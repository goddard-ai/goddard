import AppKit
import WebKit

@MainActor
final class TerminalSmoke: NSObject, WKScriptMessageHandler {
    var finished = false
    var failure: String?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !finished, let body = message.body as? [String: Any] else { return }
        if body["type"] as? String == "error" {
            failure = body["message"] as? String ?? "Terminal startup failed."
            finished = true
        }
        if body["type"] as? String == "ready" {
            guard let cols = body["cols"] as? Int, let rows = body["rows"] as? Int,
                  cols > 0, rows > 0, let webView = message.webView else {
                failure = "Terminal dimensions were invalid."
                finished = true
                return
            }
            webView.evaluateJavaScript("""
                window.terminalWrite(btoa('One terminal smoke'));
                window.terminalScrollback().includes('One terminal smoke');
                """) { value, error in
                if error != nil || value as? Bool != true {
                    self.failure = "Terminal output was not present in scrollback."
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
    print("WebKit terminal initialized and retained output.")
}
