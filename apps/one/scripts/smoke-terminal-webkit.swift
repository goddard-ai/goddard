import AppKit
import WebKit

@MainActor
final class TerminalSmoke: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        failure = "Terminal WebKit process terminated."
        finished = true
    }
    var mouse: [String] = []
    var commandRequests = 0
    var commandModes: [Bool] = []
    var findRequests = 0
    var input: [String] = []
    var pastes: [String] = []
    var checkingInput = false
    var shortcuts: [String] = []
    var serverTabs: [Bool] = []
    var fontActions: [String] = []
    // First a queued step in the worker, then initial, next and previous without a worker.
    var expectedFind = [("Recovered", 0), ("covered", 1), ("covered", 0), ("covered", 1)]
    var stage = "startup"
    var finished = false
    var failure: String?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !finished, let body = message.body as? [String: Any] else { return }
        if body["type"] as? String == "stage", let name = body["name"] as? String {
            stage = name
        }
        if body["type"] as? String == "resize", let cols = body["cols"] as? Int {
            message.webView?.evaluateJavaScript("window.gridCols = \(cols); true")
        }
        if body["type"] as? String == "mouse", let data = body["data"] as? String {
            mouse.append(data)
        }
        if body["type"] as? String == "findOpen" { findRequests += 1 }
        if body["type"] as? String == "inputCheck" { checkingInput = body["active"] as? Bool == true }
        if checkingInput, body["type"] as? String == "paste", let data = body["data"] as? String {
            pastes.append(data)
        }
        if checkingInput, body["type"] as? String == "input", let data = body["data"] as? String {
            input.append(data)
        }
        if body["type"] as? String == "commandMode" {
            guard body["watch"] as? Int == 7, let bracketed = body["bracketed"] as? Bool else {
                failure = "Unexpected command mode observation."
                finished = true
                return
            }
            commandModes.append(bracketed)
        }
        if body["type"] as? String == "fontSize", let action = body["action"] as? String {
            fontActions.append(action)
        }
        if body["type"] as? String == "commandOpen" { commandRequests += 1 }
        if body["type"] as? String == "error" {
            failure = body["message"] as? String ?? "Terminal startup failed."
            finished = true
        }
        if body["type"] as? String == "openServer", let inTab = body["inTab"] as? Bool {
            serverTabs.append(inTab)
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
            stage = expectedFind.isEmpty ? "history selection" : "find (\(expectedFind.count) replies left)"
            let script: String
            switch expectedFind.count {
            case 3:
                // Start another request. Its reply listener closes Find and disables workers.
                script = "window.terminalFind('output'); true"
            case 2:
                script = "window.pressGrid('g', 'KeyG', {metaKey: true})"
            case 1:
                script = "window.pressGrid('G', 'KeyG', {metaKey: true, shiftKey: true})"
            default:
                script = """
                    (() => {
                        window.terminalFind('');
                        window.terminalWrite(btoa('expired-row' + '\\r\\nolder'.repeat(200)));
                        window.writeHistory(2000);
                        for (let i = 0; i < 79; i++) window.terminalWrite(btoa('\\r\\nmore'.repeat(100)));
                        window.terminalWrite(btoa(' https://example.test/doc \\x1b]8;;https://example.test/secret\\x07lab\\x1b[31mel\\x1b[0m\\x1b]8;;\\x07 final-marker'));
                        window.terminalWrite(btoa('\\r\\n\\x1b]8;;file:///tmp/local\\x07local\\x1b]8;;\\x07 \\x1b]8;;invalid:target\\x07https://example.test/fake\\x1b]8;;\\x07'));
                        function checkSelection() {
                            const grid = document.querySelector('.term-grid');
                            if (!grid?.textContent.includes('final-marker')) {
                                requestAnimationFrame(checkSelection);
                                return;
                            }
                            const row = [...grid.querySelectorAll('.term-row')].findLast(item =>
                                item.textContent.includes('https://example.test/doc'));
                            if (!row) throw new Error('Missing link fixture');
                            row.scrollIntoView({block:'end'});
                            const range = document.createRange();
                            range.selectNodeContents(row);
                            const hover = (metaKey, altKey, word = 'example', targetRow = row, shiftKey = false) => {
                                range.selectNodeContents(targetRow);
                                const rect = range.getBoundingClientRect();
                                window.dispatchEvent(new MouseEvent('mousemove', {
                                    clientX:rect.left + (targetRow.textContent.indexOf(word) + 1) * rect.width / targetRow.textContent.length,
                                    clientY:rect.top + rect.height / 2, metaKey, altKey, shiftKey
                                }));
                                return document.querySelector('#terminal').hasAttribute('data-link');
                            };
                            window.terminalConfigureLinks({modifier:'cmd_or_ctrl', openInMouseMode:true}, false);
                            window.terminalWrite(btoa('\\x1b[?1000h'));
                            const bypass = !hover(true,false) && hover(true,false,'example',row,true);
                            window.terminalWrite(btoa('\\x1b[?1000l'));
                            const command = bypass && hover(true,false) && !hover(false,true);
                            window.terminalConfigureLinks({modifier:'alt', openInMouseMode:true}, false);
                            const files = row.nextElementSibling;
                            files.scrollIntoView({block:'end'});
                            const remote = hover(false,true,'local',files) || hover(false,true,'https',files);
                            window.terminalConfigureLinks({modifier:'alt', openInMouseMode:true}, true);
                            if (remote || !hover(false,true,'local',files) || !command || !hover(false,true) || hover(true,false) ||
                                !hover(false,true,'label') || CSS.highlights.get('terminal-link').values().next().value.toString() !== 'label' ||
                                grid.textContent.includes('/secret')) {
                                window.webkit.messageHandlers.terminal.postMessage({type:'error',message:'Terminal link modifier did not update.'});
                                return;
                            }
                            window.terminalSelectAll();
                            const text = window.getSelection().toString();
                            const copied = window.terminalScrollback();
                            const full = [text, copied].every(value =>
                                value.includes('first-history-row') && value.includes('last-history-row') &&
                                !value.includes('expired-row')
                            );
                            const rows = grid.querySelectorAll('.term-scrollback-row').length;
                            const concealed = text.includes('hidden-history') || text.includes('concealed-fixture');
                            const pane = document.getElementById('terminal');
                            pane.scrollTop = 0;
                            const untouched = window.terminalPreparePaste() === false &&
                                !window.getSelection().isCollapsed && pane.scrollTop === 0;
                            window.terminalInserted(false);
                            const inserted = window.getSelection().isCollapsed && pane.scrollTop === 0;
                            window.terminalSelectAll();
                            window.terminalInserted(true);
                            const cleared = untouched && inserted && window.getSelection().isCollapsed &&
                                pane.scrollHeight > pane.clientHeight &&
                                pane.scrollHeight - pane.scrollTop - pane.clientHeight <= 1;
                            if (window.failDecode) {
                                window.webkit.messageHandlers.terminal.postMessage({type:'stage', name:'wide history rollover'});
                                // Overflow Ghostty's page budget in a wide pane between paints.
                                for (let i = 0; i < 16; i++) {
                                    const lines = Array.from({ length: 1000 }, (_, n) => 'roll-' + (1000 * i + n));
                                    window.terminalWrite(btoa('\\r\\n' + lines.join('\\r\\n')));
                                }
                                requestAnimationFrame(checkRollover);
                            } else checkReconnect();
                            function checkRollover() {
                                if (!grid.lastElementChild.textContent.includes('roll-15999')) {
                                    requestAnimationFrame(checkRollover);
                                    return;
                                }
                                const expected = window.terminalScrollback().split('\\n');
                                const rendered = grid.querySelectorAll('.term-row');
                                if (window.gridCols < 300 || expected.length !== rendered.length ||
                                    expected.length <= 10000 || !expected.every((line, i) =>
                                        line === rendered[i].textContent.trimEnd())) {
                                    window.webkit.messageHandlers.terminal.postMessage({
                                        type: 'error', message: 'History diverged at ' + window.gridCols +
                                            ' columns: ' + rendered.length + ' rendered, ' + expected.length + ' retained.'
                                    });
                                    return;
                                }
                                checkReconnect();
                            }
                            function checkReconnect() {
                                window.webkit.messageHandlers.terminal.postMessage({type:'stage', name:'reconnect replay'});
                                // A daemon replay can arrive before the renderer gets another frame.
                                window.terminalReset();
                                window.terminalWrite(btoa('replay-start' + '\\r\\nreplayed'.repeat(100) + 'replay-end'));
                                function checkReplay() {
                                    if (!grid.textContent.includes('replay-end')) {
                                        requestAnimationFrame(checkReplay);
                                        return;
                                    }
                                    window.terminalSelectAll();
                                    const selected = window.getSelection().toString();
                                    const replayed = selected.includes('replay-start') && !selected.includes('more');
                                    window.webkit.messageHandlers.terminal.postMessage({
                                        type: 'selectionCheck', full, cleared, concealed, rows, replayed
                                    });
                                }
                                requestAnimationFrame(checkReplay);
                            }
                        }
                        requestAnimationFrame(checkSelection);
                        return window.searchReplies >= 4 && window.workerBlocked;
                    })()
                    """
            }
            webView.evaluateJavaScript(script) { value, error in
                if value as? Bool != true {
                    self.failure = (error as NSError?)?.userInfo["WKJavaScriptExceptionMessage"] as? String ?? "Terminal Find did not exercise both search paths."
                    self.finished = true
                }
            }
        }
        if body["type"] as? String == "selectionCheck" {
            if body["full"] as? Bool != true || body["cleared"] as? Bool != true || body["replayed"] as? Bool != true ||
                body["concealed"] as? Bool != false || body["rows"] as? Int != 10_000 {
                failure = "Terminal selection did not cover history or clear on paste. \(body)"
            }
            finished = true
        }
        if body["type"] as? String == "ready" {
            stage = "input and worker search"
            guard let cols = body["cols"] as? Int, let rows = body["rows"] as? Int,
                  cols > 0, rows > 0, let webView = message.webView else {
                failure = "Terminal dimensions were invalid."
                finished = true
                return
            }
            webView.evaluateJavaScript("""
                (() => {
                    window.gridCols ??= \(cols);
                    const first = document.querySelector('.term-grid .term-row');
                    const box = first.getBoundingClientRect();
                    const pointer = (type, row, buttons = 0, shiftKey = false) => {
                        first.dispatchEvent(new MouseEvent(type, {
                            bubbles:true, cancelable:true, clientX:box.left + 2,
                            clientY:box.top + row * box.height + 2, buttons, shiftKey,
                        }));
                    };
                    window.terminalWrite(btoa('\\x1b[?1006h\\x1b[?1003h'));
                    pointer('mousemove', 0);
                    pointer('mousemove', 0);
                    pointer('mousemove', 1, 0, true);
                    pointer('mousemove', 2);
                    window.terminalWrite(btoa('\\x1b[?1003l\\x1b[?1002h'));
                    pointer('mousemove', 1);
                    pointer('mousedown', 0, 1);
                    pointer('mousemove', 1, 1);
                    pointer('mouseup', 1);
                    window.terminalWrite(btoa('\\x1b[?1002l\\x1b[?1006l'));
                    pointer('mousemove', 0);
                    window.terminalWatchCommandMode(7);
                    window.terminalWrite(btoa('One terminal smoke'));
                    if (!window.terminalScrollback().includes('One terminal smoke'))
                        return 'Terminal output was not present in scrollback.';
                    window.terminalWrite(btoa('\\x1b[?2004h'));
                    if (window.terminalMode() !== 'bracketed')
                        return 'The renderer did not report bracketed paste mode.';
                    const colors = document.getElementById('terminal').style;
                    // Font changes resize the grid, including empty rows after the fixture.
                    const textBeforeResize = window.terminalScrollback().trimEnd();
                    if (![...document.fonts].some(f => f.family.includes('JetBrains Mono') && f.status === 'loaded'))
                        return 'Bundled terminal face did not load.';
                    for (const [size, face] of [[15, 'Menlo'], [12.5, 'JetBrains Mono']]) {
                        window.terminalSetFont(size, face);
                        if (colors.getPropertyValue('--term-font-size') !== size + 'px' ||
                            !colors.getPropertyValue('--term-font-family').includes(face))
                            return 'Terminal font did not change to ' + face;
                        if (window.terminalScrollback().trimEnd() !== textBeforeResize || window.terminalMode() !== 'bracketed')
                            return 'A font change reset terminal content or input state.';
                    }
                    const before = window.terminalScrollback();
                    for (const mode of ['dark', 'light', 'system']) {
                        window.terminalSetTheme({mode, light:'github_light', dark:'dracula_dark'});
                        const dark = mode === 'dark' || (mode === 'system' && matchMedia('(prefers-color-scheme: dark)').matches);
                        const palette = window.terminalPalettes[dark ? 'dracula_dark' : 'github_light'];
                        if (colors.getPropertyValue('--term-bg') !== palette.background ||
                            colors.getPropertyValue('--term-fg') !== palette.foreground ||
                            palette.ansi.some((color, i) => colors.getPropertyValue('--term-color-' + i) !== color))
                            return 'Terminal palette did not update for ' + mode;
                        if (window.terminalScrollback() !== before || window.terminalMode() !== 'bracketed')
                            return 'A theme change reset terminal content or input state.';
                    }
                    window.terminalSetTheme({mode:'system', light:'light', dark:'dark'});
                    window.writeHistory = count => window.terminalWrite(btoa(
                        '\\r\\nfirst-history-row\\r\\n\\x1b[8mhidden-history\\x1b[0m' +
                        '\\r\\nnext'.repeat(count) +
                        '\\r\\n\\x1b[8mconcealed-fixture\\x1b[0m\\r\\nlast-history-row'
                    ));
                    if (window.terminalPreparePaste() !== true)
                        return 'Menu paste did not detect bracketed mode.';
                    window.writeHistory(2000);
                    const context = window.terminalCommandContext();
                    if (context.includes('concealed-fixture') || context.includes('first-history-row') || !context.includes('last-history-row'))
                        return 'Command context did not track the tail of terminal output.';
                    window.terminalReset();
                    if (window.terminalMode() !== 'plain')
                        return 'Reset did not restore plain terminal mode.';
                    window.terminalWatchCommandMode(null);
                    window.terminalRestore('Recovered terminal output Recovered');
                    const scrollback = window.terminalScrollback();
                    if (!scrollback.includes('Recovered terminal output') || scrollback.includes('One terminal smoke'))
                        return 'Reset and restore did not replace the previous terminal output.';
                    // Drive WTerm's actual input, including the capture listener, and check
                    // the native bridge receives exactly one payload per shell key.
                    const field = document.querySelector('#terminal textarea');
                    if (!field) return 'Terminal input was not mounted.';
                    window.pressGrid = (key, code, modifiers = {}) => !field.dispatchEvent(
                        new KeyboardEvent('keydown', { key, code, bubbles: true, cancelable: true, ...modifiers })
                    );
                    const paste = text => {
                        const clipboardData = new DataTransfer();
                        clipboardData.setData('text/plain', text);
                        field.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
                    };
                    window.webkit.messageHandlers.terminal.postMessage({type:'inputCheck', active:true});
                    for (const shiftKey of [false, true])
                        for (const letter of 'ABCDEFGHIJKLMNOPQRSTUVWXYZ')
                            window.pressGrid(shiftKey ? letter : letter.toLowerCase(), 'Key' + letter, {ctrlKey:true, shiftKey});
                    for (const [key, code] of [['[','BracketLeft'], [String.fromCharCode(92),'Backslash'], [']','BracketRight']])
                        window.pressGrid(key, code, {ctrlKey:true});
                    // Control-Shift-Tab belongs to the workspace task switcher.
                    for (const key of ['Backspace', 'Escape'])
                        window.pressGrid(key, key, {ctrlKey:true, shiftKey:true});
                    window.pressGrid('∫', 'KeyB', {altKey:true});
                    for (const key of ['Backspace', 'Enter', 'Tab', 'Escape'])
                        window.pressGrid(key, key, {altKey:true});
                    window.pressGrid('Tab', 'Tab', {altKey:true, shiftKey:true});
                    for (const modifiers of [{ctrlKey:true, altKey:true}, {shiftKey:true, altKey:true}])
                        for (const key of ['Backspace', 'Enter', 'Tab', 'Escape'])
                            window.pressGrid(key, key, modifiers);
                    window.pressGrid('“', 'BracketLeft', {altKey:true});
                    window.pressGrid('«', 'Backslash', {altKey:true, ctrlKey:true});
                    window.pressGrid('C', 'KeyC', {ctrlKey:true, shiftKey:true});
                    window.pressGrid('ArrowLeft', 'ArrowLeft', {ctrlKey:true});
                    window.pressGrid('F5', 'F5', {shiftKey:true, ctrlKey:true});
                    window.pressGrid('Enter', 'Enter', {shiftKey:true});
                    window.pressGrid(' ', 'Space', {ctrlKey:true});
                    window.pressGrid('g', 'KeyG', {ctrlKey:true});
                    for (const [key, code] of [['@','Digit2'], ['^','Digit6'], ['_','Minus'], ['?', 'Slash']])
                        window.pressGrid(key, code, {ctrlKey:true, shiftKey:true});
                    for (const key of ['Backspace', 'Enter', 'Escape'])
                        window.pressGrid(key, key, {ctrlKey:true});
                    for (const key of ['F1', 'F2', 'F3', 'F4', 'F5', 'F12', 'Insert', 'Delete', 'PageUp', 'PageDown'])
                        window.pressGrid(key, key);
                    window.pressGrid('ArrowUp', 'ArrowUp');
                    window.terminalWrite(btoa('\\x1b[?1h'));
                    window.pressGrid('ArrowUp', 'ArrowUp');
                    window.pressGrid('Home', 'Home');
                    window.terminalWrite(btoa('\\x1b[?1l'));
                    // WebKit can mark the boundary key before compositionstart
                    // or after compositionend. Leave the IME's default action intact.
                    if (window.pressGrid('Enter', 'Enter', {isComposing:true}))
                        return 'Terminal intercepted IME confirmation before compositionstart.';
                    field.dispatchEvent(new CompositionEvent('compositionstart', {bubbles:true, data:''}));
                    if (window.pressGrid('ArrowDown', 'ArrowDown', {isComposing:true}) ||
                        window.pressGrid('f', 'KeyF', {metaKey:true}) ||
                        window.pressGrid('Enter', 'Enter', {shiftKey:true}))
                        return 'Terminal captured a key during composition.';
                    field.dispatchEvent(new CompositionEvent('compositionend', {bubbles:true, data:'東京'}));
                    if (window.pressGrid('Escape', 'Escape', {isComposing:true}) ||
                        window.pressGrid('Enter', 'Enter', {keyCode:229}))
                        return 'Terminal intercepted the IME boundary key.';
                    field.dispatchEvent(new CompositionEvent('compositionstart', {bubbles:true}));
                    if (window.pressGrid('Escape', 'Escape', {altKey:true}))
                        return 'Terminal captured IME cancellation.';
                    field.dispatchEvent(new CompositionEvent('compositionend', {bubbles:true, data:''}));
                    window.pressGrid('c', 'KeyC', {ctrlKey:true});
                    window.pressGrid('Enter', 'Enter');
                    paste('plain\\ntext');
                    window.terminalWrite(btoa('\\x1b[?2004h'));
                    paste('α\\nβ\\x1b[201~');
                    window.terminalWrite(btoa('\\x1b[?2004l'));
                    if (!window.pressGrid('f','KeyF',{metaKey:true})) return 'Find reached the shell.';
                    window.webkit.messageHandlers.terminal.postMessage({type:'inputCheck', active:false});
                    const press = (key, code, modifiers) => document.dispatchEvent(
                        new KeyboardEvent('keydown', { key, code, metaKey: true, cancelable: true, ...modifiers })
                    );
                    if (press('=', 'Equal', {}) || press('+', 'Equal', {shiftKey: true}) ||
                        press('-', 'Minus', {}) || press('0', 'Digit0', {}))
                        return 'Font shortcuts reached the shell.';
                    if (press('i', 'KeyI', {}) || press('i', 'KeyI', {repeat: true}))
                        return 'The command shortcut reached the shell.';
                    const inbox = () => press('I', 'KeyI', {shiftKey: true});
                    if (!inbox()) return 'Disabled Inbox intercepted terminal input.';
                    const projects = () => press('P', 'KeyP', {shiftKey: true});
                    const issue = () => press('i', 'KeyI', {altKey: true});
                    if (!projects() || !issue()) return 'Unavailable project commands intercepted input.';
                    const restored = () => press('ø', 'KeyO', {altKey: true});
                    window.terminalAvailableShortcuts({inbox:true, projects:true, issue:true, restored:true, server:true});
                    if (restored()) return 'View now reached the standalone shell.';
                    if (projects() || issue()) return 'Project command reached the standalone shell.';
                    if (inbox()) return 'Inbox shortcut reached the standalone shell.';
                    if (press('n', 'KeyN', {}) || press('n', 'KeyN', {repeat: true}) ||
                        press('N', 'KeyN', {shiftKey: true}) || press('o', 'KeyO', {}))
                        return 'A File shortcut reached the shell.';
                    window.terminalConfigureEscape(true, true, 0, true);
                    if (inbox()) return 'Inbox shortcut reached the docked shell.';
                    if (projects() || issue()) return 'Project command reached the docked shell.';
                    if (restored()) return 'View now reached the docked shell.';
                    const serverTab = () => press('Ø', 'KeyO', {altKey: true, shiftKey: true});
                    if (serverTab()) return 'Browser tab shortcut reached the docked shell.';
                    window.terminalAvailableShortcuts({inbox:false, projects:false, issue:false, server:true});
                    if (restored()) return 'Localhost shortcut did not return after dismissing View now.';
                    window.terminalAvailableShortcuts({inbox:false, projects:false, issue:false});
                    if (!restored() || !serverTab()) return 'Inactive localhost shortcuts intercepted shell input.';
                    if (!projects() || !issue()) return 'Disabled project commands intercepted input.';
                    if (!inbox()) return 'Disabling Inbox did not release its shortcut.';
                    const control = {metaKey: false, ctrlKey: true};
                    const release = () => document.dispatchEvent(
                        new KeyboardEvent('keyup', {key: 'Control', code: 'ControlLeft', cancelable: true})
                    );
                    const picker = (shiftKey) => press('n', 'KeyN', {altKey: true, shiftKey});
                    const releaseOption = () => document.dispatchEvent(
                        new KeyboardEvent('keyup', {key: 'Alt', metaKey: true, cancelable: true})
                    );
                    const refreshCommands = server => window.terminalAvailableShortcuts({
                        inbox:false, projects:false, issue:false, server
                    });
                    if (picker(true) || picker(true) || refreshCommands(true) || releaseOption() || !releaseOption() ||
                        picker(false) || press('Escape', 'Escape', {}) || !releaseOption())
                        return 'Terminal branch or workspace picker handoff failed.';
                    if (press('Tab', 'Tab', control) || press('Tab', 'Tab', {...control, shiftKey: true}) ||
                        press('End', 'End', control) || refreshCommands(false) || release() || !release() ||
                        press('Tab', 'Tab', control) || press('Escape', 'Escape', control) || !release())
                        return 'Terminal task switch lost a movement, cancellation or Control release.';
                    if (press('d', 'KeyD', {}) || press('d', 'KeyD', {repeat: true}) ||
                        press('D', 'KeyD', {shiftKey: true}) || press('2', 'Digit2', {}) ||
                        press('[', 'BracketLeft', {}) || press(']', 'BracketRight', {}))
                        return 'Task navigation reached the shell.';
                    const releaseCommand = () => document.dispatchEvent(
                        new KeyboardEvent('keyup', {key: 'Meta', code: 'MetaLeft', cancelable: true})
                    );
                    if (press('.', 'Period', {}) || press('.', 'Period', {repeat: true}) ||
                        press('ArrowUp', 'ArrowUp', {}) || refreshCommands(true) || releaseCommand() || !releaseCommand() ||
                        press('.', 'Period', {}) || press('Escape', 'Escape', {}) || !releaseCommand() ||
                        press('>', 'Period', {shiftKey: true}) || !releaseCommand())
                        return 'Terminal access picker lost a step, cancellation or Command release.';
                    if (press('/', 'Slash', {}) || press('/', 'Slash', {repeat: true}))
                        return 'Choose Model reached the docked shell.';
                    if (press('u', 'KeyU', {}) || press('u', 'KeyU', {repeat: true}))
                        return 'Usage shortcut reached the docked shell.';
                    if (press('l', 'KeyL', {}) || press('l', 'KeyL', {repeat: true}))
                        return 'Focus Composer reached the docked shell.';
                    if (press('w', 'KeyW', {}) || press('w', 'KeyW', {repeat: true}))
                        return 'Close Docked Terminal reached the shell.';
                    const escape = () => press('Escape', 'Escape', {metaKey: false});
                    window.terminalConfigureEscape(true, false, 0, true, true);
                    if (escape() || escape()) return 'Escape reached an idle split beside a running program.';
                    window.terminalConfigureEscape(true, true, 0, true, true);
                    window.terminalSelectAll();
                    if (window.getSelection().isCollapsed) return 'Missing busy split selection.';
                    window.webkit.messageHandlers.terminal.postMessage({type:'inputCheck', active:true});
                    window.pressGrid('Escape', 'Escape');
                    if (!window.getSelection().isCollapsed) return 'Shell Escape left stale output selected.';
                    window.terminalSelectAll();
                    window.pressGrid('Escape', 'Escape');
                    if (window.getSelection().isCollapsed) return 'Dock dismissal cleared the output selection.';
                    window.getSelection().removeAllRanges();
                    window.webkit.messageHandlers.terminal.postMessage({type:'inputCheck', active:false});
                    window.terminalConfigureEscape(true, true, Date.now() + 3000, true, true);
                    if (escape()) return 'An Escape confirmed in another pane reached the program.';
                    window.terminalConfigureEscape(false, true, 0, false);
                    if (press('C', 'KeyC', { shiftKey: true }) ||
                        press('∂', 'KeyD', { altKey: true }) ||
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
    // Keep long overflow checks running while the test view is offscreen.
    if #available(macOS 14, *) { config.preferences.inactiveSchedulingPolicy = .none }
    // An offscreen WKWebView suspends animation frames. Let WTerm flush its grid.
    config.userContentController.addUserScript(WKUserScript(source: """
        window.addEventListener('error', event => {
            window.webkit.messageHandlers.terminal.postMessage({
                type: 'error', message: event.message || 'Unexpected terminal script error.'
            });
        });
        window.failDecode = \(failDecode);
        window.requestAnimationFrame = callback => setTimeout(() => callback(performance.now()), 16);
        window.cancelAnimationFrame = clearTimeout;
        """, injectionTime: .atDocumentStart, forMainFrameOnly: true))
    let smoke = TerminalSmoke()
    config.userContentController.add(smoke, name: "terminal")
    let view = WKWebView(frame: NSRect(x: 0, y: 0, width: failDecode ? 3000 : 800, height: 480), configuration: config)
    view.navigationDelegate = smoke
    view.loadHTMLString(html, baseURL: nil)
    let deadline = Date().addingTimeInterval(20)
    while !smoke.finished && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.025))
    }
    if !smoke.finished || smoke.failure != nil {
        let mode = failDecode ? "wide" : "standard"
        let reason = smoke.failure ?? "Timed out"
        FileHandle.standardError.write(Data("\(reason) (\(mode) terminal, \(smoke.stage))\n".utf8))
        exit(1)
    }
    guard smoke.mouse == ["\u{1b}[<35;1;1M", "\u{1b}[<35;1;3M", "\u{1b}[<0;1;1M",
                          "\u{1b}[<32;1;2M", "\u{1b}[<0;1;2m"] else {
        FileHandle.standardError.write(Data("Unexpected terminal mouse reports: \(smoke.mouse)\n".utf8))
        exit(1)
    }
    let letters = (1...26).map { String(UnicodeScalar($0)!) }
    let expectedInput = letters + letters + [
        "\u{1b}", "\u{1c}", "\u{1d}", "\u{7f}", "\u{1b}",
        "\u{1b}b", "\u{1b}\u{7f}", "\u{1b}\r", "\u{1b}\t", "\u{1b}\u{1b}",
        "\u{1b}[Z",
        "\u{1b}\u{7f}", "\u{1b}\r", "\u{1b}\t", "\u{1b}\u{1b}",
        "\u{1b}\u{7f}", "\u{1b}\r", "\u{1b}[Z", "\u{1b}\u{1b}",
        "\u{1b}[", "\u{1b}\u{1c}", "\u{3}", "\u{1b}[1;5D", "\u{1b}[15;6~", "\r", "\0", "\u{7}",
        "\0", "\u{1e}", "\u{1f}", "\u{7f}", "\u{7f}", "\r", "\u{1b}",
        "\u{1b}OP", "\u{1b}OQ", "\u{1b}OR", "\u{1b}OS", "\u{1b}[15~", "\u{1b}[24~",
        "\u{1b}[2~", "\u{1b}[3~", "\u{1b}[5~", "\u{1b}[6~",
        "\u{1b}[A", "\u{1b}OA", "\u{1b}[H", "東京", "\u{3}", "\r", "\u{1b}",
    ]
    guard smoke.pastes == ["plain\ntext", "α\nβ\u{1b}[201~"] else {
        FileHandle.standardError.write(Data("Expected two raw clipboard events separate from terminal keys.\n".utf8))
        exit(1)
    }
    guard smoke.input == expectedInput, smoke.findRequests == 1 else {
        let mismatch = Array(zip(smoke.input, expectedInput)).firstIndex { $0.0 != $0.1 }
        FileHandle.standardError.write(Data("Terminal input mismatch at \(mismatch ?? smoke.input.count) of \(expectedInput.count) events. Find requests \(smoke.findRequests).\n".utf8))
        exit(1)
    }
    guard smoke.fontActions == ["increase", "increase", "decrease", "reset"] else {
        FileHandle.standardError.write(Data("Unexpected terminal font actions.\n".utf8))
        exit(1)
    }
    guard smoke.commandModes == [false, true, false] else {
        FileHandle.standardError.write(Data("Unexpected terminal command mode changes: \(smoke.commandModes)\n".utf8))
        exit(1)
    }
    guard smoke.serverTabs == [true, false] else {
        FileHandle.standardError.write(Data("Unexpected localhost shortcut routing.\n".utf8))
        exit(1)
    }
    guard smoke.commandRequests == 1, smoke.shortcuts == ["viewRestored", "toggleProjects", "viewIssue", "inbox", "newTask", "newTaskIn", "newProject", "inbox", "toggleProjects", "viewIssue", "viewRestored", "branch-cycle", "branch-cycle", "branch-release", "workspace-cycle", "workspace-cancel", "switch-forward", "switch-backward", "switch-last", "switch-confirm", "switch-forward", "switch-cancel", "latest-unseen", "park", "sidebar.2", "back", "next", "access-cycle", "access-up", "access-release", "access-cycle", "access-cancel", "environment-open", "modelPicker", "usage", "focusComposer", "close-docked", "copy-directory", "split", "maximize"] else {
        FileHandle.standardError.write(Data("Unexpected terminal shortcut dispatch.\n".utf8))
        exit(1)
    }
}

try MainActor.assumeIsolated {
    NSApplication.shared.setActivationPolicy(.prohibited)
    let html = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
    checkTerminal(html, failDecode: false)
    checkTerminal(html, failDecode: true)
    print("WebKit terminal passed live appearance changes, keyboard input, IME commit and cancellation, mouse tracking, link modifiers, wide history rollover, paste, selection, command context, restore, shortcuts and search with and without a worker.")
}
