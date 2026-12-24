// Text-only WebKit check in an offscreen AppKit window.
import AppKit
import WebKit

final class Probe: NSObject, WKScriptMessageHandler, WKURLSchemeHandler, WKNavigationDelegate {
    var messages: [[String: Any]] = []
    var requests = 0
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        if let body = message.body as? String, let data = body.data(using: .utf8),
           let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any] { messages.append(value) }
    }
    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        requests += 1
        urlSchemeTask.didFailWithError(NSError(domain: "WireframeProbe", code: 1))
    }
    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {}
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url?.absoluteString ?? ""
        decisionHandler(url == "about:blank" || url == "about:srcdoc" ? .allow : .cancel)
    }
}

final class AppSurface: NSView {
    override var acceptsFirstResponder: Bool { true }
}

func pump(_ seconds: TimeInterval = 0.1) {
    let until = Date().addingTimeInterval(seconds)
    while Date() < until { _ = RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.01)) }
}
func fail(_ message: String) -> Never { fputs("FAIL: \(message)\n", stderr); exit(1) }
let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let probe = Probe()
let configuration = WKWebViewConfiguration()
configuration.websiteDataStore = .nonPersistent()
configuration.setURLSchemeHandler(probe, forURLScheme: "probe")
configuration.userContentController.add(probe, name: "wireframe")
// An unshown WKWebView suspends animation frames. Drive the controller's
// scheduled layout callbacks with timers while retaining real DOM geometry.
configuration.userContentController.addUserScript(WKUserScript(source: "window.ipc={postMessage:body=>window.webkit.messageHandlers.wireframe.postMessage(body)}; window.requestAnimationFrame=callback=>setTimeout(()=>callback(performance.now()),0)", injectionTime: .atDocumentStart, forMainFrameOnly: true))
let bounds = NSRect(x: 0, y: 0, width: 800, height: 700)
let window = NSWindow(contentRect: bounds, styleMask: [.titled], backing: .buffered, defer: false)
let appSurface = AppSurface(frame: bounds)
window.contentView = appSurface
let web = WKWebView(frame: bounds, configuration: configuration)
appSurface.addSubview(web)
web.navigationDelegate = probe
let html = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
web.loadHTMLString(html, baseURL: nil)
let deadline = Date().addingTimeInterval(20)
while !probe.messages.contains(where: { $0["type"] as? String == "ready" }) && Date() < deadline { pump() }
guard probe.messages.contains(where: { $0["type"] as? String == "ready" }) else { fail("trusted controller did not become ready") }

func evaluate(_ script: String) -> Any? {
    var done = false
    var result: Any?
    var failure: Error?
    web.evaluateJavaScript(script) { value, error in result = value; failure = error; done = true }
    let deadline = Date().addingTimeInterval(10)
    while !done && Date() < deadline { pump(0.01) }
    guard done else { fail("JavaScript evaluation timed out") }
    if let failure { fail("JavaScript: \(failure.localizedDescription)") }
    return result
}
func check(_ script: String, _ message: String) {
    guard evaluate(script) as? Bool == true else { fail(message) }
}
func latestEdit() -> Int {
    guard let edit = probe.messages.last(where: { $0["type"] as? String == "startEditing" })?["edit"] as? Int else {
        fail("the annotation editor did not ask the host for focus")
    }
    return edit
}
check("window.authoredScriptRan === undefined", "authored script escaped its sandbox")
check("getComputedStyle(document.querySelector('iframe').contentDocument.body).color === 'rgb(11, 22, 33)'", "active theme did not reach authored content")
_ = evaluate("window.goddardWireframe.setTheme({'--wf-text':'rgb(33, 22, 11)'}); true")
check("getComputedStyle(document.querySelector('iframe').contentDocument.body).color === 'rgb(33, 22, 11)'", "theme change did not update existing content")
guard probe.requests == 0 else { fail("authored content loaded an external resource") }
guard window.makeFirstResponder(appSurface) else { fail("could not focus the app surface") }
let mockInput = evaluate("""
    (() => {
        const doc = document.querySelector('iframe').contentDocument;
        const field = doc.querySelector('#mock-input');
        field.focus();
        return { focused: doc.activeElement === field, inert: field.inert };
    })()
    """) as? [String: Bool]
