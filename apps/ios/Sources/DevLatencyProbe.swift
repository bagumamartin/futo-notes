#if DEBUG
    import UIKit
    import WebKit

    // ═══════════════════════════════════════════════════════════════════════
    //  P5 feel-evaluation probes (plan docs/plan/ios-textkit2-editor-poc.md §7
    //  P5). DEBUG-only by construction: this entire file is compiled out of
    //  release builds, and every call site in EditorTextKitView /
    //  FutoNotesApp is `#if DEBUG`-gated.
    //
    //  What it measures (all numbers are indicative on the simulator; the
    //  device A/B is the authoritative pass):
    //
    //  • Native keystroke→frame latency: a sample opens at
    //    NSTextStorageDelegate didProcessEditing (user edits only), segment
    //    timers accumulate along the editing loop (line-index maintenance,
    //    O(doc) storage.string snapshot, FFI replaceRange, divergence hash,
    //    onChange, damaged applyStyles, overlay rebuild), and the sample
    //    closes at the NEXT CADisplayLink callback after flushPendingDamage
    //    ran — i.e. "the frame that shows the styled keystroke" (modulo the
    //    final GPU present, ≤1 frame, which no in-process probe can see).
    //  • Scroll hitches: while the text view scrolls (drag + deceleration),
    //    CADisplayLink callback deltas >25ms count as hitches — the same
    //    threshold as the web probe. A fixed user-visible threshold avoids
    //    treating legitimate ProMotion 120→60Hz throttling as dropped frames.
    //  • setContent cost (the 10k-line cold-open suspect) and the coalesced
    //    whole-document overlay reposition pass, each recorded separately.
    //
    //  The WEBVIEW comparison probe is JS injected into the editor page (see
    //  `ProbeHub.webProbeJS`): keydown → requestAnimationFrame delta inside
    //  the page. Methodological caveat, stated in the verdict doc: the two
    //  probes bracket DIFFERENT pipelines (the native one starts after UIKit
    //  key handling, the web one inside the page after WKWebView process
    //  hops), so cross-editor numbers are comparable only as orders of
    //  magnitude.
    //
    //  Everything is driven from the CLI via Darwin notifications
    //  (`xcrun simctl spawn <sim> notifyutil -p <name>`):
    //    futo.probe.dump        → write Documents/probe-native.json (+ print)
    //                             and, if the web probe is installed,
    //                             Documents/probe-web.json
    //    futo.probe.reset       → clear both probes' samples
    //    futo.probe.web.install → inject the JS probe into the editor page
    //                             (also writes Documents/probe-script.txt,
    //                             the canonical 200-keystroke script)
    //    futo.probe.web.type    → replay the 200-keystroke script inside the
    //                             page via execCommand('insertText') — the
    //                             fallback driver for the webview leg (HID
    //                             typing does not reach CodeMirror in the
    //                             simulator; see verdict doc)
    // ═══════════════════════════════════════════════════════════════════════

    @MainActor
    final class EditorLatencyProbe: NSObject {
        static let shared = EditorLatencyProbe()
        static let scrollHitchThresholdSeconds = 0.025

        static func isScrollHitch(deltaSeconds: CFTimeInterval) -> Bool {
            deltaSeconds > scrollHitchThresholdSeconds
        }

        struct Sample: Codable {
            /// didProcessEditing entry → next CADisplayLink callback (ms).
            var totalMs: Double = 0
            /// applyEditToLineIndex (incremental line-start table).
            var lineIndexMs: Double = 0
            /// O(doc) storage.string snapshot + NSString bridge.
            var snapshotMs: Double = 0
            /// engine.replaceRange FFI hop (mirror sync + damage compute).
            var ffiMs: Double = 0
            /// Divergence assertion (engine.textHash + hashText FFI).
            var hashMs: Double = 0
            /// onChange fan-out (engine.text() O(doc) copy + shell handler).
            var onChangeMs: Double = 0
            /// Damaged-line applyStyles inside flushPendingDamage.
            var stylesMs: Double = 0
            /// Damaged-line overlay rebuild inside flushPendingDamage.
            var overlaysMs: Double = 0
        }

        private(set) var samples: [Sample] = []
        /// Sample being assembled during the current keystroke's runloop turn.
        private var current: Sample?
        private var currentT0: CFTimeInterval = 0
        /// Flushed keystrokes waiting for the next display tick.
        private var awaitingFrame: [(t0: CFTimeInterval, sample: Sample)] = []
        private var lastPrintedCount = 0

        /// Coalesced whole-document overlay reposition passes (ms each) —
        /// these run a turn AFTER the keystroke frame, so they are tracked
        /// separately rather than folded into a sample.
        private(set) var repositionMs: [Double] = []
        /// Full setContent passes (engine rebuild + full style pass +
        /// rebuildAllOverlays) — the cold-open cost, ms each.
        private(set) var setContentMs: [Double] = []

        // ── Scroll hitch counting ──
        private var scrolling = false
        private var lastTick: CFTimeInterval = 0
        private(set) var scrollFrames = 0
        private(set) var scrollHitches = 0
        private(set) var scrollWorstMs: Double = 0
        private(set) var scrollSeconds: Double = 0

        private var link: CADisplayLink?

        // ── Keystroke lifecycle (called from EditorTextKitView, DEBUG-gated) ──

        /// Open a sample. Called at didProcessEditing entry for USER edits.
        func beginKeystroke() {
            current = Sample()
            currentT0 = CACurrentMediaTime()
        }

        func addSegment(_ keyPath: WritableKeyPath<Sample, Double>, ms: Double) {
            current?[keyPath: keyPath] += ms
        }

        /// Close the styling phase of the in-flight sample and wait for the
        /// next display tick. No-op when no keystroke is in flight (e.g. a
        /// caret-move flush). Safe to call redundantly.
        func keystrokeFlushed() {
            guard let sample = current else { return }
            current = nil
            awaitingFrame.append((currentT0, sample))
            if samples.count + awaitingFrame.count <= 10_000 { resumeLink() }
        }

        func recordReposition(ms: Double) { repositionMs.append(ms) }
        func recordSetContent(ms: Double) {
            setContentMs.append(ms)
            print("[probe] setContent full pass: \(String(format: "%.1f", ms)) ms")
        }

        // ── Scroll lifecycle (UIScrollViewDelegate hooks, DEBUG-gated) ──

        func scrollBegan() {
            guard !scrolling else { return }
            scrolling = true
            lastTick = 0
            resumeLink()
        }

        func scrollEnded() {
            guard scrolling else { return }
            scrolling = false
            print(
                "[probe] scroll: \(scrollFrames) frames, \(scrollHitches) hitches "
                    + "(worst \(String(format: "%.1f", scrollWorstMs)) ms) over "
                    + "\(String(format: "%.2f", scrollSeconds)) s cumulative")
        }

        // ── Display link ──

        private func resumeLink() {
            if link == nil {
                let l = CADisplayLink(target: self, selector: #selector(tick(_:)))
                l.add(to: .main, forMode: .common)
                link = l
            }
            link?.isPaused = false
        }

        @objc private func tick(_ link: CADisplayLink) {
            let now = CACurrentMediaTime()
            if !awaitingFrame.isEmpty {
                for entry in awaitingFrame {
                    var sample = entry.sample
                    sample.totalMs = (now - entry.t0) * 1000
                    samples.append(sample)
                }
                awaitingFrame.removeAll()
                if samples.count >= lastPrintedCount + 50 {
                    lastPrintedCount = samples.count
                    printStats()
                }
            }
            if scrolling {
                if lastTick > 0 {
                    let delta = now - lastTick
                    scrollFrames += 1
                    scrollSeconds += delta
                    let deltaMs = delta * 1000
                    if Self.isScrollHitch(deltaSeconds: delta) {
                        scrollHitches += 1
                        scrollWorstMs = max(scrollWorstMs, deltaMs)
                    }
                }
                lastTick = now
            }
            // Keep the link RUNNING while a measurement session is active
            // (samples recorded since the last reset): pausing between
            // paced keystrokes costs up to a full extra frame on resume,
            // which would inflate every sparse-typing sample by ~16 ms.
            if awaitingFrame.isEmpty && !scrolling && samples.isEmpty {
                link.isPaused = true
            }
        }

        // ── Stats / dump ──

        func reset() {
            link?.isPaused = true
            samples = []
            awaitingFrame = []
            current = nil
            lastPrintedCount = 0
            repositionMs = []
            setContentMs = []
            scrollFrames = 0
            scrollHitches = 0
            scrollWorstMs = 0
            scrollSeconds = 0
            print("[probe] reset")
        }

        private static func percentile(_ sorted: [Double], _ p: Double) -> Double {
            guard !sorted.isEmpty else { return 0 }
            let index = min(sorted.count - 1, Int(Double(sorted.count) * p))
            return sorted[index]
        }

        private func stats(_ values: [Double]) -> [String: Double] {
            let sorted = values.sorted()
            return [
                "n": Double(values.count),
                "p50": Self.percentile(sorted, 0.5),
                "p95": Self.percentile(sorted, 0.95),
                "max": sorted.last ?? 0,
            ]
        }

        func statsDictionary() -> [String: Any] {
            var segments: [String: [String: Double]] = [:]
            let keys: [(String, WritableKeyPath<Sample, Double>)] = [
                ("lineIndex", \.lineIndexMs), ("snapshot", \.snapshotMs),
                ("ffi", \.ffiMs), ("hash", \.hashMs), ("onChange", \.onChangeMs),
                ("styles", \.stylesMs), ("overlays", \.overlaysMs),
            ]
            for (name, keyPath) in keys {
                segments[name] = stats(samples.map { $0[keyPath: keyPath] })
            }
            return [
                "keystrokes": stats(samples.map(\.totalMs)),
                "segmentsMs": segments,
                "overlayRepositionMs": stats(repositionMs),
                "setContentMs": setContentMs,
                "scroll": [
                    "frames": scrollFrames, "hitches": scrollHitches,
                    "worstMs": scrollWorstMs, "seconds": scrollSeconds,
                ],
                "rawTotalsMs": samples.map { ($0.totalMs * 100).rounded() / 100 },
            ]
        }

        func printStats() {
            let totals = stats(samples.map(\.totalMs))
            print(
                "[probe] native keystroke→frame over \(samples.count) samples: "
                    + String(
                        format: "p50 %.1f ms, p95 %.1f ms, max %.1f ms",
                        totals["p50"] ?? 0, totals["p95"] ?? 0, totals["max"] ?? 0))
        }

        func dumpToFile() {
            printStats()
            let dict = statsDictionary()
            guard
                JSONSerialization.isValidJSONObject(dict),
                let data = try? JSONSerialization.data(
                    withJSONObject: dict, options: [.prettyPrinted, .sortedKeys])
            else {
                print("[probe] dump failed: stats not serializable")
                return
            }
            let url = ProbeHub.documentsURL.appendingPathComponent("probe-native.json")
            try? data.write(to: url)
            print("[probe] wrote \(url.path)")
        }
    }

    // ═══════════════════════════════════════════════════════════════════════
    //  ProbeHub — Darwin-notification control surface + the webview JS probe.
    // ═══════════════════════════════════════════════════════════════════════

    @MainActor
    enum ProbeHub {
        static var documentsURL: URL {
            FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        }

        /// The canonical 200-keystroke script (4 lines: 49+1, 49+1, 49+1, 50).
        /// The native leg is driven externally (idb HID) from the copy written
        /// to Documents/probe-script.txt; the webview fallback replays the
        /// SAME constant via execCommand — one definition, two drivers.
        static let typeScript =
            "the quick brown fox jumps over the lazy dog 12345\n"
            + "typing latency probe with **bold** and *ital* txt\n"
            + "numbers 0987654321 and some plain words to finish\n"
            + "a final line of text keeps going until two hundred"

        static func install() {
            let center = CFNotificationCenterGetDarwinNotifyCenter()
            func observe(
                _ name: String,
                _ callback:
                    @escaping @convention(c) (
                        CFNotificationCenter?, UnsafeMutableRawPointer?, CFNotificationName?,
                        UnsafeRawPointer?, CFDictionary?
                    ) -> Void
            ) {
                CFNotificationCenterAddObserver(
                    center, nil, callback, name as CFString, nil, .deliverImmediately)
            }
            observe("futo.probe.dump") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.dump() }
            }
            observe("futo.probe.reset") { _, _, _, _, _ in
                Task { @MainActor in
                    EditorLatencyProbe.shared.reset()
                    EditorHost.shared.webView.evaluateJavaScript(
                        "window.__futoLatency && (window.__futoLatency.samples = []); 0",
                        completionHandler: nil)
                }
            }
            observe("futo.probe.web.install") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.installWebProbe() }
            }
            observe("futo.probe.web.type") { _, _, _, _, _ in
                Task { @MainActor in ProbeHub.runWebTypeScript() }
            }
            observe("futo.probe.web.scroll") { _, _, _, _, _ in
                Task { @MainActor in
                    EditorHost.shared.webView.evaluateJavaScript(
                        "window.__futoScrollWatch ? window.__futoScrollWatch(15) : 'not-installed'"
                    ) { result, _ in
                        print("[probe] web scroll watch: \(result ?? "nil")")
                    }
                }
            }
            installNativeDrivers()
            installParityDrivers()
            print("[probe] hub installed (futo.probe.dump/reset/web.install/web.type)")
        }

        static func dump() {
            EditorLatencyProbe.shared.dumpToFile()
            EditorHost.shared.webView.evaluateJavaScript(
                "window.__futoStats ? window.__futoStats() : 'not-installed'"
            ) { result, error in
                if let json = result as? String, json != "not-installed" {
                    let url = documentsURL.appendingPathComponent("probe-web.json")
                    try? Data(json.utf8).write(to: url)
                    print("[probe] web: \(json)")
                    print("[probe] wrote \(url.path)")
                } else {
                    print("[probe] web probe not installed (\(String(describing: error)))")
                }
            }
        }

        static func installWebProbe() {
            try? Data(typeScript.utf8).write(
                to: documentsURL.appendingPathComponent("probe-script.txt"))
            EditorHost.shared.webView.evaluateJavaScript(webProbeJS) { result, error in
                print(
                    "[probe] web install: \(result ?? "nil") \(error.map(String.init(describing:)) ?? "")"
                )
            }
        }

        static func runWebTypeScript() {
            let literal =
                String(
                    data: (try? JSONSerialization.data(withJSONObject: [typeScript])) ?? Data(),
                    encoding: .utf8
                )?.dropFirst().dropLast() ?? "\"\""
            EditorHost.shared.webView.evaluateJavaScript(
                "window.__futoType ? window.__futoType(\(literal), 90) : 'not-installed'"
            ) { result, error in
                print(
                    "[probe] web type: \(result ?? "nil") \(error.map(String.init(describing:)) ?? "")"
                )
            }
        }

        /// Injected page probe. keydown→rAF sampling for real key events plus
        /// a paced execCommand typer (the fallback driver) and an rAF-delta
        /// scroll watcher. All state under window.__futoLatency.
        static let webProbeJS = """
            (function () {
              if (window.__futoLatency) return 'already';
              const L = { samples: [], typing: false, scroll: null };
              window.__futoLatency = L;
              document.addEventListener('keydown', function () {
                if (L.typing) return;
                const t0 = performance.now();
                requestAnimationFrame(function () {
                  L.samples.push(performance.now() - t0);
                });
              }, true);
              window.__futoStats = function () {
                const s = L.samples.slice().sort(function (a, b) { return a - b; });
                const q = function (p) {
                  return s.length ? s[Math.min(s.length - 1, Math.floor(p * s.length))] : 0;
                };
                return JSON.stringify({
                  keystrokes: { n: s.length, p50: q(0.5), p95: q(0.95), max: s[s.length - 1] || 0 },
                  scroll: L.scroll,
                  contentLen: window.FutoEditor ? window.FutoEditor.getContent().length : -1,
                  rawTotalsMs: L.samples.map(function (v) { return Math.round(v * 100) / 100; }),
                });
              };
              window.__futoType = function (script, intervalMs) {
                L.typing = true;
                let i = 0;
                const cm = document.querySelector('.cm-content');
                if (cm) cm.focus();
                const step = function () {
                  if (i >= script.length) { L.typing = false; return; }
                  const ch = script[i++];
                  const t0 = performance.now();
                  document.execCommand('insertText', false, ch);
                  requestAnimationFrame(function () {
                    L.samples.push(performance.now() - t0);
                  });
                  setTimeout(step, intervalMs);
                };
                step();
                return script.length;
              };
              window.__futoScrollWatch = function (seconds) {
                const rec = { frames: 0, hitches: 0, worstMs: 0, done: false };
                L.scroll = rec;
                let last = performance.now();
                const end = last + seconds * 1000;
                const tick = function (ts) {
                  const d = ts - last;
                  last = ts;
                  rec.frames++;
                  if (d > 25) { rec.hitches++; rec.worstMs = Math.max(rec.worstMs, d); }
                  if (ts < end) requestAnimationFrame(tick); else rec.done = true;
                };
                requestAnimationFrame(tick);
                return 'watching ' + seconds + 's';
              };
              return 'installed';
            })()
            """
    }
#endif
