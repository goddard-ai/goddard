import AppKit
import WebKit

@MainActor
final class TerminalSmoke: NSObject, WKScriptMessageHandler {
    var shortcuts: [String] = []
    // First a queued step in the worker, then initial, next and previous without a worker.
    var expectedFind = [("Recovered", 0), ("covered", 1), ("covered", 0), ("covered", 1)]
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
        if body["type"] as? String == "findResult", let webView = message.webView {
            guard let (query, index) = expectedFind.first, body["query"] as? String == query,
                  body["total"] as? Int == 2, body["current"] as? Int == index else {
                failure = "Terminal Find returned stale results or lost navigation. \(body)"
                finished = true
                return
            }
            expectedFind.removeFirst()
            let script: String
            switch expectedFind.count {
            case 3:
                // Start another request. Its reply listener closes Find and disables workers.
                script = "window.terminalFind('output'); true"
            case 2:
                script = "window.terminalFind('covered', 1); true"
            case 1:
                script = "window.terminalFind('covered', -1); true"
            default:
                script = "window.terminalFind(''); window.searchReplies >= 4 && window.workerBlocked"
            }
            let last = expectedFind.isEmpty
            webView.evaluateJavaScript(script) { value, error in
                if value as? Bool != true {
                    self.failure = error?.localizedDescription ?? "Terminal Find did not exercise both search paths."
                    self.finished = true
                } else if last {
                    self.finished = true
                }
            }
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
                    window.terminalRestore('Recovered terminal output Recovered');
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
                    // Change the query just before the renderer handles the first worker reply.
                    window.searchReplies = 0;
                    window.Worker = class extends Worker {
                        postMessage(request) {
                            this.closing = request.query === 'output';
                            super.postMessage(request);
                            // Invalidate the second snapshot before its reply can arrive.
                            if (window.searchReplies === 1) {
                                const row = document.querySelector('.term-grid .term-row');
                                row.appendChild(document.createTextNode(''));
                            }
                        }
                        constructor(...args) {
                            super(...args);
                            this.addEventListener('message', () => {
                                if (++window.searchReplies === 1) {
                                    window.terminalFind('Recovered');
                                    window.terminalFind('Recovered', -1);
                                } else if (this.closing) {
                                    window.terminalFind('');
                                    window.Worker = window.failDecode ? class extends Worker {
                                        postMessage() {
                                            window.workerBlocked = true;
                                            queueMicrotask(() => this.dispatchEvent(new MessageEvent('messageerror')));
                                        }
                                    } : class {
                                        constructor() {
                                            window.workerBlocked = true;
                                            throw new Error('Workers unavailable');
                                        }
                                    };
                                    window.terminalFind('covered');
                                }
                            });
                        }
                    };
                    window.terminalFind('terminal');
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
                if self.failure != nil { self.finished = true }
            }
        }
    }
}

@MainActor
func checkTerminal(_ html: String, failDecode: Bool) {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    // An offscreen WKWebView suspends animation frames. Let WTerm flush its grid.
    config.userContentController.addUserScript(WKUserScript(source: """
        window.failDecode = \(failDecode);
        window.requestAnimationFrame = callback => setTimeout(() => callback(performance.now()), 16);
        window.cancelAnimationFrame = clearTimeout;
        """, injectionTime: .atDocumentStart, forMainFrameOnly: true))
    let smoke = TerminalSmoke()
    config.userContentController.add(smoke, name: "terminal")
    let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 480), configuration: config)
    view.loadHTMLString(html, baseURL: nil)
    let deadline = Date().addingTimeInterval(15)
    while !smoke.finished && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.025))
    }
    if !smoke.finished || smoke.failure != nil {
        FileHandle.standardError.write(Data(((smoke.failure ?? "Terminal smoke check timed out.") + "\n").utf8))
        exit(1)
    }
    guard smoke.shortcuts == ["split", "maximize"] else {
        FileHandle.standardError.write(Data("Unexpected terminal shortcut dispatch.\n".utf8))
        exit(1)
    }
}

try MainActor.assumeIsolated {
    NSApplication.shared.setActivationPolicy(.prohibited)
    let html = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
    checkTerminal(html, failDecode: false)
    checkTerminal(html, failDecode: true)
    print("WebKit terminal initialized, tracked paste mode, restored output, dispatched shortcuts and searched with and without a worker.")
}
