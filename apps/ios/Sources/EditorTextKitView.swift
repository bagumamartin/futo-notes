import SwiftUI
import UIKit

// ═══════════════════════════════════════════════════════════════════════════
//  EditorTextKitView — native TextKit 2 markdown editor (POC, plan
//  docs/plan/ios-textkit2-editor-poc.md §3 D1/D5, milestones P2–P3).
//
//  P3 scope: EDITABLE. The platform text view owns text + input (keyboard,
//  IME composition, autocorrect, selection handles); the shared Rust engine
//  (`EditorEngine`, futo-notes-ffi) is a reconciled MIRROR and the semantic
//  authority — it decides every decoration: styled spans, line styles,
//  widget substitutions, and concealed marker ranges. Swift applies exactly
//  what the engine computes as NSAttributedString attributes — no markdown
//  semantics live here (that is the "thin layer" claim the POC exists to
//  test).
//
//  The editing loop (plan D1):
//    keystroke/IME/paste → NSTextStorage mutates
//      → textStorage(_:didProcessEditing:…)   [exact delta — no diffing]
//          → incremental line-start table + line-keyed cache maintenance
//          → engine.replaceRange(…)           [mirror sync — ALWAYS, even
//                                              during IME composition]
//          → divergence assertion (FNV hash, plan D1) → resync on mismatch
//          → damage queued; restyle deferred out of the processEditing
//            window (and past the whole composition — IME guard, plan §8)
//          → onChange
//      → textViewDidChange → flushPendingDamage (no-op while marked text is
//        active; the first didChange after commit drains the queued union)
//    selection change → engine.setSelection → reveal damage → restyle
//    blur → engine.blur() → re-conceal damage → restyle
//  Full-document restyles are banned outside initial load / divergence
//  resync (plan D4) — every pass is damage-scoped.
//
//  Concealment (plan D5.1, the approach being de-risked): concealed ranges
//  KEEP their characters in the text storage and get a near-zero font +
//  clear color, so source == display and caret math needs no display map.
//  Known sharp edge handled below: every paragraph pins minimumLineHeight to
//  the line's dominant font so an all-marker line (a blurred "# " heading
//  marker) cannot collapse to the 0.01pt concealment font's height.
//
//  CRITICAL (plan D5): never touch `textView.layoutManager` or any other
//  TextKit 1 API — one access silently downgrades the view to TextKit 1
//  compatibility mode. Storage access goes through
//  `textLayoutManager.textContentManager` and a debug assertion checks the
//  TextKit 2 stack stays alive after setup and after every style pass.
// ═══════════════════════════════════════════════════════════════════════════

// ── Harness ground-truth attributes ──
// Stamped on every styled run so the layer-2 conformance harness (and the
// dev URL scheme) can read back what Swift actually applied.
extension NSAttributedString.Key {
    /// `[String]` of semantic style-kind names (see `styleKindName`).
    static let futoStyleKinds = NSAttributedString.Key("futo.styleKinds")
    /// `Bool` (NSNumber) — the run is a concealed marker range.
    static let futoConcealed = NSAttributedString.Key("futo.concealed")
    /// `String` widget kind name at this source range (see `widgetKindName`).
    static let futoWidget = NSAttributedString.Key("futo.widget")
    /// `String` raw wikilink target (the engine span's `data-wikilink` attr),
    /// stamped on RESOLVED wikilink text so the tap hit-test can navigate
    /// (P4). Broken wikilinks are never stamped — they must not navigate.
    static let futoWikilinkTarget = NSAttributedString.Key("futo.wikilinkTarget")
}

// ── Semantic naming (shared by the style pass, the dump, and the harness) ──

func styleKindName(_ kind: StyleKind) -> String {
    switch kind {
    case .headingText(let level): return "HeadingText(\(level))"
    case .headingMarker(let level): return "HeadingMarker(\(level))"
    case .emphasis: return "Emphasis"
    case .emphasisMarker: return "EmphasisMarker"
    case .strong: return "Strong"
    case .strongMarker: return "StrongMarker"
    case .strikethrough: return "Strikethrough"
    case .strikethroughMarker: return "StrikethroughMarker"
    case .inlineCode: return "InlineCode"
    case .codeMarker: return "CodeMarker"
    case .wikilink(let broken): return broken ? "Wikilink(broken)" : "Wikilink"
    case .link: return "Link"
    case .autolink: return "Autolink"
    case .inlineMarker: return "InlineMarker"
    case .tag: return "Tag"
    case .quoteMarker(let level): return "QuoteMarker(\(level))"
    case .ulItem: return "UlItem"
    case .olItem: return "OlItem"
    case .taskContent: return "TaskContent"
    }
}

func widgetKindName(_ kind: WidgetKind) -> String {
    switch kind {
    case .codeLangLabel: return "CodeLangLabel"
    case .bullet: return "Bullet"
    case .number: return "Number"
    case .checkbox: return "Checkbox"
    case .image: return "Image"
    case .hr: return "Hr"
    case .table: return "Table"
    case .wikilinkDisplay: return "WikilinkDisplay"
    }
}

/// Display text a widget substitutes for its source range — the exact mirror
/// of the engine's `WidgetKind::display_text` (crates/futo-notes-editor
/// src/decor/mod.rs), so visible-text composition matches the fixtures.
func widgetDisplayText(_ kind: WidgetKind) -> String {
    switch kind {
    case .codeLangLabel(let label): return label
    case .bullet(let depth): return ["\u{2022}", "\u{25E6}", "\u{25AA}"][Int(depth) % 3]
    // Trailing space matters: the widget replaces the whole "N. " marker run.
    case .number(let n): return "\(n). "
    case .checkbox, .image, .hr: return ""
    case .table(let table):
        var rows = [table.headers.joined(separator: " ")]
        rows.append(contentsOf: table.rows.map { $0.joined(separator: " ") })
        return rows.joined(separator: " ")
    case .wikilinkDisplay(let display, _, _): return display
    }
}

/// Compose the visible text of one line from its raw source, concealed
/// ranges, and widget substitutions — the Swift mirror of the engine's
/// `compose_display` (display/map.rs). All ranges are line-local UTF-16.
func composeVisibleText(
    source: String, concealed: [Utf16Span], widgets: [WidgetAt]
) -> String {
    struct Replaced {
        let start: Int
        let end: Int
        let text: String
    }
    var replaced =
        concealed.map { Replaced(start: Int($0.start), end: Int($0.end), text: "") }
        + widgets.map {
            Replaced(start: Int($0.start), end: Int($0.end), text: widgetDisplayText($0.kind))
        }
    if replaced.isEmpty { return source }
    replaced.sort { $0.start < $1.start }
    let ns = source as NSString
    var out = ""
    var pos = 0
    for r in replaced {
        let start = min(max(r.start, pos), ns.length)
        let end = min(max(r.end, start), ns.length)
        if start > pos { out += ns.substring(with: NSRange(location: pos, length: start - pos)) }
        out += r.text
        pos = end
    }
    if pos < ns.length { out += ns.substring(from: pos) }
    return out
}

// ── semanticDump() output shape ──
// One entry per document line. All ranges line-local UTF-16 code units into
// the line's RAW source text. This is the layer-2 harness ground truth and
// the payload the dev URL scheme (futonotes-dev://dump-editor-state) will
// serialize — keep it flat and Codable.

struct SemanticRange: Equatable, Codable {
    var start: Int
    var end: Int
}

struct StyledRun: Equatable, Codable {
    var start: Int
    var end: Int
    /// Semantic kind names (`styleKindName`), in engine emission order.
    var kinds: [String]
}

struct WidgetMark: Equatable, Codable {
    var start: Int
    var end: Int
    var kind: String
    var displayText: String
}

struct LineSemantics: Equatable, Codable {
    /// Line text after concealment + widget substitution (engine
    /// `compose_display` parity). Table-region lines show raw source — the
    /// POC renders tables as monospace decorated source (plan §5).
    var visibleText: String
    /// Styled runs read back from the storage's `.futoStyleKinds` stamps,
    /// sorted by start; adjacent runs with equal kinds merged.
    var styledRuns: [StyledRun]
    /// Concealed ranges read back from `.futoConcealed`, adjacent merged.
    var concealed: [SemanticRange]
    /// Widget substitutions applied to this line, sorted by start.
    var widgets: [WidgetMark]
}

/// One engine-derived VoiceOver node. The editor uses these while blurred so
/// reading follows rendered semantics instead of UITextView's raw Markdown
/// storage. Activating ordinary text enters native UITextView editing;
/// activating a checkbox executes the engine's canonical toggle command.
private final class EditorAccessibilityElement: UIAccessibilityElement {
    var onActivate: (() -> Bool)?

    override func accessibilityActivate() -> Bool {
        onActivate?() ?? super.accessibilityActivate()
    }
}

private enum TableOverlayRowKind {
    case header
    case separator
    case body
}

private struct TableOverlayRow {
    let table: TableData
    let cells: [String]
    let kind: TableOverlayRowKind
}

// ── Fonts & colors ──

private enum EditorFont {
    static let bodySize: CGFloat = 17

    static func body() -> UIFont { .systemFont(ofSize: bodySize) }

    static func heading(_ level: Int) -> UIFont {
        let sizes: [CGFloat] = [28, 24, 21, 19, 17, 16]
        let size = sizes[min(max(level, 1), 6) - 1]
        return .boldSystemFont(ofSize: size)
    }

    static func mono() -> UIFont {
        .monospacedSystemFont(ofSize: bodySize - 2, weight: .regular)
    }

    /// Concealment font (plan D5.1): near-zero advance width. Paired with a
    /// clear foreground; line height is protected by minimumLineHeight.
    static func concealed() -> UIFont { .systemFont(ofSize: 0.01) }

    static func applying(traits: UIFontDescriptor.SymbolicTraits, to font: UIFont) -> UIFont {
        guard !traits.isEmpty else { return font }
        let merged = font.fontDescriptor.symbolicTraits.union(traits)
        guard let desc = font.fontDescriptor.withSymbolicTraits(merged) else { return font }
        return UIFont(descriptor: desc, size: font.pointSize)
    }
}