guard mockInput == ["focused": false, "inert": true] else {
    fail("mock input focus policy failed: \(String(describing: mockInput))")
}
_ = evaluate("window.goddardWireframe.selectScreen('empty'); window.goddardWireframe.selectScreen('tasks'); true")
pump()
guard window.firstResponder === appSurface,
      !probe.messages.contains(where: { $0["type"] as? String == "startEditing" }) else {
    fail("passive preview interaction requested the keyboard")
}
_ = evaluate("""
    const stage = document.querySelector('.stage');
    const frame = document.querySelector('iframe');
    const origin = frame.getBoundingClientRect();
    const anchor = frame.contentDocument.querySelector('[data-wireframe-id=task-sidebar]').getBoundingClientRect();
    const scale = origin.width / frame.offsetWidth;
    window.goddardWireframe.setCommentMode(true);
    stage.dispatchEvent(new MouseEvent('click', {bubbles: true, clientX: origin.left + (anchor.left + 8) * scale,
        clientY: origin.top + (anchor.top + 8) * scale}));
    true
    """)
check("document.querySelector('#thread-title').textContent === 'Task navigation'", "selecting a point in the viewport lost its annotation anchor")
_ = evaluate("document.querySelector('#close').click(); true")
pump()

let thread = "22222222-2222-4222-8222-222222222222"
let message = "33333333-3333-4333-8333-333333333333"
let initial: [String: Any] = ["id": thread, "screen": "tasks", "anchor": "task-sidebar", "label": "Task navigation", "resolved": false, "unread": true,
    "messages": [["id": message, "authorLabel": "Agent", "body": "Keep navigation visible"]]]
