// Text-only check of the One host's WebKit configuration, without a navigation delegate.
import AppKit
import WebKit

final class Probe: NSObject, WKURLSchemeHandler, WKScriptMessageHandler {
    var ready = false
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let body = message.body as? String,
              let data = body.data(using: .utf8),
              let event = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        if event["instance"] as? String == "test" && event["document"] as? String == "task-review"
            && event["type"] as? String == "ready" { ready = true }
    }
    var requests = 0
    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        requests += 1
        task.didFailWithError(NSError(domain: "WireframeProbe", code: 1))
    }
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

func require(_ ok: Bool, _ message: String) {
    if !ok { fputs("FAIL: \(message)\n", stderr); exit(1) }
}
func wait(_ ready: () -> Bool) {
    let deadline = Date().addingTimeInterval(10)
    while !ready() && Date() < deadline {
        _ = RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.02))
    }
    require(ready(), "WebKit timed out")
}

NSApplication.shared.setActivationPolicy(.prohibited)
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
config.preferences.javaScriptCanOpenWindowsAutomatically = false
let probe = Probe()
config.userContentController.add(probe, name: "wireframe")
config.setURLSchemeHandler(probe, forURLScheme: "probe")
var compiled: WKContentRuleList?
WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "one-wireframe-test", encodedContentRuleList: CommandLine.arguments[2]) { list, error in
    require(error == nil, "Could not compile content rules")
    compiled = list
}
wait { compiled != nil }
config.userContentController.add(compiled!)
let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 700), configuration: config)
web.allowsLinkPreview = false
let html = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
web.loadHTMLString(html, baseURL: nil)
func evaluate(_ js: String) -> Bool {
    var result: Bool?
    web.evaluateJavaScript(js) { value, error in result = value as? Bool ?? false }
    wait { result != nil }
    return result!
}
wait { probe.ready }
wait { evaluate("document.querySelector('iframe')?.contentDocument?.querySelector('#mock-input')?.inert === true") }
require(evaluate("window.authoredScriptRan === undefined"), "authored script executed")
require(evaluate("getComputedStyle(document.querySelector('iframe').contentDocument.body).color === 'rgb(11, 22, 33)'"), "theme missing")
require(evaluate("window.goddardWireframe.selectScreen('empty'); document.querySelector('iframe').contentDocument.querySelector('[data-wireframe-screen=tasks]').style.display === 'none'"), "screen did not change")
require(evaluate("const doc = document.querySelector('iframe').contentDocument; doc.querySelector('#external').click(); doc.querySelector('#download').click(); true"), "could not exercise mock links")
RunLoop.current.run(until: Date().addingTimeInterval(0.5))
require(probe.requests == 0, "authored content made an external request")
require(evaluate("document.querySelector('iframe').contentDocument === doc"), "frame navigated")
print("Offscreen WebKit passed isolation, theme and screen checks.")