private enum EditorSpacing {
    static let bodyLine: CGFloat = 2
    static let bodyAfter: CGFloat = 5
    static let headingBefore: CGFloat = 14
    static let headingAfter: CGFloat = 8
    static let listLine: CGFloat = 1
    static let listAfter: CGFloat = 2
    static let quoteAfter: CGFloat = 5
    static let codeLine: CGFloat = 0
    static let codeAfter: CGFloat = 0
    static let ruleBefore: CGFloat = 10
    static let ruleAfter: CGFloat = 12
}

/// Editor palette: dynamic colors matching the app Theme (Theme.swift). The
/// `theme` prop is honored via `overrideUserInterfaceStyle` on the text view,
/// which makes these resolve for the requested appearance.
private enum EditorPalette {
    /// Brand orange (Theme.primary): links, resolved wikilinks, tags.
    static let accent = UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1.0, green: 0x7A / 255.0, blue: 0x33 / 255.0, alpha: 1)
            : UIColor(red: 0xF2 / 255.0, green: 0x6B / 255.0, blue: 0x1F / 255.0, alpha: 1)
    }
    static let text = UIColor.label
    /// Revealed syntax markers (`#`, `**`, "[[") render dimmed.
    static let marker = UIColor.tertiaryLabel
    /// Broken wikilinks are visually distinct from resolved ones.
    static let brokenWikilink = UIColor.secondaryLabel
    static let tagBackground = accent.withAlphaComponent(0.15)
    static let inlineCodeBackground = UIColor.secondarySystemFill
    static let codeBlockBackground = UIColor.secondarySystemBackground
    static let quoteText = UIColor.secondaryLabel
    static let hrLine = UIColor.separator
}

// ═══════════════════════════════════════════════════════════════════════════
//  TextKitEditorCore — the engine→TextKit adapter, reachable from tests.
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
final class TextKitEditorCore: NSObject {
    let textView: UITextView

    private(set) var engine: EditorEngine?
    private(set) var currentContent = ""
    /// UTF-16 offsets of every document line start in `currentContent`
    /// (engine line convention: split on "\n"; trailing newline yields a
    /// final empty line). Maintained INCREMENTALLY per edit in P3 — see
    /// `applyEditToLineIndex`.
    private var lineStartOffsets: [Int] = [0]
    private var sourceText: NSString = ""
    /// Widgets applied per line (kind payloads drive overlay glyphs and the
    /// dump's display-text composition; zero-length widget ranges can't be
    /// stamped as storage attributes, so this table is authoritative).
    private var widgetsByLine: [Int: [WidgetAt]] = [:]
    /// Lines rendered as raw monospace source because they belong to a table
    /// region (plan §5: no table layout in the POC adapter).
    private var tableLines: Set<Int> = []
    /// Per-line visual plans derived from the ONE TableData payload emitted
    /// on TableFirst. Continuation lines never parse pipes in Swift.
    private var tableRowsByLine: [Int: TableOverlayRow] = [:]
    /// Widget overlay views keyed by document line. Only visible/prefetched
    /// lines get overlay subviews; off-screen lines keep semantic widget data
    /// in `widgetsByLine` and are materialized when the viewport reaches them.
    private var overlaysByLine: [Int: [UIView]] = [:]
    private var materializedOverlayLineRange: Range<Int>?
    private var overlayRepositionScheduled = false
    /// Extra lines to materialize above/below the TextKit viewport. This keeps
    /// fast flicks from briefly exposing clear-painted widget markers while
    /// still bounding overlay work on giant notes.
    private static let overlayViewportPaddingLines = 80
    private static let overlayFallbackVisibleLines = 180
    private static let tableRowHeight: CGFloat = 34
    private static let tableSeparatorHeight: CGFloat = 8

    // ── P3 editing-loop state ──

    /// True while OUR code replaces the storage text (setContent / resync):
    /// the storage-delegate mirror path and the selection echo must not
    /// re-enter (the engine is being rebuilt around that mutation).
    private var isProgrammaticMutation = false
    /// True while an ENGINE-initiated selection (applyMove) is mirrored back
    /// into the text view: the delegate echo would call `setSelection`,
    /// which resets the engine's sticky-goal column and breaks consecutive
    /// vertical moves.
    private var suppressSelectionEcho = false
    /// Damage queued for restyling. Deferred out of the NSTextStorage
    /// processEditing window, and — IME guard (plan §8) — past the whole
    /// marked-text composition session: restyling under marked text
    /// cancels/mangles the composition. Line indices are post-edit at queue
    /// time; later composition edits can shift them, but each such edit
    /// queues its own damage and the commit's selection change re-queues the
    /// reveal neighborhood, so the flushed union covers the composition area
    /// (restyling any line is idempotent and per-line correct).
    private var pendingDamage: [Range<Int>] = []
    private var flushScheduled = false
    /// Test hook: called INSTEAD of `assertionFailure` when the mirror hash
    /// diverges (the resync still runs). Production leaves it nil.
    var onDivergence: ((String) -> Void)?
    /// Harness observability for the IME guard: whether damage is queued
    /// (i.e. restyle was deferred rather than applied).
    var hasQueuedDamage: Bool { !pendingDamage.isEmpty }
    var overlayLinesForTesting: Set<Int> { Set(overlaysByLine.keys) }
    var tableRowsForTesting: Set<Int> { Set(tableRowsByLine.keys) }

    /// Image decoding seam. Production loads validated vault-relative files;
    /// the harness injects an in-memory bitmap so tests never touch disk.
    var imageLoader: (String) -> UIImage? = { src in
        guard !src.isEmpty, (src as NSString).lastPathComponent == src,
            VaultImages.mimeType(for: src) != nil
        else { return nil }
        return UIImage(
            contentsOfFile: NotesStore.resolveNotesRoot().appendingPathComponent(src).path)
    }
    private var imageCache: [String: UIImage] = [:]

    /// Fired after every MIRRORED USER edit with the engine's full text
    /// (never for programmatic setContent/resync — the guard lives in the
    /// storage delegate, so the shell's data-loss checks are belt only).
    var onChange: ((String) -> Void)?
    /// P4: resolved-wikilink tap — receives the RESOLVED note id.
    var onOpenNote: ((String) -> Void)?

    // ── P4 command/toolbar state ──

    /// Reactive inputs for the shared toolbar (EditorActionSink). The image
    /// items are hidden: image insertion is OUT of the POC scope (plan §4 —
    /// the EditorImages plumbing stays webview-only).
    let toolbarState = EditorToolbarState(showsImageItems: false)
    /// Whether the ENGINE currently holds focus/reveal state (any
    /// handleSelectionChanged since the last blur/reload). applyPlan echoes
    /// its post-plan selection into the engine only while focused, so a
    /// keyboard-down checkbox tap can never focus the engine and leave a
    /// permanent reveal behind.
    private var engineFocused = false
    /// Last note-id universe pushed (dedupe + re-apply on engine rebuild).
    private var currentNoteIds: [String]?

