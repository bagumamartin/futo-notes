#if DEBUG
    import SwiftUI
    import UIKit

    extension ProbeHub {
        static var parityHarnessEnabled: Bool {
            CommandLine.arguments.contains("-futo.parityHarness")
        }

        static var parityUsesNative: Bool {
            CommandLine.arguments.contains("-futo.parityNative")
        }

        static var parityFixtureURL: URL {
            documentsURL.appendingPathComponent("parity-fixture.md")
        }

        static var parityStateURL: URL {
            documentsURL.appendingPathComponent("parity-state.json")
        }

        static func installParityDrivers() {
            let center = CFNotificationCenterGetDarwinNotifyCenter()
            CFNotificationCenterAddObserver(
                center, nil,
                { _, _, _, _, _ in Task { @MainActor in ProbeHub.dumpParityState() } },
                "futo.parity.dump" as CFString, nil, .deliverImmediately)
        }

        static func dumpParityState() {
            if let core = EditorHost.shared.nativeCore {
                writeParityState(core.parityDebugState())
                return
            }
            let webView = EditorHost.shared.webView
            let origin = webView.convert(webView.bounds, to: nil).origin
            let script = """
                (() => {
                  const content = window.FutoEditor?.getContent?.() || '';
                  const c = document.querySelector('.cm-content');
                  const tile = c && (c.cmTile || c.cmView);
                  const view = tile && tile.view;
                  const rects = selector => [...document.querySelectorAll(selector)].map(el => {
                    const r = el.getBoundingClientRect();
                    return {glyph:(el.textContent||'').trim(),left:r.left,right:r.right,top:r.top,bottom:r.bottom};
                  });
                  return JSON.stringify({
                    kind:'cm6', contentLength:content.length,
                    checkedPresent:content.includes('- [x] toggle me'),
                    selection:view ? {anchor:view.state.selection.main.anchor,head:view.state.selection.main.head} : null,
                    focused:!!(view && view.hasFocus), keyboardVisible:!!(view && view.hasFocus),
                    bullets:rects('.cm-md-bullet').filter(x => ['•','◦','▪'].includes(x.glyph)),
                    checkboxes:rects('.cm-md-task-checkbox-wrapper'),
                  });
                })()
                """
            webView.evaluateJavaScript(script) { result, error in
                guard error == nil, let raw = result as? String,
                    let data = raw.data(using: .utf8),
                    var state = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
                else {
                    writeParityState([
                        "error": error.map(String.init(describing:)) ?? "invalid CM6 state"
                    ])
                    return
                }
                for key in ["bullets", "checkboxes"] {
                    guard var rects = state[key] as? [[String: Any]] else { continue }
                    for index in rects.indices {
                        for xKey in ["left", "right"] {
                            if let value = rects[index][xKey] as? Double {
                                rects[index][xKey] = value + origin.x
                            }
                        }
                        for yKey in ["top", "bottom"] {
                            if let value = rects[index][yKey] as? Double {
                                rects[index][yKey] = value + origin.y
                            }
                        }
                    }
                    state[key] = rects
                }
                writeParityState(state)
            }
        }

        private static func writeParityState(_ state: [String: Any]) {
            guard JSONSerialization.isValidJSONObject(state),
                let data = try? JSONSerialization.data(
                    withJSONObject: state, options: [.prettyPrinted, .sortedKeys])
            else { return }
            try? data.write(to: parityStateURL, options: .atomic)
        }
    }

    /// Debug-only, full-screen fixture host. It uses the production
    /// EditorTextKitView/EditorWebView wrappers and persists every change back to
    /// its isolated fixture so the external runner can assert autosave.
    struct ParityHarnessView: View {
        @State private var content: String =
            (try? String(contentsOf: ProbeHub.parityFixtureURL, encoding: .utf8)) ?? ""

        var body: some View {
            Group {
                if ProbeHub.parityUsesNative {
                    EditorTextKitView(
                        content: content, theme: "light", autoFocus: false,
                        onChange: persist)
                } else {
                    EditorWebView(
                        content: content, theme: "light", autoFocus: false,
                        onChange: persist)
                }
            }
            .background(Theme.background)
        }

        private func persist(_ markdown: String) {
            content = markdown
            try? Data(markdown.utf8).write(to: ProbeHub.parityFixtureURL, options: .atomic)
        }
    }
#endif
