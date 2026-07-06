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
    /// Widget overlay views keyed by document line: rebuilt per damaged line,
    /// repositioned in a coalesced per-runloop-turn pass (never recreated
    /// document-wide per keystroke).
    private var overlaysByLine: [Int: [UIView]] = [:]
    private var overlayRepositionScheduled = false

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

    /// Fired after every MIRRORED USER edit with the engine's full text
    /// (never for programmatic setContent/resync — the guard lives in the
    /// storage delegate, so the shell's data-loss checks are belt only).
    var onChange: ((String) -> Void)?
    /// P4: resolved-wikilink tap.
    var onOpenNote: ((String) -> Void)?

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
        currentContent = markdown
        sourceText = markdown as NSString
        lineStartOffsets = Self.lineStarts(of: sourceText)
        widgetsByLine = [:]
        tableLines = []
        pendingDamage = []
        let engine = EditorEngine(markdown: markdown)
        self.engine = engine
        isProgrammaticMutation = true
        storage.setAttributedString(NSAttributedString(string: markdown))
        isProgrammaticMutation = false
        applyStyles(lines: 0..<Int(engine.lineCount()))
        rebuildAllOverlays()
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
        // 1. Line-start table + line-keyed caches, incrementally (pre-edit).
        applyEditToLineIndex(oldRange: oldRange, replacement: replacement as NSString)
        // 2. Post-edit snapshot. PERF: O(doc) string copy per keystroke (the
        //    onChange contract and the divergence hash need the full text
        //    anyway); measured as acceptable for the POC — revisit with the
        //    P5 latency probe if it shows up.
        let snapshot = storage.string
        currentContent = snapshot
        sourceText = snapshot as NSString
        // 3. Mirror sync — ALWAYS, including during IME composition (only
        //    the attribute application is deferred, never the mirror).
        let damage = engine.replaceRange(
            start: UInt64(oldRange.location),
            end: UInt64(oldRange.location + oldRange.length),
            replacement: replacement)
        // 4. Divergence assertion (plan D1): any hit is a P0 bug.
        verifyMirror(
            snapshot: snapshot,
            context:
                "replaceRange(\(oldRange.location)..<\(oldRange.location + oldRange.length), "
                + "\(replacement.utf16.count) utf16)")
        // 5. Restyle: deferred out of the processEditing window; queued past
        //    the whole composition while marked text is active (IME guard).
        queueDamage(damage)
        scheduleFlush()
        // 6. Change notification (the engine text — hash-verified equal to
        //    the storage; after a divergence resync the engine was rebuilt
        //    FROM the storage, so it is equal by construction).
        onChange?(self.engine?.text() ?? snapshot)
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
        pendingDamage = []
        let fresh = EditorEngine(markdown: snapshot)
        engine = fresh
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
        queueDamage(damage)
        flushPendingDamage()  // no-ops while composing (IME reveal churn guard)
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
        guard !pendingDamage.isEmpty, !isComposing, let engine else { return }
        let lineCount = Int(engine.lineCount())
        let ranges = mergedRanges(pendingDamage, limit: lineCount)
        pendingDamage = []
        for range in ranges {
            applyStyles(lines: range)
            rebuildOverlays(lines: range)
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
        var remappedOverlays: [Int: [UIView]] = [:]
        for (key, views) in overlaysByLine {
            if let newKey = remap(key) {
                remappedOverlays[newKey] = views
            } else {
                for view in views { view.removeFromSuperview() }
            }
        }
        overlaysByLine = remappedOverlays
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

        // Table-region lines render as monospace decorated SOURCE — the POC
        // does not build table layout (plan §5 keeps 07-tables out of the
        // adapter scope), so their conceals/substitutions are skipped.
        let isTableLine =
            render.blockRole == .tableFirst || render.blockRole == .tableCont
            || render.widgets.contains { widgetKindName($0.kind) == "Table" }
        if isTableLine { tableLines.insert(line) } else { tableLines.remove(line) }

        // 1. Line-style base attributes.
        var baseFont = EditorFont.body()
        var baseColor = EditorPalette.text
        var lineBackground: UIColor?
        let para = NSMutableParagraphStyle()
        for style in render.lineStyles {
            switch style {
            case .heading(let level):
                baseFont = EditorFont.heading(Int(level))
            case .codeBlock:
                baseFont = EditorFont.mono()
                lineBackground = EditorPalette.codeBlockBackground
            case .quote(let depth):
                let indent = CGFloat(depth) * 16
                para.firstLineHeadIndent = indent
                para.headIndent = indent
                baseColor = EditorPalette.quoteText
            case .list(let indentLevel):
                let indent = CGFloat(indentLevel) * 20
                para.firstLineHeadIndent = indent
                para.headIndent = indent + 20  // hanging indent for wraps
            }
        }
        if isTableLine { baseFont = EditorFont.mono() }
        // D5 sharp edge — line-height stability: pin the paragraph to the
        // dominant font's height so an all-marker line (blurred "# ")
        // concealed to a 0.01pt font cannot collapse.
        para.minimumLineHeight = baseFont.lineHeight

        var base: [NSAttributedString.Key: Any] = [
            .font: baseFont,
            .foregroundColor: baseColor,
            .paragraphStyle: para,
        ]
        if let lineBackground { base[.backgroundColor] = lineBackground }
        storage.setAttributes(base, range: paragraphRange)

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
            storage.addAttributes(attrs, range: range)
        }

        guard !isTableLine else { return }

        // 3. Widget source ranges: keep the source characters (and their
        // metrics) but paint them clear; the overlay pass draws the widget
        // glyph over the vacated space. Display-only — the storage text
        // stays the raw markdown.
        for widget in render.widgets {
            guard
                let range = clampedRange(
                    start: Int(widget.start), end: Int(widget.end), within: lineRange)
            else { continue }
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

    // ── Widget overlays ──
    // Widget glyphs are lightweight non-interactive subviews placed at the
    // (clear-painted) source range's layout frame. Subviews of the text view
    // live in content coordinates, so they scroll with the text. P3 keeps
    // them per line: damaged lines rebuild synchronously; a coalesced pass
    // repositions the rest (an edit that changes any line's height shifts
    // every overlay below it, and those lines are NOT in the damage).

    /// Full rebuild — initial load (setContent) only.
    private func rebuildAllOverlays() {
        for views in overlaysByLine.values {
            for view in views { view.removeFromSuperview() }
        }
        overlaysByLine = [:]
        guard let tlm = textView.textLayoutManager else { return }
        tlm.ensureLayout(for: tlm.documentRange)  // initial-load exception
        for line in widgetsByLine.keys.sorted() { buildOverlays(line: line) }
    }

    private func rebuildOverlays(lines: Range<Int>) {
        for line in lines { buildOverlays(line: line) }
    }

    /// Coalesced whole-document overlay REPOSITION (one per runloop turn):
    /// recreates every widget line's overlay views at fresh layout frames.
    /// PERF: O(#widget lines) segment queries per turn — fine for real
    /// notes; a pathological all-bullets 10k-line note would force layout
    /// per widget line, revisit with the P5 probe (candidate: viewport-only
    /// overlays via NSTextViewportLayoutController).
    private func scheduleOverlayReposition() {
        guard !overlayRepositionScheduled else { return }
        overlayRepositionScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.overlayRepositionScheduled = false
            for line in self.widgetsByLine.keys.sorted() { self.buildOverlays(line: line) }
        }
    }

    /// (Re)create the overlay views of ONE line from `widgetsByLine`.
    private func buildOverlays(line: Int) {
        if let stale = overlaysByLine.removeValue(forKey: line) {
            for view in stale { view.removeFromSuperview() }
        }
        guard let widgets = widgetsByLine[line], !tableLines.contains(line),
            let tlm = textView.textLayoutManager,
            let tcm = tlm.textContentManager as? NSTextContentStorage
        else { return }
        let inset = textView.textContainerInset
        let lineRange = nsRange(ofLine: line)
        var views: [UIView] = []
        for widget in widgets {
            let docRange = NSRange(
                location: lineRange.location + Int(widget.start),
                length: max(0, Int(widget.end) - Int(widget.start)))
            guard let textRange = textRange(for: docRange, in: tcm) else { continue }
            tlm.ensureLayout(for: textRange)
            var frame: CGRect?
            tlm.enumerateTextSegments(in: textRange, type: .standard, options: []) {
                _, rect, _, _ in
                frame = rect
                return false
            }
            guard var rect = frame else { continue }
            rect.origin.x += inset.left
            rect.origin.y += inset.top
            if let view = overlayView(for: widget.kind, at: rect) {
                view.isUserInteractionEnabled = false  // taps wire up in P4
                textView.addSubview(view)
                views.append(view)
            }
        }
        if !views.isEmpty { overlaysByLine[line] = views }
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
        case .image(let alt, _):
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
            return nil  // table lines render as monospace source (plan §5)
        }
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
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during layout")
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

        // Table-region lines show raw source (plan §5) — their conceals and
        // substitutions were skipped by the style pass.
        let visibleText =
            tableLines.contains(line)
            ? lineSource
            : composeVisibleText(
                source: lineSource,
                concealed: concealed.map {
                    Utf16Span(start: UInt32($0.start), end: UInt32($0.end))
                },
                widgets: widgets)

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
        // The exact delta, no diffing: post-edit `editedRange` held
        // `editedRange.length - delta` UTF-16 units before the edit.
        let oldRange = NSRange(location: editedRange.location, length: editedRange.length - delta)
        let replacement = (textStorage.string as NSString).substring(with: editedRange)
        mirrorUserEdit(oldRange: oldRange, replacement: replacement)
    }
}

extension TextKitEditorCore: UITextViewDelegate {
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
        handleSelectionChanged()
    }

    func textViewDidEndEditing(_ textView: UITextView) {
        guard let engine else { return }
        queueDamage(engine.blur())
        flushPendingDamage()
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
    /// Content-change callback — fired for every user edit (the debounced
    /// save chain lives in NoteEditorView). Programmatic setContent /
    /// external adopts never fire it (guard in the storage delegate).
    let onChange: (String) -> Void
    /// P4: resolved-wikilink tap. Plumbed but never fired yet.
    var onOpenNote: ((String) -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.setTheme(theme)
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