    override init() {
        // TextKit 2 explicitly (plan D5): the designated TextKit 2 UITextView
        // initializer. NEVER read `textView.layoutManager` — that one access
        // silently downgrades the whole view to TextKit 1.
        textView = UITextView(usingTextLayoutManager: true)
        textView.isEditable = true  // P3: the editing loop is live
        textView.isSelectable = true
        textView.smartQuotesType = .no  // plan D5 input traps: smart quotes
        textView.smartDashesType = .no  // and dashes corrupt markdown syntax
        textView.backgroundColor = .clear
        textView.textContainerInset = UIEdgeInsets(top: 12, left: 8, bottom: 12, right: 8)
        textView.adjustsFontForContentSizeCategory = false
        super.init()
        textView.delegate = self
        storage.delegate = self
        // P4: the shared toolbar (EditorActionSink seam) docks as the text
        // view's inputAccessoryView — a DIRECT assignment. (The WKWebView
        // host needed a runtime-subclass swizzle for the same thing;
        // UITextView exposes the property.)
        textView.inputAccessoryView = makeToolbarAccessory()
        // P4: wikilink taps. Recognizes alongside the text view's own
        // gestures (delegate conformance below) so caret placement is
        // untouched; the handler only navigates when the tap lands on
        // concealed, RESOLVED wikilink text.
        let tap = UITapGestureRecognizer(
            target: self, action: #selector(handleEditorTap(_:)))
        tap.delegate = self
        textView.addGestureRecognizer(tap)
        assert(
            textView.textLayoutManager != nil,
            "TextKit 2 downgraded to TextKit 1 — some code touched a TextKit 1 API (plan D5)")
    }

    /// The TextKit 2 text storage, reached through the content manager (never
    /// via any TextKit 1 accessor). Internal so the layer-2 editing harness
    /// can drive the REAL storage path (replaceCharacters) directly.
    var storage: NSTextStorage {
        guard
            let contentStorage = textView.textLayoutManager?.textContentManager
                as? NSTextContentStorage,
            let storage = contentStorage.textStorage
        else {
            preconditionFailure("TextKit 2 content storage missing")
        }
        return storage
    }

    func setTheme(_ theme: String) {
        textView.overrideUserInterfaceStyle = theme == "dark" ? .dark : .light
    }

    /// Load `markdown`: rebuild the engine mirror (blurred — no selection),
    /// set the raw source into the storage, and run a full style pass. The
    /// full-document pass is the initial-load exception to the damage rule.
    /// Also the external-adopt path (live sync) — it replaces the text
    /// wholesale, so it cancels any active IME composition (acceptable: the
    /// webview editor's setContent does the same).
    func setContent(_ markdown: String) {
        #if DEBUG
            // P5 probe: the full-document style pass is the cold-open suspect.
            let probeStart = CACurrentMediaTime()
            defer {
                EditorLatencyProbe.shared.recordSetContent(
                    ms: (CACurrentMediaTime() - probeStart) * 1000)
            }
        #endif
        currentContent = markdown
        sourceText = markdown as NSString
        lineStartOffsets = Self.lineStarts(of: sourceText)
        widgetsByLine = [:]
        tableLines = []
        tableRowsByLine = [:]
        imageCache = [:]
        materializedOverlayLineRange = nil
        pendingDamage = []
        let engine = EditorEngine(markdown: markdown)
        self.engine = engine
        engineFocused = false
        // Fresh engine starts with no note universe — re-inject the current
        // one so wikilinks resolve broken-vs-live (full damage is fine: the
        // full initial style pass below covers it).
        if let ids = currentNoteIds { _ = engine.setNoteIds(ids: ids) }
        isProgrammaticMutation = true
        storage.setAttributedString(NSAttributedString(string: markdown))
        isProgrammaticMutation = false
        applyStyles(lines: 0..<Int(engine.lineCount()))
        rebuildVisibleOverlays(resetExisting: true)
        refreshAccessibilityElements()
        // If the user was editing when an external adopt landed, restore the
        // engine's focus/reveal at the (clamped) platform caret.
        if textView.isFirstResponder { handleSelectionChanged() }
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during style pass")
    }

    // ══════════════════════════════════════════════════════════════════════
    //  P3 — the editing loop (plan D1)
    // ══════════════════════════════════════════════════════════════════════

    /// True while an IME composition session is active (plan §8): the mirror
    /// still tracks every edit, but attribute application is deferred.
    private var isComposing: Bool { textView.markedTextRange != nil }

    /// Mirror one platform edit into the engine. `oldRange` addresses the
    /// PRE-edit document (UTF-16); `replacement` is the new text now sitting
    /// at `oldRange.location`. Called from the storage delegate with the
    /// exact delta — including coalesced begin/endEditing batches, whose
    /// unioned editedRange + net delta still describe one valid replacement
    /// (everything outside the union is untouched by definition).
    private func mirrorUserEdit(oldRange: NSRange, replacement: String) {
        guard let engine else { return }
        #if DEBUG
            // P5 probe segment laps (nested func so the release path has
            // zero probe code — the sample was opened in didProcessEditing).
            var probeMark = CACurrentMediaTime()
            func probeLap(_ keyPath: WritableKeyPath<EditorLatencyProbe.Sample, Double>) {
                let now = CACurrentMediaTime()
                EditorLatencyProbe.shared.addSegment(keyPath, ms: (now - probeMark) * 1000)
                probeMark = now
            }
        #endif
        // 1. Line-start table + line-keyed caches, incrementally (pre-edit).
        applyEditToLineIndex(oldRange: oldRange, replacement: replacement as NSString)
        #if DEBUG
            probeLap(\.lineIndexMs)
        #endif
        // 2. Post-edit snapshot. PERF: O(doc) string copy per keystroke (the
        //    onChange contract and the divergence hash need the full text
        //    anyway); measured as acceptable for the POC — revisit with the
        //    P5 latency probe if it shows up.
        let snapshot = storage.string
        currentContent = snapshot
        sourceText = snapshot as NSString
        #if DEBUG
            probeLap(\.snapshotMs)
        #endif
        // 3. Mirror sync — ALWAYS, including during IME composition (only
        //    the attribute application is deferred, never the mirror).
        let damage = engine.replaceRange(
            start: UInt64(oldRange.location),
            end: UInt64(oldRange.location + oldRange.length),
            replacement: replacement)
        #if DEBUG
            probeLap(\.ffiMs)
        #endif
        // 4. Divergence assertion (plan D1): any hit is a P0 bug.
        verifyMirror(
            snapshot: snapshot,
            context:
                "replaceRange(\(oldRange.location)..<\(oldRange.location + oldRange.length), "
                + "\(replacement.utf16.count) utf16)")
        #if DEBUG
            probeLap(\.hashMs)
        #endif
        // 5. Restyle: deferred out of the processEditing window; queued past
        //    the whole composition while marked text is active (IME guard).
        queueDamage(damage)
        scheduleFlush()
        // 6. Change notification (the engine text — hash-verified equal to
        //    the storage; after a divergence resync the engine was rebuilt
        //    FROM the storage, so it is equal by construction).
        #if DEBUG
            probeMark = CACurrentMediaTime()
        #endif
        onChange?(self.engine?.text() ?? snapshot)
        #if DEBUG
            probeLap(\.onChangeMs)
        #endif
    }

    /// Debug divergence assertion (plan D1/§8 risk table): compare the
    /// platform text hash against the engine mirror hash after every edit.
    /// Mismatch = assert (debug) / silent repair (release) + full resync.
    private func verifyMirror(snapshot: String, context: String) {
        guard let engine else { return }
        guard engine.textHash() != hashText(text: snapshot) else { return }
        let message = "TextKit↔engine mirror diverged after \(context) — resyncing"
        if let onDivergence {
            onDivergence(message)
        } else {
            assertionFailure(message)
        }
        resyncMirror()
    }

    /// Last-resort full rebuild (divergence recovery): the platform storage
    /// is the source of truth; the engine mirror and every line-keyed cache
    /// are rebuilt from it. setContent-style, but the storage TEXT is not
    /// touched (an active IME composition survives) — the full restyle is
    /// queued as damage, so it also defers past composition.
    private func resyncMirror() {
        let snapshot = storage.string
        currentContent = snapshot
        sourceText = snapshot as NSString
        lineStartOffsets = Self.lineStarts(of: sourceText)
        widgetsByLine = [:]
        tableLines = []
        tableRowsByLine = [:]
        materializedOverlayLineRange = nil
        pendingDamage = []
        let fresh = EditorEngine(markdown: snapshot)
        engine = fresh
        if let ids = currentNoteIds { _ = fresh.setNoteIds(ids: ids) }
        engineFocused = textView.isFirstResponder
        if textView.isFirstResponder {
            let sel = textView.selectedRange
            _ = fresh.setSelection(
                anchor: UInt64(sel.location), head: UInt64(sel.location + sel.length))
        }
        queueDamage(DamagedLines(ranges: [LineRange(start: 0, end: fresh.lineCount())]))
        scheduleFlush()
    }

    /// The selection→reveal loop (plan D1): map the platform selection into
    /// the engine, restyle the reveal damage. Safe to call redundantly —
    /// re-setting the same selection yields the same (idempotent) restyle.
    func handleSelectionChanged() {
        guard let engine else { return }
        let sel = textView.selectedRange
        let damage = engine.setSelection(
            anchor: UInt64(sel.location), head: UInt64(sel.location + sel.length))
        engineFocused = true
        queueDamage(damage)
        flushPendingDamage()  // no-ops while composing (IME reveal churn guard)
        // P4: cursorContext → toolbar state (Indent/Outdent visibility on
        // list lines — same feed the webview host gets over the bridge).
        // Guarded assignment: @Published would notify on every caret move.
        let onListLine = engine.cursorContext().onListLine
        if toolbarState.onListLine != onListLine {
            toolbarState.onListLine = onListLine
        }
    }

    /// Replay one engine motion (fixture semantics: sticky-goal visual rows
    /// over the engine's MonoLayout wrap — plan §7 P3 harness) and mirror
    /// the resulting caret into the text view. The echo suppression keeps
    /// the delegate from feeding the mirrored selection back through
    /// `setSelection`, which would reset the engine's goal column.
    func applyMove(_ mv: MoveCommand) {
        guard let engine else { return }
        let damage = engine.applyMove(mv: mv)
        let head = Int(engine.selection().end)
        suppressSelectionEcho = true
        textView.selectedRange = NSRange(location: head, length: 0)
        suppressSelectionEcho = false
        queueDamage(damage)
        flushPendingDamage()
    }

    // ══════════════════════════════════════════════════════════════════════
    //  P4 — commands (plan D1 "commands invert the flow", D2, D6)
    // ══════════════════════════════════════════════════════════════════════

    /// Push the vault's note ids for wikilink resolution (broken-vs-live
    /// styling + tap targets). Deduped; survives engine rebuilds
    /// (setContent/resync re-inject). Full damage is expected — the engine
    /// reports every line (call on note load / vault change, not per edit).
    func setNoteIds(_ ids: [String]) {
        guard ids != currentNoteIds else { return }
        currentNoteIds = ids
        guard let engine else { return }
        queueDamage(engine.setNoteIds(ids: ids))
        flushPendingDamage()
    }

    /// The manifest `.exec` id → engine command mapping. One line per
    /// toolbar id; the semantics live entirely in the engine (commands.rs).
    static func editorCommand(forExecId id: String) -> EditorCommand? {
        switch id {
        case "bold": return .bold
        case "italic": return .italic
        case "strikethrough": return .strikethrough
        case "heading": return .heading
        case "quote": return .quote
        case "bullet-list": return .bulletList
        case "ordered-list": return .orderedList
        case "task-list": return .taskList
        case "indent": return .indent
        case "outdent": return .outdent
        default: return nil
        }
    }

    /// Compute the engine's edit plan for `cmd` and apply it through the
    /// storage (plan D1: the engine computes, the platform applies).
    func applyCommand(_ cmd: EditorCommand) {
        guard let engine else { return }
        applyPlan(engine.command(cmd: cmd))
    }

    /// Checkbox widget tap (the gesture handler calls this with the
    /// overlay's document line): flips the line's first `[ ]`/`[x]`.
    func toggleCheckbox(line: Int) {
        applyCommand(.toggleCheckbox(line: UInt32(line)))
    }

    /// Apply one engine [`EditPlan`]: replacements go through
    /// `storage.replaceCharacters` WITHOUT the programmatic-mutation flag —
    /// the storage-delegate echo is exactly how the mirror syncs (and how
    /// onChange fires), same as any user edit. An inverse plan is registered
    /// with the text view's UndoManager (plan D2: platform-owned undo;
    /// direct storage mutations bypass UIKit's own undo recording, so the
    /// registration is explicit — undo/redo replay through this same path,
    /// keeping the mirror hash-equal by construction).
    private func applyPlan(_ plan: EditPlan) {
        applyEdits(plan.replacements, selection: plan.selection)
    }

    private func applyEdits(_ replacements: [Replacement], selection: Utf16Range) {
        guard !replacements.isEmpty else { return }
        let storage = self.storage
        let text = storage.string as NSString

        // Inverse plan (for undo): pre-edit replacements are ascending and
        // non-overlapping, so each lands at (its start + the length delta of
        // everything before it) post-edit, holding the new text; restoring
        // means putting the captured original back at that range.
        let preSelection = textView.selectedRange
        var inverse: [Replacement] = []
        var shift = 0
        for r in replacements {
            let oldRange = NSRange(
                location: Int(r.start), length: Int(r.end) - Int(r.start))
            let newLength = (r.text as NSString).length
            inverse.append(
                Replacement(
                    start: UInt64(Int(r.start) + shift),
                    end: UInt64(Int(r.start) + shift + newLength),
                    text: text.substring(with: oldRange)))
            shift += newLength - oldRange.length
        }
        textView.undoManager?.registerUndo(withTarget: self) { core in
            core.applyEdits(
                inverse,
                selection: Utf16Range(
                    start: UInt64(preSelection.location),
                    end: UInt64(preSelection.location + preSelection.length)))
        }

        // Back-to-front so earlier (pre-edit) offsets stay valid. Each
        // replaceCharacters echoes through the storage delegate → mirror.
        for r in replacements.reversed() {
            storage.replaceCharacters(
                in: NSRange(location: Int(r.start), length: Int(r.end) - Int(r.start)),
                with: r.text)
        }

        // Let UIKit's post-edit selection correction run NOW (it is applied
        // during layout after direct storage mutations — left pending, it
        // would stomp the plan selection set below on the next layout pass).
        textView.layoutIfNeeded()

        // Post-plan selection. The delegate echo is suppressed; the engine
        // is synced explicitly below only while it holds focus, so a
        // keyboard-down command (checkbox tap) never focuses/reveals.
        suppressSelectionEcho = true
        textView.selectedRange = NSRange(
            location: Int(selection.start),
            length: Int(selection.end) - Int(selection.start))
        suppressSelectionEcho = false
        if textView.isFirstResponder || engineFocused { handleSelectionChanged() }
        flushPendingDamage()
    }

    /// Resolved-wikilink activation: resolve `target` through the engine
    /// (the canonical model rule over the injected note ids) and hand the
    /// note id to the shell. Broken/ambiguous targets do nothing (spec
    /// editor.md — on mobile only a RESOLVED link navigates).
    func openWikilink(target: String) {
        guard let engine, let id = engine.resolveWikilink(target: target) else { return }
        onOpenNote?(id)
    }

    // ── Tap routing (P4) ──
    // The tap intent is captured at touch-BEGIN (gestureRecognizer(_:
    // shouldReceive:)) and executed at tap recognition. Two reasons this is
    // not a plain per-overlay recognizer:
    //  1. Subview recognizers LOSE to an editable UITextView's own text-
    //     interaction gesture cluster (observed live in P4: the overlay
    //     recognizer never fired) — so hit-testing rides the editor-level
    //     recognizer, which recognizes simultaneously.
    //  2. The text interaction's caret move triggers a reveal restyle of
    //     the tapped line (widgets/conceals may vanish) in the SAME touch —
    //     hit-testing at recognition time would race it, so the decision is
    //     made against the PRE-tap state.

    /// Intent captured at touch-begin; executed when the tap recognizes.
    private var pendingTapAction: (() -> Void)?

    @objc private func handleEditorTap(_ recognizer: UITapGestureRecognizer) {
        guard recognizer.state == .ended else { return }
        let action = pendingTapAction
        pendingTapAction = nil
        action?()
    }

    /// Resolve what a tap at `point` (text-view coordinates) activates:
    /// a checkbox/wikilink-display widget overlay, concealed resolved-
    /// wikilink text, or nothing. Internal so the layer-2 harness can
    /// exercise the geometry hit-test.
    func tapAction(at point: CGPoint) -> (() -> Void)? {
        overlayTapAction(at: point) ?? wikilinkTapAction(at: point)
    }

    /// Hit-test the widget overlay views (with a small slop — the glyphs
    /// are ~22pt). `view.tag` indexes into the line's `widgetsByLine` entry
    /// (stamped in `buildOverlays`).
    private func overlayTapAction(at point: CGPoint) -> (() -> Void)? {
        for (line, views) in overlaysByLine {
            guard let widgets = widgetsByLine[line] else { continue }
            for view in views {
                guard view.frame.insetBy(dx: -8, dy: -8).contains(point),
                    view.tag >= 0, view.tag < widgets.count
                else { continue }
                switch widgets[view.tag].kind {
                case .checkbox:
                    return { [weak self] in self?.toggleCheckbox(line: line) }
                case .wikilinkDisplay(_, let target, let broken) where !broken:
                    return { [weak self] in self?.openWikilink(target: target) }
                default:
                    continue
                }
            }
        }
        return nil
    }

    /// Concealed resolved-wikilink text (display == title, so no widget —
    /// just the stamped span). Navigates only when the link is CONCEALED
    /// (its `[[` marker hidden): a revealed link is being edited, so the
    /// tap falls through to normal caret placement.
    private func wikilinkTapAction(at point: CGPoint) -> (() -> Void)? {
        guard let position = textView.closestPosition(to: point) else { return nil }
        let offset = textView.offset(from: textView.beginningOfDocument, to: position)
        let storage = self.storage
        // The closest position may sit just past the tapped glyph — check
        // the character on each side of the caret position.
        for index in [offset, offset - 1] where index >= 0 && index < storage.length {
            var effective = NSRange(location: 0, length: 0)
            guard
                let target = storage.attribute(
                    .futoWikilinkTarget, at: index, effectiveRange: &effective) as? String
            else { continue }
            let markerIndex = effective.location - 1
            let concealed =
                markerIndex >= 0
                && (storage.attribute(.futoConcealed, at: markerIndex, effectiveRange: nil)
                    as? Bool) == true
            guard concealed else { continue }
            return { [weak self] in self?.openWikilink(target: target) }
        }
        return nil
    }

    // ── Damage queue ──

    private func queueDamage(_ damage: DamagedLines) {
        for r in damage.ranges where r.end > r.start {
            pendingDamage.append(Int(r.start)..<Int(r.end))
        }
    }

    /// Coalesced async fallback: user edits flush via textViewDidChange in
    /// the same runloop turn, but direct storage mutations (harness, P4
    /// plan application) have no didChange.
    private func scheduleFlush() {
        guard !flushScheduled else { return }
        flushScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.flushScheduled = false
            self.flushPendingDamage()
        }
    }

