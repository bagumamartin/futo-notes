#if DEBUG
    import SwiftUI
    import UIKit

    // ═══════════════════════════════════════════════════════════════════════
    //  ProbeHarness — DEBUG-only native-editor driver for the ship-gate 1 10k
    //  re-measure (docs/plan/editor-decision.md §6, widgets ON).
    //
    //  Why this exists: the native latency/scroll legs are normally driven by
    //  external HID (`idb ui text` / `idb ui swipe`), exactly as the webview
    //  leg has a documented non-HID fallback (execCommand — DevLatencyProbe
    //  header) for when HID input can't be delivered. In a remote-SSH sim
    //  environment with no idb and no keystroke-injection entitlement, this is
    //  the native equivalent: boot straight into a full-screen TextKit editor
    //  on the stress note and drive it through the REAL editing/scroll code
    //  paths via Darwin notifications. The measurement points are unchanged —
    //  typing is bracketed at didProcessEditing→frame (which excludes UIKit
    //  key delivery either way), scroll cadence is the same CADisplayLink
    //  counter. Enable with `defaults write com.futo.notes.dev
    //  futo.probeHarness -bool YES` and relaunch.
    // ═══════════════════════════════════════════════════════════════════════

    extension ProbeHub {
        /// Gated on a launch argument read straight from `CommandLine` — no
        /// UserDefaults/cfprefsd round-trip (which does not reliably reach a
        /// sandboxed sim app's container defaults). Launch with
        /// `-futo.probeHarness`; add `-futo.probeHarnessTables` to load the
        /// tables/images variant instead of the P5 baseline note.
        static var harnessEnabled: Bool {
            CommandLine.arguments.contains("-futo.probeHarness")
        }

        /// The mounted harness core. Strong-held for the session (nothing else
        /// retains it — the text view's delegate refs are weak), so the Darwin
        /// hooks below can reach the on-screen editor.
        static var activeNativeCore: TextKitEditorCore?
        private static var scrollDriver: ProbeScrollDriver?

        /// Load the stress note from the vault (written out-of-band by the
        /// probe-note generator). `-futo.probeHarnessTables` selects the
        /// tables/images variant; otherwise the P5 baseline note.
        static func stressNoteMarkdown() -> String {
            let name =
                CommandLine.arguments.contains("-futo.probeHarnessTables")
                ? "P5 stress 10k tables.md" : "P5 stress 10k.md"
            let url = NotesStore.resolveNotesRoot().appendingPathComponent(name)
            return (try? String(contentsOf: url, encoding: .utf8))
                ?? "# probe harness\n\n\(name) not found in the vault."
        }

        /// Register the native/AX driver hooks. Called from install().
        static func installNativeDrivers() {
            let center = CFNotificationCenterGetDarwinNotifyCenter()
            func observe(
                _ name: String,
                _ cb:
                    @escaping @convention(c) (
                        CFNotificationCenter?, UnsafeMutableRawPointer?, CFNotificationName?,
                        UnsafeRawPointer?, CFDictionary?
                    ) -> Void
            ) {
                CFNotificationCenterAddObserver(
                    center, nil, cb, name as CFString, nil, .deliverImmediately)
            }
            observe("futo.probe.native.type") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.runNativeTypeScript() }
            }
            observe("futo.probe.native.scroll") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.runNativeScroll(seconds: 10) }
            }
            observe("futo.probe.ax.dump") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.dumpAccessibilityTree() }
            }
            print("[probe] native drivers installed (native.type/native.scroll/ax.dump)")
        }

        /// Replay the canonical 200-keystroke script through the REAL storage
        /// path near the top of the note (mirrors the P5 native leg's typing
        /// position). Paced so each keystroke gets its own display frame. Each
        /// insert fires didProcessEditing as a user edit → the probe samples
        /// it exactly as an HID keystroke would.
        static func runNativeTypeScript() {
            guard let core = activeNativeCore else {
                print("[probe] native.type: no active core (harness not mounted?)")
                return
            }
            let chars = Array(typeScript)
            core.textView.becomeFirstResponder()
            // Caret near the top, past the first heading (block 1–2, per P5).
            let start = min(48, core.storage.length)
            core.textView.selectedRange = NSRange(location: start, length: 0)
            print("[probe] native.type: replaying \(chars.count) keys")
            typeStep(core: core, chars: chars, index: 0, intervalMs: 90)
        }

        private static func typeStep(
            core: TextKitEditorCore, chars: [Character], index: Int, intervalMs: Int
        ) {
            guard index < chars.count else {
                print("[probe] native.type: done (\(chars.count) keys)")
                return
            }
            let caret = core.textView.selectedRange.location
            core.storage.replaceCharacters(
                in: NSRange(location: caret, length: 0), with: String(chars[index]))
            core.textView.selectedRange = NSRange(location: caret + 1, length: 0)
            // Same-turn styling flush, exactly as textViewDidChange would do for
            // a real UITextView edit (direct storage mutations get no didChange).
            core.flushPendingDamage()
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(intervalMs)) {
                typeStep(core: core, chars: chars, index: index + 1, intervalMs: intervalMs)
            }
        }

        /// Drive a sustained programmatic fling for `seconds`, counting frame
        /// cadence through the same EditorLatencyProbe scroll counter the touch
        /// delegates feed. Programmatic contentOffset changes fire
        /// scrollViewDidScroll every frame, so the real viewport layout +
        /// overlay materialization run — the work the gate cares about.
        static func runNativeScroll(seconds: Double) {
            guard let core = activeNativeCore else {
                print("[probe] native.scroll: no active core")
                return
            }
            core.textView.resignFirstResponder()
            scrollDriver = ProbeScrollDriver(core: core, seconds: seconds)
            scrollDriver?.start()
        }

        /// Blurred reading tree size on the current note — the anti-flood check
        /// (P5 verdict: thousands of orphan nodes at 10k). Writes
        /// Documents/probe-ax.json + prints the count.
        static func dumpAccessibilityTree() {
            guard let core = activeNativeCore else {
                print("[probe] ax.dump: no active core")
                return
            }
            core.textView.resignFirstResponder()
            core.forceLayout()  // rebuilds the viewport-bounded semantic tree
            let elements =
                (core.textView.accessibilityElements as? [UIAccessibilityElement]) ?? []
            let labels = elements.prefix(10).compactMap { $0.accessibilityLabel }
            let dict: [String: Any] = [
                "elementCount": elements.count,
                "isAccessibilityElement": core.textView.isAccessibilityElement,
                "firstLabels": labels,
            ]
            print("[probe] ax.dump: \(elements.count) elements; first=\(labels)")
            if let data = try? JSONSerialization.data(
                withJSONObject: dict, options: [.prettyPrinted, .sortedKeys])
            {
                let url = ProbeHub.documentsURL.appendingPathComponent("probe-ax.json")
                try? data.write(to: url)
                print("[probe] wrote \(url.path)")
            }
        }
    }

    /// Per-frame contentOffset advance for the scroll probe. A CADisplayLink is
    /// used (not UIView.animate) so the advance stays locked to the display and
    /// the fling continues past the document tail (clamped by UIScrollView).
    @MainActor
    final class ProbeScrollDriver: NSObject {
        private weak var core: TextKitEditorCore?
        private let deadline: CFTimeInterval
        private var link: CADisplayLink?
        private let pxPerFrame: CGFloat = 120  // ~7200 px/s at 60 Hz — a firm fling

        init(core: TextKitEditorCore, seconds: Double) {
            self.core = core
            self.deadline = CACurrentMediaTime() + seconds
        }

        func start() {
            EditorLatencyProbe.shared.scrollBegan()
            let l = CADisplayLink(target: self, selector: #selector(step(_:)))
            l.add(to: .main, forMode: .common)
            link = l
        }

        @objc private func step(_ link: CADisplayLink) {
            guard let core, CACurrentMediaTime() < deadline else {
                stop()
                return
            }
            let tv = core.textView
            let maxY = max(0, tv.contentSize.height - tv.bounds.height)
            var y = tv.contentOffset.y + pxPerFrame
            if y >= maxY { y = 0 }  // wrap to keep the fling going for the full run
            tv.contentOffset = CGPoint(x: 0, y: y)
        }

        private func stop() {
            link?.invalidate()
            link = nil
            EditorLatencyProbe.shared.scrollEnded()
        }
    }

    /// Full-screen native editor on the stress note. Registers its core so the
    /// Darwin hooks can drive it.
    struct ProbeHarnessView: UIViewRepresentable {
        func makeUIView(context: Context) -> UITextView {
            let core = TextKitEditorCore()
            core.setTheme("light")
            core.setContent(ProbeHub.stressNoteMarkdown())
            ProbeHub.activeNativeCore = core
            print("[probe] harness mounted native editor on the stress note")
            return core.textView
        }

        func updateUIView(_ uiView: UITextView, context: Context) {}
    }
#endif