func threads(_ value: [[String: Any]], request: String? = nil) {
    let data = try! JSONSerialization.data(withJSONObject: value)
    let json = String(data: data, encoding: .utf8)!
    let key = request.map { "\"\($0)\"" } ?? "null"
    _ = evaluate("window.goddardWireframe.setThreads(\(json), \(key)); true")
    pump(0.15)
}
threads([initial])
check("document.querySelectorAll('.pin').length === 1", "agent comment has no marker")
_ = evaluate("document.querySelector('.pin').click(); true")
pump()
let firstEdit = latestEdit()
check("document.querySelector('dialog').open && document.activeElement !== document.querySelector('textarea')", "comment focused before the host granted the keyboard")
let bindings = #"""
    [[{"key":"j","control":false,"alt":false,"shift":false,"platform":true,"function":false},
      {"key":"l","control":false,"alt":false,"shift":false,"platform":true,"function":false}]]
    """#
_ = evaluate("window.goddardWireframe.grantKeyboard(\(firstEdit), \(bindings)); true")
check("document.activeElement === document.querySelector('textarea')", "the host grant did not focus the reply")
_ = evaluate("""
    for (const key of ['j', 'l']) document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {
        key, metaKey: true, bubbles: true, cancelable: true,
    })); true
    """)
pump()
guard probe.messages.last(where: { $0["type"] as? String == "focusComposer" })?["edit"] as? Int == firstEdit else {
    fail("a configured Focus Composer sequence did not reach the app")
}
check("(() => { const r = document.querySelector('dialog').getBoundingClientRect(); return r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })()", "comment popover escaped the preview bounds")
guard probe.messages.contains(where: { $0["type"] as? String == "read" }) else { fail("opening a thread did not mark it read") }
var read = initial; read["unread"] = false
threads([read])
check("document.querySelectorAll('.pin').length === 1 && !document.querySelector('.pin').classList.contains('unread')", "reading removed the marker or retained its unread cue")
_ = evaluate("document.querySelector('textarea').value = 'My reply <literal>'; document.querySelector('#save').click(); true")
pump()
guard let reply = probe.messages.last(where: { $0["type"] as? String == "reply" }),
      reply["body"] as? String == "My reply <literal>", let key = reply["key"] as? String else { fail("reply did not reach the host intact") }
_ = evaluate("window.goddardWireframe.setError('Temporary save failure'); true")
check("document.querySelector('textarea').value === 'My reply <literal>' && !document.querySelector('textarea').disabled", "save failure lost the reply draft")
// Saving another draft must not discard the original retry identity: its
// earlier request may have reached the daemon before the connection failed.
_ = evaluate("document.querySelector('#close').click(); window.goddardWireframe.startComment(null); document.querySelector('textarea').value = 'Another draft'; document.querySelector('#save').click(); true")
pump()
_ = evaluate("window.goddardWireframe.setError('Temporary save failure'); document.querySelector('#close').click(); document.querySelector('.pin').click(); true")
check("document.querySelector('textarea').value === 'My reply <literal>'", "switching threads lost the reply draft")
_ = evaluate("document.querySelector('#save').click(); true")
pump()
guard probe.messages.last(where: { $0["type"] as? String == "reply" })?["key"] as? String == key else { fail("retry changed the idempotency key") }
var saved = read
saved["messages"] = [["id": message, "authorLabel": "Agent", "body": "Keep navigation visible"], ["id": "44444444-4444-4444-8444-444444444444", "authorLabel": "You", "body": "My reply <literal>"]]
threads([saved], request: key)
check("document.querySelector('#messages').textContent.includes('My reply <literal>') && document.querySelector('textarea').value === ''", "saved reply was not displayed as plain text")
_ = evaluate("document.querySelector('#stage').click(); true")
pump()
guard probe.messages.contains(where: { $0["type"] as? String == "stage" }) else { fail("explicit feedback staging did not reach the host") }
var orphaned = saved; orphaned["anchor"] = "removed-element"
threads([orphaned])
check("document.querySelectorAll('.pin').length === 0 && document.querySelector('#threads').textContent.includes('Anchor removed')", "removed anchor lost its discussion or retained an incorrect marker")
threads([saved])
check("document.querySelectorAll('.pin').length === 1", "restoring an anchor did not restore its marker")
var emptyThread = saved
emptyThread["screen"] = "empty"
emptyThread.removeValue(forKey: "anchor")
threads([emptyThread])
_ = evaluate("window.goddardWireframe.setCommentMode(true); window.goddardWireframe.selectThread('\(thread)'); const draftField = document.querySelector('textarea'); draftField.value = 'Draft before reload'; draftField.dispatchEvent(new Event('input')); true")
pump()
guard let state = probe.messages.last(where: { $0["type"] as? String == "viewState" })?["state"] else {
    fail("preview did not report its view state")
}
let stateData = try JSONSerialization.data(withJSONObject: state)
let stateJSON = String(decoding: stateData, as: UTF8.self).replacingOccurrences(of: "<", with: "\\u003c")
let reloaded = html.replacingOccurrences(of: "const config = {", with: "const config = {\"viewState\":\(stateJSON),")
probe.messages.removeAll()
guard window.makeFirstResponder(appSurface) else { fail("could not focus the app surface before reload") }
web.loadHTMLString(reloaded, baseURL: nil)
let reloadDeadline = Date().addingTimeInterval(20)
while !probe.messages.contains(where: { $0["type"] as? String == "ready" }) && Date() < reloadDeadline { pump() }
guard probe.messages.contains(where: { $0["type"] as? String == "ready" }) else { fail("reloaded preview did not become ready") }
threads([emptyThread])
check("document.querySelector('iframe').contentDocument.querySelector('[data-wireframe-screen=empty]').style.display !== 'none' && document.body.classList.contains('comment-mode')", "reload lost the selected screen or comment selection mode")
check("document.querySelector('dialog').open && document.querySelector('textarea').value === 'Draft before reload'", "reload lost the open thread or reply draft")
guard window.firstResponder === appSurface else { fail("restored dialog took native keyboard focus") }
check("document.activeElement === document.body && !document.querySelector('dialog').inert", "restored thread took focus or left the dialog inert")
guard !probe.messages.contains(where: { $0["type"] as? String == "startEditing" }) else { fail("restored editor asked for focus") }
_ = evaluate("document.querySelector('textarea').click(); true")
pump()
let resumedEdit = latestEdit()
_ = evaluate("""
    window.goddardWireframe.grantKeyboard(\(resumedEdit), []);
    document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape', bubbles:true, cancelable:true}));
    window.goddardWireframe.grantKeyboard(\(resumedEdit), []);
    true
    """)
pump()
guard probe.messages.last(where: { $0["type"] as? String == "stopEditing" })?["edit"] as? Int == resumedEdit else {
    fail("Escape did not return focus")
}
check("!document.querySelector('dialog').open && document.activeElement !== document.querySelector('textarea')", "a late focus grant reopened the editor")
_ = evaluate("window.goddardWireframe.selectThread('\(thread)'); true")
check("document.querySelector('textarea').value === 'Draft before reload'", "returning focus lost the annotation draft")
pump()
let savingEdit = latestEdit()
_ = evaluate("window.goddardWireframe.grantKeyboard(\(savingEdit), []); document.querySelector('#save').click(); true")
pump()
guard let delayedKey = probe.messages.last(where: { $0["type"] as? String == "reply" })?["key"] as? String else {
    fail("the delayed reply did not reach the host")
}
_ = evaluate("window.goddardWireframe.revokeKeyboard(\(savingEdit)); true")
guard window.makeFirstResponder(appSurface) else { fail("the host could not reclaim focus before the save response") }
threads([emptyThread], request: delayedKey)
guard latestEdit() == savingEdit && window.firstResponder === appSurface else {
    fail("the save response took focus back after the host reclaimed it")
}
check("!document.querySelector('dialog').open", "the delayed save reopened the editor")
print("PASS: WebKit isolation, resource blocking, live theme, persistent markers, reply retry/draft, feedback staging, removed/restored anchors, preview reload state and focus")
configuration.userContentController.removeScriptMessageHandler(forName: "wireframe")