    /// Apply every queued damage range: restyle the lines (attributes reset
    /// from scratch per line — stale conceal/reveal metrics cannot survive)
    /// and rebuild those lines' widget overlays. Skipped entirely while an
    /// IME composition is active (plan §8); the queue drains on commit.
    func flushPendingDamage() {
        #if DEBUG
            // P5 probe: the keystroke's styling phase ends here (even on the
            // early returns — a composition-deferred keystroke still closes
            // its sample). No-op when no keystroke sample is in flight.
            defer { EditorLatencyProbe.shared.keystrokeFlushed() }
        #endif
        guard !pendingDamage.isEmpty, !isComposing, let engine else { return }
        let lineCount = Int(engine.lineCount())
        let ranges = mergedRanges(pendingDamage, limit: lineCount)
        pendingDamage = []
        for range in ranges {
            #if DEBUG
                let probeStyles = CACurrentMediaTime()
            #endif
            applyStyles(lines: range)
            #if DEBUG
                let probeOverlays = CACurrentMediaTime()
                EditorLatencyProbe.shared.addSegment(
                    \.stylesMs, ms: (probeOverlays - probeStyles) * 1000)
            #endif
            rebuildOverlays(lines: range)
            #if DEBUG
                EditorLatencyProbe.shared.addSegment(
                    \.overlaysMs, ms: (CACurrentMediaTime() - probeOverlays) * 1000)
            #endif
        }
        scheduleOverlayReposition()
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during style pass")
    }

    /// Sort, clamp, and merge overlapping/adjacent queued ranges.
    private func mergedRanges(_ ranges: [Range<Int>], limit: Int) -> [Range<Int>] {
        var out: [Range<Int>] = []
        for r in ranges.sorted(by: { $0.lowerBound < $1.lowerBound }) {
            let clamped = r.lowerBound..<min(r.upperBound, limit)
            guard clamped.lowerBound < clamped.upperBound else { continue }
            if let last = out.last, clamped.lowerBound <= last.upperBound {
                out[out.count - 1] = last.lowerBound..<max(last.upperBound, clamped.upperBound)
            } else {
                out.append(clamped)
            }
        }
        return out
    }

    // ── Incremental line-start table ──

    /// Document line containing UTF-16 `offset` (last start ≤ offset).
    private func lineIndex(containing offset: Int) -> Int {
        var lo = 0
        var hi = lineStartOffsets.count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if lineStartOffsets[mid] <= offset { lo = mid } else { hi = mid - 1 }
        }
        return lo
    }

    /// Splice one edit into `lineStartOffsets` and remap the line-keyed
    /// caches. PERF: O(log lines + lines-in-edit + tail-shift) integer work —
    /// chosen over a full recompute (O(doc UTF-16 scan) per keystroke, which
    /// is measurable on 10k-line notes).
    private func applyEditToLineIndex(oldRange: NSRange, replacement: NSString) {
        let delta = replacement.length - oldRange.length
        let firstLine = lineIndex(containing: oldRange.location)
        let oldEndLine = lineIndex(containing: oldRange.location + oldRange.length)
        var inserted: [Int] = []
        for i in 0..<replacement.length where replacement.character(at: i) == 0x0A {
            inserted.append(oldRange.location + i + 1)
        }
        for i in (oldEndLine + 1)..<lineStartOffsets.count {
            lineStartOffsets[i] += delta
        }
        lineStartOffsets.replaceSubrange((firstLine + 1)..<(oldEndLine + 1), with: inserted)
        let lineDelta = inserted.count - (oldEndLine - firstLine)
        if lineDelta != 0 || oldEndLine > firstLine {
            remapLineKeyedState(firstLine: firstLine, oldEndLine: oldEndLine, lineDelta: lineDelta)
        }
    }

    /// Shift `widgetsByLine` / `tableLines` / `overlaysByLine` keys across a
    /// line-count change. Keys inside the edited region are dropped — the
    /// engine's structural damage always covers the edited block, so the
    /// damaged restyle repopulates them.
    private func remapLineKeyedState(firstLine: Int, oldEndLine: Int, lineDelta: Int) {
        func remap(_ line: Int) -> Int? {
            if line <= firstLine { return line }
            if line <= oldEndLine { return nil }
            return line + lineDelta
        }
        widgetsByLine = Dictionary(
            uniqueKeysWithValues: widgetsByLine.compactMap { key, value in
                remap(key).map { ($0, value) }
            })
        tableLines = Set(tableLines.compactMap(remap))
        tableRowsByLine = Dictionary(
            uniqueKeysWithValues: tableRowsByLine.compactMap { key, value in
                remap(key).map { ($0, value) }
            })
        var remappedOverlays: [Int: [UIView]] = [:]
        for (key, views) in overlaysByLine {
            if let newKey = remap(key) {
                remappedOverlays[newKey] = views
            } else {
                for view in views { view.removeFromSuperview() }
            }
        }
        overlaysByLine = remappedOverlays
        materializedOverlayLineRange = nil
    }

    // ── Styling ──

    /// Apply the engine's `lineDecor` to the storage for `lines` (half-open
    /// document line range). Idempotent per line: the pass resets the line's
    /// attributes from scratch (INCLUDING the paragraph style), so a
    /// conceal↔reveal swap can never leave stale line heights behind.
    func applyStyles(lines: Range<Int>) {
        guard let engine else { return }
        let lineCount = Int(engine.lineCount())
        let storage = self.storage
        // Our own attribute pass must not feed the mirror (it is filtered by
        // editedMask anyway — attributes-only — but the flag also covers the
        // selection echo UIKit can fire on attribute-driven layout changes).
        let wasProgrammatic = isProgrammaticMutation
        isProgrammaticMutation = true
        defer { isProgrammaticMutation = wasProgrammatic }
        storage.beginEditing()
        for line in lines where line >= 0 && line < lineCount {
            applyLine(line, render: engine.lineDecor(line: UInt32(line)), storage: storage)
        }
        storage.endEditing()
    }

    private func applyLine(_ line: Int, render: LineRender, storage: NSTextStorage) {
        let lineRange = nsRange(ofLine: line)
        let paragraphRange = nsRange(ofLine: line, includingNewline: true)
        widgetsByLine[line] = render.widgets.isEmpty ? nil : render.widgets

        // The engine emits one TableData payload on TableFirst; derive visual
        // continuation rows from that payload. No source/pipe parsing here.
        let tableRow = prepareTableRow(line: line, render: render)
        let isTableLine = tableRow != nil
        if isTableLine { tableLines.insert(line) } else { tableLines.remove(line) }

        // 1. Line-style base attributes.
        var baseFont = EditorFont.body()
        var baseColor = EditorPalette.text
        var lineBackground: UIColor?
        let para = NSMutableParagraphStyle()
        para.lineSpacing = EditorSpacing.bodyLine
        para.paragraphSpacing = EditorSpacing.bodyAfter
        var isHeading = false
        var isCodeBlock = false
        var isList = false
        var isQuote = false
        for style in render.lineStyles {
            switch style {
            case .heading(let level):
                isHeading = true
                baseFont = EditorFont.heading(Int(level))
            case .codeBlock:
                isCodeBlock = true
                baseFont = EditorFont.mono()
                lineBackground = EditorPalette.codeBlockBackground
            case .quote(let depth):
                isQuote = true
                let indent = CGFloat(depth) * 16
                para.firstLineHeadIndent = indent
                para.headIndent = indent
                baseColor = EditorPalette.quoteText
            case .list(let indentLevel):
                isList = true
                let indent = CGFloat(indentLevel) * 20
                para.firstLineHeadIndent = indent
                para.headIndent = indent + 20  // hanging indent for wraps
            }
        }
        let isRuleLine = render.widgets.contains {
            if case .hr = $0.kind { return true }
            return false
        }
        if isHeading {
            para.paragraphSpacingBefore = line == 0 ? 0 : EditorSpacing.headingBefore
            para.paragraphSpacing = EditorSpacing.headingAfter
        }
        if isQuote {
            para.paragraphSpacing = EditorSpacing.quoteAfter
        }
        if isList {
            para.lineSpacing = EditorSpacing.listLine
            para.paragraphSpacing = EditorSpacing.listAfter
        }
        if isCodeBlock {
            para.lineSpacing = EditorSpacing.codeLine
            para.paragraphSpacing = EditorSpacing.codeAfter
        }
        if isRuleLine {
            para.paragraphSpacingBefore = EditorSpacing.ruleBefore
            para.paragraphSpacing = EditorSpacing.ruleAfter
        }
        // D5 sharp edge — line-height stability: pin the paragraph to the
        // dominant font's height so an all-marker line (blurred "# ")
        // concealed to a 0.01pt font cannot collapse.
        para.minimumLineHeight = baseFont.lineHeight
        if let tableRow {
            para.minimumLineHeight =
                tableRow.kind == .separator
                ? Self.tableSeparatorHeight : Self.tableRowHeight
            para.maximumLineHeight = para.minimumLineHeight
            para.lineSpacing = 0
            para.paragraphSpacing = 0
        } else if let imageHeight = imageHeight(for: render) {
            para.minimumLineHeight = max(para.minimumLineHeight, imageHeight)
        }

        var base: [NSAttributedString.Key: Any] = [
            .font: baseFont,
            .foregroundColor: baseColor,
            .paragraphStyle: para,
        ]
        if let lineBackground { base[.backgroundColor] = lineBackground }
        storage.setAttributes(base, range: paragraphRange)

        if tableRow != nil {
            storage.addAttributes(
                [
                    .font: EditorFont.concealed(),
                    .foregroundColor: UIColor.clear,
                    .futoConcealed: true,
                    .futoWidget: "Table",
                ],
                range: lineRange)
            return
        }

        // 2. Styled spans (flattened, atomic — each carries every style
        // covering it, so attributes are computed from scratch per span).
        for span in render.spans {
            guard
                let range = clampedRange(
                    start: Int(span.start), end: Int(span.end), within: lineRange)
            else { continue }
            var attrs: [NSAttributedString.Key: Any] = [:]
            var font = baseFont
            var traits: UIFontDescriptor.SymbolicTraits = []
            for kind in span.styles {
                switch kind {
                case .headingText(let level):
                    font = EditorFont.heading(Int(level))
                case .strong:
                    traits.insert(.traitBold)
                case .emphasis:
                    traits.insert(.traitItalic)
                case .strikethrough:
                    attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
                case .inlineCode:
                    font = EditorFont.mono()
                    attrs[.backgroundColor] = EditorPalette.inlineCodeBackground
                case .wikilink(let broken):
                    attrs[.foregroundColor] =
                        broken ? EditorPalette.brokenWikilink : EditorPalette.accent
                    attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
                case .link, .autolink:
                    attrs[.foregroundColor] = EditorPalette.accent
                    attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
                case .tag:
                    // Pill-ish: accent text over a soft accent background.
                    attrs[.foregroundColor] = EditorPalette.accent
                    attrs[.backgroundColor] = EditorPalette.tagBackground
                case .headingMarker, .emphasisMarker, .strongMarker,
                    .strikethroughMarker, .codeMarker, .inlineMarker, .quoteMarker:
                    // Revealed markers render dimmed (concealment below wins
                    // when the marker is hidden).
                    attrs[.foregroundColor] = EditorPalette.marker
                case .ulItem, .olItem, .taskContent:
                    break  // structural kinds; the line style already indents
                }
            }
            font = EditorFont.applying(traits: traits, to: font)
            attrs[.font] = font
            attrs[.futoStyleKinds] = span.styles.map(styleKindName)
            // P4: RESOLVED wikilinks carry their raw target (the engine
            // span's data-wikilink attr) so the tap hit-test can navigate.
            // Broken ones are never stamped — they must not navigate.
            let isResolvedWikilink = span.styles.contains {
                if case .wikilink(let broken) = $0 { return !broken }
                return false
            }
            if isResolvedWikilink,
                let target = span.attrs.first(where: { $0.key == "data-wikilink" })?.value
            {
                attrs[.futoWikilinkTarget] = target
            }
            storage.addAttributes(attrs, range: range)
        }

        // 3. Widget source ranges: keep the source characters (and their
        // metrics) but paint them clear; the overlay pass draws the widget
        // glyph over the vacated space. Display-only — the storage text
        // stays the raw markdown.
        for widget in render.widgets {
            guard
                let range = clampedRange(
                    start: Int(widget.start), end: Int(widget.end), within: lineRange)
            else { continue }
            guard rendersWidgetOverlays else {
                storage.addAttributes([.futoWidget: widgetKindName(widget.kind)], range: range)
                continue
            }
            storage.addAttributes(
                [
                    .foregroundColor: UIColor.clear,
                    .futoWidget: widgetKindName(widget.kind),
                ], range: range)
        }

        // 4. Concealed marker ranges (plan D5.1): near-zero font + clear.
        for span in render.concealed {
            guard
                let range = clampedRange(
                    start: Int(span.start), end: Int(span.end), within: lineRange)
            else { continue }
            storage.addAttributes(
                [
                    .font: EditorFont.concealed(),
                    .foregroundColor: UIColor.clear,
                    .futoConcealed: true,
                ], range: range)
        }
    }

    private func prepareTableRow(line: Int, render: LineRender) -> TableOverlayRow? {
        switch render.blockRole {
        case .tableFirst:
            guard
                let table = render.widgets.compactMap({ widget -> TableData? in
                    if case .table(let data) = widget.kind { return data }
                    return nil
                }).first
            else {
                tableRowsByLine.removeValue(forKey: line)
                return nil
            }
            let header = TableOverlayRow(table: table, cells: table.headers, kind: .header)
            tableRowsByLine[line] = header
            tableRowsByLine[line + 1] = TableOverlayRow(
                table: table, cells: [], kind: .separator)
            for (index, cells) in table.rows.enumerated() {
                tableRowsByLine[line + 2 + index] = TableOverlayRow(
                    table: table, cells: cells, kind: .body)
            }
            return header
        case .tableCont:
            return tableRowsByLine[line]
        default:
            tableRowsByLine.removeValue(forKey: line)
            return nil
        }
    }

    // ── Widget overlays ──
    // Widget glyphs are lightweight non-interactive subviews placed at the
    // (clear-painted) source range's layout frame. Subviews of the text view
    // live in content coordinates, so they scroll with the text.
    //
    // P5 large-note fix: overlays are viewport materialized. The semantic
    // widget table (`widgetsByLine`) still covers the whole document because
    // dumps/taps need source truth, but UIKit views exist only for the current
    // viewport plus a prefetch band. That removes the 10k-note O(widget lines)
    // per-keystroke reposition pass and keeps the AX tree/memory bounded.

    private func removeOverlayViews(_ views: [UIView]) {
        for view in views { view.removeFromSuperview() }
    }

    private func removeAllOverlayViews() {
        for views in overlaysByLine.values { removeOverlayViews(views) }
        overlaysByLine = [:]
        materializedOverlayLineRange = nil
    }

    private func pruneOverlays(keeping lineRange: Range<Int>) {
        for line in Array(overlaysByLine.keys) where !lineRange.contains(line) {
            if let stale = overlaysByLine.removeValue(forKey: line) {
                removeOverlayViews(stale)
            }
        }
    }

    private func rebuildVisibleOverlays(resetExisting: Bool = false) {
        if resetExisting { removeAllOverlayViews() }
        guard rendersWidgetOverlays else {
            removeAllOverlayViews()
            return
        }
        let visible = activeOverlayLineRange()
        pruneOverlays(keeping: visible)
        // O(viewport), not O(doc): walk only the visible band and materialize
        // the lines that actually carry widgets. Scanning (and sorting) every
        // widget line in a 10k note per reposition was the whole-document cost
        // behind the P5 per-keystroke stall — the band is a few hundred lines.
        for line in visible where widgetsByLine[line] != nil || tableRowsByLine[line] != nil {
            buildOverlays(line: line)
        }
        materializedOverlayLineRange = visible
    }

    private func rebuildOverlays(lines: Range<Int>) {
        guard rendersWidgetOverlays else {
            removeAllOverlayViews()
            return
        }
        let visible = activeOverlayLineRange()
        for line in lines {
            if visible.contains(line) {
                buildOverlays(line: line)
            } else if let stale = overlaysByLine.removeValue(forKey: line) {
                removeOverlayViews(stale)
            }
        }
    }

    /// Coalesced viewport overlay refresh (one per runloop turn). It refreshes
    /// only visible/prefetched widget lines and prunes anything that left the
    /// viewport; off-screen overlays are rebuilt lazily when scrolling reaches
    /// them.
    private func scheduleOverlayReposition(force: Bool = false) {
        guard force || !materializedOverlaysCoverViewport() else { return }
        guard !overlayRepositionScheduled else { return }
        overlayRepositionScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.overlayRepositionScheduled = false
            #if DEBUG
                let probeStart = CACurrentMediaTime()
                defer {
                    EditorLatencyProbe.shared.recordReposition(
                        ms: (CACurrentMediaTime() - probeStart) * 1000)
                }
            #endif
            self.rebuildVisibleOverlays()
            // Keep the blurred reading tree tracking the viewport as VoiceOver
            // scrolls. Only pay for it when a screen reader is actually running
            // — ordinary scrolling (and the perf probe) does no AX work here.
            if UIAccessibility.isVoiceOverRunning {
                self.refreshAccessibilityElements()
            }
        }
    }

    func refreshVisibleOverlaysForTesting() {
        rebuildVisibleOverlays()
    }

    private func activeOverlayLineRange() -> Range<Int> {
        overlayLineRange(padding: Self.overlayViewportPaddingLines)
    }

    /// Overlays are viewport-materialized at ANY note size (ship-gate 1):
    /// only the visible band ± prefetch carries subviews, so there is no
    /// giant-note fallback to raw markers. This just gates on a live engine.
    private var rendersWidgetOverlays: Bool { engine != nil }

    private func materializedOverlaysCoverViewport() -> Bool {
        guard let materialized = materializedOverlayLineRange else { return false }
        let viewport = overlayLineRange(padding: 0)
        guard !viewport.isEmpty else { return true }
        return viewport.lowerBound >= materialized.lowerBound
            && viewport.upperBound <= materialized.upperBound
    }

    private func overlayLineRange(padding: Int) -> Range<Int> {
        guard let engine else { return 0..<0 }
        let lineCount = Int(engine.lineCount())
        guard lineCount > 0 else { return 0..<0 }
        if let range = viewportUtf16Range(), range.length > 0 {
            let start = max(
                0, lineIndex(containing: range.location) - padding)
            let endOffset = min(sourceText.length, range.location + range.length)
            let end = min(
                lineCount,
                lineIndex(containing: endOffset) + 1 + padding)
            return start..<max(start + 1, end)
        }
        return fallbackOverlayLineRange(lineCount: lineCount, padding: padding)
    }

    private func viewportUtf16Range() -> NSRange? {
        guard textView.bounds.width > 0, textView.bounds.height > 0,
            let tlm = textView.textLayoutManager,
            let tcm = tlm.textContentManager as? NSTextContentStorage
        else { return nil }
        let viewport = tlm.textViewportLayoutController
        viewport.layoutViewport()
        guard let textRange = viewport.viewportRange else { return nil }
        let start = tcm.offset(from: tcm.documentRange.location, to: textRange.location)
        let end = tcm.offset(from: tcm.documentRange.location, to: textRange.endLocation)
        guard start >= 0, end >= start else { return nil }
        return NSRange(location: start, length: end - start)
    }

    private func fallbackOverlayLineRange(lineCount: Int, padding: Int) -> Range<Int> {
        let lineHeight = max(EditorFont.body().lineHeight + EditorSpacing.bodyLine, 1)
        let viewportHeight = max(textView.bounds.height, lineHeight)
        let firstVisible = Int(
            max(0, textView.contentOffset.y - textView.textContainerInset.top) / lineHeight)
        let start = max(0, firstVisible - padding)
        let visibleCount = max(
            Self.overlayFallbackVisibleLines,
            Int(ceil(viewportHeight / lineHeight)) + padding * 2)
        return start..<min(lineCount, start + visibleCount)
    }

    /// (Re)create the overlay views of ONE line from `widgetsByLine`.
    private func buildOverlays(line: Int) {
        if let stale = overlaysByLine.removeValue(forKey: line) {
            for view in stale { view.removeFromSuperview() }
        }
        guard let tlm = textView.textLayoutManager,
            let tcm = tlm.textContentManager as? NSTextContentStorage
        else { return }
        let inset = textView.textContainerInset
        let lineRange = nsRange(ofLine: line)
        if let tableRow = tableRowsByLine[line],
            let range = textRange(for: lineRange, in: tcm)
        {
            tlm.ensureLayout(for: range)
            var rect = widgetAnchorRect(docRange: lineRange, textRange: range, tlm: tlm)
            var needsInset = true
            if rect == nil, let previous = overlaysByLine[line - 1]?.first {
                rect = CGRect(
                    x: previous.frame.minX, y: previous.frame.maxY,
                    width: previous.frame.width, height: Self.tableRowHeight)
                needsInset = false
            }
            if rect == nil,
                let position = textView.position(
                    from: textView.beginningOfDocument, offset: lineRange.location)
            {
                rect = textView.caretRect(for: position)
                needsInset = false
            }
            if var rect {
                if needsInset {
                    rect.origin.x += inset.left
                    rect.origin.y += inset.top
                }
                let row = tableOverlayView(for: tableRow, at: rect)
                textView.addSubview(row)
                overlaysByLine[line] = [row]
            }
            return
        }
        guard let widgets = widgetsByLine[line] else { return }
        var views: [UIView] = []
        for (index, widget) in widgets.enumerated() {
            let docRange = NSRange(
                location: lineRange.location + Int(widget.start),
                length: max(0, Int(widget.end) - Int(widget.start)))
            guard let textRange = textRange(for: docRange, in: tcm) else { continue }
            tlm.ensureLayout(for: textRange)
            guard var rect = widgetAnchorRect(docRange: docRange, textRange: textRange, tlm: tlm)
            else { continue }
            rect.origin.x += inset.left
            rect.origin.y += inset.top
            if let view = overlayView(for: widget.kind, at: rect) {
                // NEVER interactive: a subview recognizer loses to the
                // editable text view's own gesture cluster, so taps are
                // hit-tested by the editor-level recognizer instead (P4 —
                // see "Tap routing"). The tag indexes into widgetsByLine.
                view.isUserInteractionEnabled = false
                view.tag = index
                textView.addSubview(view)
                views.append(view)
            }
        }
        if !views.isEmpty { overlaysByLine[line] = views }
    }

    private func widgetAnchorRect(
        docRange: NSRange, textRange: NSTextRange, tlm: NSTextLayoutManager
    ) -> CGRect? {
        var frame: CGRect?
        tlm.enumerateTextSegments(in: textRange, type: .standard, options: []) {
            _, rect, _, _ in
            frame = rect
            return false
        }
        return frame
    }

    private func overlayView(for kind: WidgetKind, at rect: CGRect) -> UIView? {
        switch kind {
        case .bullet, .number, .wikilinkDisplay, .codeLangLabel:
            let label = UILabel()
            label.text = widgetDisplayText(kind)
            switch kind {
            case .codeLangLabel:
                label.font = .preferredFont(forTextStyle: .caption2)
                label.textColor = .secondaryLabel
            case .wikilinkDisplay(_, _, let broken):
                label.font = EditorFont.body()
                label.textColor = broken ? EditorPalette.brokenWikilink : EditorPalette.accent
            default:
                label.font = EditorFont.body()
                label.textColor = EditorPalette.text
            }
            label.sizeToFit()
            label.frame.origin = rect.origin
            label.frame.size.height = max(label.frame.height, rect.height)
            return label
        case .checkbox(let checked):
            let name = checked ? "checkmark.square.fill" : "square"
            let view = UIImageView(
                image: UIImage(
                    systemName: name,
                    withConfiguration: UIImage.SymbolConfiguration(
                        pointSize: EditorFont.bodySize, weight: .regular)))
            view.tintColor = checked ? EditorPalette.accent : EditorPalette.marker
            view.contentMode = .center
            view.frame = CGRect(
                x: rect.minX, y: rect.minY, width: rect.height, height: rect.height)
            return view
        case .hr:
            let container = textView.textContainer
            let width = max(rect.width, container.size.width - 16)
            let view = UIView(
                frame: CGRect(x: rect.minX, y: rect.midY - 0.75, width: width, height: 1.5))
            view.backgroundColor = EditorPalette.hrLine
            return view
        case .image(let alt, let src):
            if let image = imageForWidget(src: src) {
                let view = UIImageView(image: image)
                view.accessibilityIdentifier = "futo-image-widget"
                // The blurred semantic tree owns the accessible representation.
                // Hiding the visual overlay prevents duplicate VoiceOver stops.
                view.accessibilityElementsHidden = true
                view.contentMode = .scaleAspectFit
                view.frame = CGRect(
                    x: rect.minX, y: rect.minY,
                    width: image.size.width, height: image.size.height)
                return view
            }
            let label = UILabel()
            label.text = alt.isEmpty ? " image " : " \(alt) "
            label.font = .preferredFont(forTextStyle: .caption1)
            label.textColor = .secondaryLabel
            label.textAlignment = .center
            label.layer.borderColor = UIColor.separator.cgColor
            label.layer.borderWidth = 1
            label.layer.cornerRadius = 4
            label.sizeToFit()
            label.frame = CGRect(
                x: rect.minX, y: rect.minY,
                width: max(label.frame.width + 8, 60), height: rect.height)
            return label
        case .table:
            return nil  // table rows are materialized from tableRowsByLine
        }
    }

    private func imageHeight(for render: LineRender) -> CGFloat? {
        render.widgets.compactMap { widget -> CGFloat? in
            if case .image(_, let src) = widget.kind {
                return imageForWidget(src: src)?.size.height
            }
            return nil
        }.max()
    }

    private func imageForWidget(src: String) -> UIImage? {
        let availableWidth = max(
            1,
            textView.bounds.width - textView.textContainerInset.left
                - textView.textContainerInset.right - 16)
        let cacheKey = "\(src)@\(Int(availableWidth))"
        if let cached = imageCache[cacheKey] { return cached }
        guard let original = imageLoader(src), original.size.width > 0, original.size.height > 0
        else { return nil }
        let scale = min(1, availableWidth / original.size.width, 280 / original.size.height)
        let size = CGSize(
            width: max(1, original.size.width * scale),
            height: max(1, original.size.height * scale))
        let image: UIImage
        if scale < 1 {
            image = UIGraphicsImageRenderer(size: size).image { _ in
                original.draw(in: CGRect(origin: .zero, size: size))
            }
        } else {
            image = original
        }
        imageCache[cacheKey] = image
        return image
    }

    private func tableOverlayView(for row: TableOverlayRow, at rect: CGRect) -> UIView {
        let width = max(
            1,
            textView.bounds.width - textView.textContainerInset.left
                - textView.textContainerInset.right - 16)
        let height =
            row.kind == .separator ? Self.tableSeparatorHeight : Self.tableRowHeight
        let view = UIView(frame: CGRect(x: rect.minX, y: rect.minY, width: width, height: height))
        view.accessibilityIdentifier = "futo-table-row"
        view.isAccessibilityElement = false
        // Table cells are represented once by the engine-derived semantic tree.
        view.accessibilityElementsHidden = true
        if row.kind == .separator {
            let rule = UIView(frame: CGRect(x: 0, y: height / 2, width: width, height: 1))
            rule.backgroundColor = EditorPalette.hrLine
            view.addSubview(rule)
            return view
        }

        let columns = max(1, row.table.headers.count)
        let columnWidth = width / CGFloat(columns)
        for column in 0..<columns {
            let label = UILabel(
                frame: CGRect(
                    x: CGFloat(column) * columnWidth, y: 0,
                    width: columnWidth, height: height))
            label.text = row.cells.indices.contains(column) ? row.cells[column] : ""
            label.font =
                row.kind == .header
                ? .boldSystemFont(ofSize: EditorFont.bodySize) : EditorFont.body()
            label.textColor = EditorPalette.text
            label.backgroundColor = row.kind == .header ? UIColor.secondarySystemBackground : .clear
            label.layer.borderColor = UIColor.separator.cgColor
            label.layer.borderWidth = 0.5
            label.numberOfLines = 1
            switch row.table.alignments.indices.contains(column)
                ? row.table.alignments[column] : .left
            {
            case .left: label.textAlignment = .left
            case .center: label.textAlignment = .center
            case .right: label.textAlignment = .right
            }
            label.frame = label.frame.insetBy(dx: 8, dy: 0)
            view.addSubview(label)
        }
        return view
    }

    private func textRange(for range: NSRange, in tcm: NSTextContentStorage) -> NSTextRange? {
        guard
            let start = tcm.location(tcm.documentRange.location, offsetBy: range.location),
            let end = tcm.location(start, offsetBy: range.length)
        else { return nil }
        return NSTextRange(location: start, end: end)
    }

    /// Force full layout — used by the off-screen harness before dumping.
    func forceLayout() {
        flushPendingDamage()
        textView.layoutIfNeeded()
        textView.textLayoutManager?.ensureLayout(
            for: textView.textLayoutManager!.documentRange)
        refreshAccessibilityElements()
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during layout")
    }

    // ── Accessibility ──

    /// Blurred reading mode exposes the engine's rendered semantics rather
    /// than UITextView's raw Markdown. When editing starts, UIKit's native
    /// text-input accessibility takes over so character/word rotors, dictation,
    /// and selection remain system-owned.
    private func refreshAccessibilityElements() {
        guard engine != nil, !textView.isFirstResponder else {
            textView.accessibilityElements = nil
            textView.isAccessibilityElement = true
            return
        }

        let storage = self.storage
        // Viewport-bounded, the SAME band as the widget overlays: a semantic
        // node per line across a 10k note floods the AX tree with off-screen
        // orphan elements (the P5 verdict's accessibility kill). The reading
        // tree covers the visible band and is refreshed as VoiceOver scrolls
        // (scheduleOverlayReposition), so navigation still walks the document.
        let visible = activeOverlayLineRange()
        var elements: [UIAccessibilityElement] = []
        for line in visible {
            let semantics = dumpLine(line, storage: storage)
            let imageAlt = imageAltText(onLine: line)
            let label = (imageAlt ?? semantics.visibleText)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !label.isEmpty else { continue }

            let element = EditorAccessibilityElement(accessibilityContainer: textView)
            element.accessibilityLabel = label
            element.accessibilityFrameInContainerSpace = accessibilityFrame(forLine: line)

            if imageAlt != nil {
                element.accessibilityTraits = .image
            } else if let checked = checkboxState(onLine: line) {
                element.accessibilityTraits = .button
                element.accessibilityValue = checked ? "Checked" : "Unchecked"
                element.accessibilityHint = "Double tap to toggle setting."
                element.onActivate = { [weak self] in
                    guard let self else { return false }
                    self.toggleCheckbox(line: line)
                    self.refreshAccessibilityElements()
                    return true
                }
            } else {
                let isHeading = semantics.styledRuns.contains { run in
                    run.kinds.contains { $0.hasPrefix("HeadingText(") }
                }
                element.accessibilityTraits = isHeading ? .header : .staticText
                element.accessibilityHint = "Double tap to edit."
                element.onActivate = { [weak self] in
                    guard let self else { return false }
                    self.textView.selectedRange = NSRange(
                        location: self.lineStartOffsets[line], length: 0)
                    self.textView.becomeFirstResponder()
                    self.handleSelectionChanged()
                    return true
                }
            }
            elements.append(element)
        }
        textView.isAccessibilityElement = false
        textView.accessibilityElements = elements
    }

    private func checkboxState(onLine line: Int) -> Bool? {
        guard let widgets = widgetsByLine[line] else { return nil }
        for widget in widgets {
            if case .checkbox(let checked) = widget.kind { return checked }
        }
        return nil
    }

    private func imageAltText(onLine line: Int) -> String? {
        guard let widgets = widgetsByLine[line] else { return nil }
        for widget in widgets {
            if case .image(let alt, _) = widget.kind {
                return alt.isEmpty ? "Image" : alt
            }
        }
        return nil
    }

    private func accessibilityFrame(forLine line: Int) -> CGRect {
        guard let tlm = textView.textLayoutManager,
            let tcm = tlm.textContentManager as? NSTextContentStorage,
            let range = textRange(for: nsRange(ofLine: line), in: tcm)
        else { return .zero }
        tlm.ensureLayout(for: range)
        var frame = CGRect.null
        tlm.enumerateTextSegments(in: range, type: .standard, options: []) {
            _, rect, _, _ in
            frame = frame.union(rect)
            return true
        }
        guard !frame.isNull else { return .zero }
        frame.origin.x += textView.textContainerInset.left
        frame.origin.y += textView.textContainerInset.top
        return frame
    }

    // ── semanticDump ──

    /// Ground truth for the layer-2 harness: per document line, the visible
    /// text (concealed runs excluded, widget display text substituted),
    /// styled runs, concealed ranges (both read back from the storage's
    /// stamped attributes), and widget positions. Flushes pending damage
    /// first (no-op mid-composition, where attributes are deliberately
    /// deferred). See `LineSemantics`.
    func semanticDump() -> [LineSemantics] {
        flushPendingDamage()
        guard let engine else { return [] }
        let storage = self.storage
        return (0..<Int(engine.lineCount())).map { line in
            dumpLine(line, storage: storage)
        }
    }

    private func dumpLine(_ line: Int, storage: NSTextStorage) -> LineSemantics {
        let lineRange = nsRange(ofLine: line)
        let lineSource = sourceText.substring(with: lineRange)
        let widgets = widgetsByLine[line] ?? []

        var styledRuns: [StyledRun] = []
        var concealed: [SemanticRange] = []
        if lineRange.length > 0 {
            storage.enumerateAttribute(.futoStyleKinds, in: lineRange) { value, range, _ in
                guard let kinds = value as? [String] else { return }
                styledRuns.append(
                    StyledRun(
                        start: range.location - lineRange.location,
                        end: range.location + range.length - lineRange.location,
                        kinds: kinds))
            }
            storage.enumerateAttribute(.futoConcealed, in: lineRange) { value, range, _ in
                guard (value as? Bool) == true else { return }
                concealed.append(
                    SemanticRange(
                        start: range.location - lineRange.location,
                        end: range.location + range.length - lineRange.location))
            }
        }

        let visibleText: String
        if let tableRow = tableRowsByLine[line] {
            visibleText = tableRow.cells.joined(separator: " ")
        } else {
            visibleText = composeVisibleText(
                source: lineSource,
                concealed: concealed.map {
                    Utf16Span(start: UInt32($0.start), end: UInt32($0.end))
                },
                widgets: widgets)
        }

        return LineSemantics(
            visibleText: visibleText,
            styledRuns: mergeAdjacentRuns(styledRuns.sorted { $0.start < $1.start }),
            concealed: mergeAdjacentRanges(concealed.sorted { $0.start < $1.start }),
            widgets: widgets.map {
                WidgetMark(
                    start: Int($0.start), end: Int($0.end),
                    kind: widgetKindName($0.kind),
                    displayText: widgetDisplayText($0.kind))
            })
    }

    // ── Offset helpers (UTF-16 code units, engine line convention) ──

    static func lineStarts(of text: NSString) -> [Int] {
        var starts = [0]
        var index = 0
        while index < text.length {
            if text.character(at: index) == 0x0A {  // "\n"
                starts.append(index + 1)
            }
            index += 1
        }
        return starts
    }

    /// NSRange of one document line's source text (UTF-16), optionally
    /// including its trailing newline (paragraph-style application needs it).
    private func nsRange(ofLine line: Int, includingNewline: Bool = false) -> NSRange {
        guard line >= 0 && line < lineStartOffsets.count else {
            return NSRange(location: sourceText.length, length: 0)
        }
        let start = lineStartOffsets[line]
        let isLast = line == lineStartOffsets.count - 1
        let end = isLast ? sourceText.length : lineStartOffsets[line + 1] - 1
        let paragraphEnd = isLast ? sourceText.length : lineStartOffsets[line + 1]
        return NSRange(
            location: start,
            length: (includingNewline ? paragraphEnd : end) - start)
    }

    private func clampedRange(start: Int, end: Int, within line: NSRange) -> NSRange? {
        let s = max(0, min(start, line.length))
        let e = max(s, min(end, line.length))
        guard e > s else { return nil }
        return NSRange(location: line.location + s, length: e - s)
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Delegates — the storage observer (exact edit deltas) + the view delegate
//  (selection/focus/flush timing). See "the editing loop" above.
// ═══════════════════════════════════════════════════════════════════════════

// @preconcurrency: NSTextStorageDelegate is not MainActor-annotated in the
// SDK; the storage only ever calls back on the main thread (it belongs to a
// main-thread UITextView), so the isolation is sound.
extension TextKitEditorCore: @preconcurrency NSTextStorageDelegate {
    func textStorage(
        _ textStorage: NSTextStorage,
        didProcessEditing editedMask: NSTextStorage.EditActions,
        range editedRange: NSRange,
        changeInLength delta: Int
    ) {
        // Attribute-only passes (our own styling) must NOT feed the mirror;
        // programmatic text replacement (setContent/resync) rebuilds the
        // mirror itself.
        guard editedMask.contains(.editedCharacters), !isProgrammaticMutation else { return }
        #if DEBUG
            // P5 probe: a user edit enters the loop here — open the sample.
            EditorLatencyProbe.shared.beginKeystroke()
        #endif
        // The exact delta, no diffing: post-edit `editedRange` held
        // `editedRange.length - delta` UTF-16 units before the edit.
        let oldRange = NSRange(location: editedRange.location, length: editedRange.length - delta)
        var replacement = (textStorage.string as NSString).substring(with: editedRange)
        // UIKit dictation can leave its transient NSTextAttachment/object-
        // replacement scalar in an otherwise-finished result. It is editor
        // machinery, not Markdown: remove it at the platform boundary before
        // either the Rust mirror or the persistence callback can observe it.
        // The guarded storage edit preserves the exact pre-edit oldRange; the
        // sanitized replacement below is the single delta mirrored outward.
        if replacement.contains("\u{FFFC}") {
            replacement.removeAll { $0 == "\u{FFFC}" }
            isProgrammaticMutation = true
            textStorage.replaceCharacters(in: editedRange, with: replacement)
            isProgrammaticMutation = false
        }
        mirrorUserEdit(oldRange: oldRange, replacement: replacement)
    }
}

extension TextKitEditorCore: UITextViewDelegate {
    /// P4 return-key intercept: a pure "\n" runs the engine's InsertNewline
    /// plan (list/quote continuation; the engine itself falls back to a
    /// plain newline). NEVER while marked text is active — IMEs commit
    /// newlines through the composition, and applying a plan mid-session
    /// would cancel/mangle it (plan §8). Multi-character replacements
    /// (paste, autocorrect) pass through untouched.
    func textView(
        _ textView: UITextView, shouldChangeTextIn range: NSRange,
        replacementText text: String
    ) -> Bool {
        guard text == "\n", textView.markedTextRange == nil, let engine else {
            return true
        }
        // The plan is computed against the engine selection — sync it to
        // the range UIKit is about to edit (normally the current selection).
        queueDamage(
            engine.setSelection(
                anchor: UInt64(range.location), head: UInt64(range.location + range.length)))
        engineFocused = true
        applyCommand(.insertNewline)
        return false
    }

    func textViewDidChange(_ textView: UITextView) {
        // Same-turn flush for user edits (didProcessEditing deferred it out
        // of the processEditing window). While composing this is a no-op;
        // the first didChange after the composition commits drains the queue.
        flushPendingDamage()
    }

    func textViewDidChangeSelection(_ textView: UITextView) {
        guard !isProgrammaticMutation, !suppressSelectionEcho else { return }
        handleSelectionChanged()
    }

    func textViewDidBeginEditing(_ textView: UITextView) {
        textView.accessibilityElements = nil
        textView.isAccessibilityElement = true
        handleSelectionChanged()
    }

    func textViewDidEndEditing(_ textView: UITextView) {
        guard let engine else { return }
        engineFocused = false
        queueDamage(engine.blur())
        flushPendingDamage()
        refreshAccessibilityElements()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        scheduleOverlayReposition()
    }

    // P5 large-note fix: scroll ticks use a bounded materialized overlay band,
    // then the final resting viewport gets one forced refresh so TextKit's
    // corrected post-deceleration layout cannot leave stale overlay frames.
    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        #if DEBUG
            EditorLatencyProbe.shared.scrollBegan()
        #endif
    }

    func scrollViewDidEndDragging(
        _ scrollView: UIScrollView, willDecelerate decelerate: Bool
    ) {
        if !decelerate { scheduleOverlayReposition(force: true) }
        #if DEBUG
            if !decelerate { EditorLatencyProbe.shared.scrollEnded() }
        #endif
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) {
        scheduleOverlayReposition(force: true)
        #if DEBUG
            EditorLatencyProbe.shared.scrollEnded()
        #endif
    }
}

// ── EditorActionSink (P4, plan D6 / §8 Q3) ──
// The SAME EditorToolbarView/EditorToolbarAccessory/EditorToolbarState drive
// both editors; only the sink differs (EditorHost dispatches over the
// bridge, this dispatches into the engine's edit plans).
extension TextKitEditorCore: EditorActionSink {
    func perform(_ item: ToolbarItemSpec) {
        switch item.action {
        case .exec:
            guard let cmd = Self.editorCommand(forExecId: item.id) else {
                // A new manifest exec id without an engine command = drift
                // between toolbar.ts and EditorCommand — surface it loudly.
                assertionFailure("unmapped toolbar exec id '\(item.id)'")
                return
            }
            applyCommand(cmd)
        case .pickImage:
            // Image insertion is OUT of the POC scope (plan §4) — the items
            // are hidden in native mode (showsImageItems=false), so this is
            // unreachable unless that guard regresses.
            break
        case .dismiss:
            // Drop the keyboard; textViewDidEndEditing runs engine.blur()
            // → re-conceal restyle, same contract as the webview's blur().
            textView.resignFirstResponder()
        }
    }
}

// P4 tap routing: recognize alongside the text view's own gestures so caret
// placement/selection keep working, and capture the tap intent at
// touch-begin — before the caret-move reveal restyles the tapped line (see
// "Tap routing" above).
extension TextKitEditorCore: UIGestureRecognizerDelegate {
    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer,
        shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
    ) -> Bool {
        true
    }

    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch
    ) -> Bool {
        pendingTapAction = tapAction(at: touch.location(in: textView))
        return true
    }
}

// ── Dump normalization (NSAttributedString may split or coalesce runs) ──

func mergeAdjacentRuns(_ runs: [StyledRun]) -> [StyledRun] {
    var out: [StyledRun] = []
    for run in runs {
        if var last = out.last, last.end == run.start, last.kinds == run.kinds {
            last.end = run.end
            out[out.count - 1] = last
        } else {
            out.append(run)
        }
    }
    return out
}

func mergeAdjacentRanges(_ ranges: [SemanticRange]) -> [SemanticRange] {
    var out: [SemanticRange] = []
    for range in ranges {
        if var last = out.last, last.end == range.start {
            last.end = range.end
            out[out.count - 1] = last
        } else {
            out.append(range)
        }
    }
    return out
}

// ═══════════════════════════════════════════════════════════════════════════
//  EditorTextKitView — SwiftUI wrapper, prop-compatible with EditorWebView.
// ═══════════════════════════════════════════════════════════════════════════

struct EditorTextKitView: UIViewRepresentable {
    /// Markdown to render.
    let content: String
    /// "light" or "dark".
    let theme: String
    /// Focus + raise keyboard on open (brand-new note flow).
    var autoFocus: Bool = false
    /// Note-id universe for wikilink resolution (broken-vs-live styling +
    /// tap navigation) — the native equivalent of the webview's setNotes
    /// push. Deduped inside the core.
    var noteIds: [String] = []
    /// Content-change callback — fired for every user edit (the debounced
    /// save chain lives in NoteEditorView). Programmatic setContent /
    /// external adopts never fire it (guard in the storage delegate).
    let onChange: (String) -> Void
    /// P4: resolved-wikilink tap — receives the RESOLVED note id.
    var onOpenNote: ((String) -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.setTheme(theme)
        core.setNoteIds(noteIds)
        core.setContent(content)
        if autoFocus {
            // Raise the keyboard once the view is in the hierarchy.
            DispatchQueue.main.async { core.textView.becomeFirstResponder() }
        }
        return core.textView
    }

    func updateUIView(_ uiView: UITextView, context: Context) {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.setTheme(theme)
        core.setNoteIds(noteIds)
        // Full reload ONLY on external content change (initial disk read,
        // live-sync adopt): user edits already flowed through onChange, so
        // `content` round-trips equal to `currentContent` and no reload
        // happens (the initial-load exception stays initial-load only).
        if core.currentContent != content {
            core.setContent(content)
        }
    }

    @MainActor
    final class Coordinator {
        let core = TextKitEditorCore()
    }
}
