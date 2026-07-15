import SwiftUI
import UIKit
import UniformTypeIdentifiers

// ═══════════════════════════════════════════════════════════════════════════
//  EditorTextKitView — full native TextKit 2 markdown editor.
//
//  The platform text view owns text + input (keyboard,
//  IME composition, autocorrect, selection handles); the shared Rust engine
//  (`EditorEngine`, futo-notes-ffi) is a reconciled MIRROR and the semantic
//  authority — it decides every decoration: styled spans, line styles,
//  widget substitutions, and concealed marker ranges. Swift applies exactly
//  what the engine computes as NSAttributedString attributes — no markdown
//  semantics live here. The adapter is deliberately thin and conformance-
//  checked against the same corpus as CM6.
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
    /// `String` external URL from the engine span's `data-url` attribute.
    static let futoURLTarget = NSAttributedString.Key("futo.urlTarget")
    /// `String` shared fenced-code token class, for adapter conformance.
    static let futoSyntaxClass = NSAttributedString.Key("futo.syntaxClass")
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

func syntaxClassName(_ kind: SyntaxClass) -> String {
    switch kind {
    case .keyword: return "Keyword"
    case .type: return "Type"
    case .function: return "Function"
    case .string: return "String"
    case .number: return "Number"
    case .comment: return "Comment"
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
    /// `compose_display` parity). Table-region rows use their dedicated
    /// semantic cell representation instead of this line dump.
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
    let headerLine: Int
    /// Header is -1; body rows are zero-based. Separator has no cells.
    let row: Int32
}

// ── Fonts & colors ──

private enum EditorFont {
    static let bodySize: CGFloat = 18

    private static func barlow(_ weight: String, size: CGFloat) -> UIFont {
        UIFont(name: "Barlow-\(weight)", size: size) ?? .systemFont(ofSize: size)
    }

    static func body() -> UIFont { barlow("Regular", size: bodySize) }

    static func heading(_ level: Int) -> UIFont {
        let clamped = min(max(level, 1), 6)
        let sizes: [CGFloat] = [28, 23, 20, 18, 16, 14]
        return barlow(clamped <= 3 ? "Bold" : "SemiBold", size: sizes[clamped - 1])
    }

    static func headingLineHeight(_ level: Int) -> CGFloat {
        let clamped = min(max(level, 1), 6)
        let heights: [CGFloat] = [30.8, 26.45, 24, 22.5, 20.8, 19.6]
        return heights[clamped - 1]
    }

    static func mono() -> UIFont {
        .monospacedSystemFont(ofSize: bodySize * 0.88, weight: .regular)
    }

    static func tableBody() -> UIFont { barlow("Regular", size: bodySize * 0.93) }
    static func tableHeader() -> UIFont { barlow("SemiBold", size: bodySize * 0.93) }
    static func semibold(size: CGFloat) -> UIFont { barlow("SemiBold", size: size) }

    /// Concealment font (plan D5.1): near-zero advance width. Paired with a
    /// clear foreground; line height is protected by minimumLineHeight.
    static func concealed() -> UIFont { barlow("Regular", size: 0.01) }

    static func applying(traits: UIFontDescriptor.SymbolicTraits, to font: UIFont) -> UIFont {
        guard !traits.isEmpty else { return font }
        let merged = font.fontDescriptor.symbolicTraits.union(traits)
        guard let desc = font.fontDescriptor.withSymbolicTraits(merged) else { return font }
        return UIFont(descriptor: desc, size: font.pointSize)
    }
}

private enum EditorSpacing {
    // CodeMirror's unlayered default line-height wins over the editor shell's
    // layered 1.7 declaration. Match the embedded editor's actual 1.4 render.
    static let bodyLineHeight: CGFloat = EditorFont.bodySize * 1.4
    static let blankLineHeight: CGFloat = EditorFont.bodySize * 1.7
    static let codeLineHeight: CGFloat = EditorFont.bodySize * 0.88 * 1.55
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
    static let inlineCodeBackground = UIColor.secondarySystemFill
    static let codeBlockBackground = UIColor.secondarySystemBackground
    static let quoteText = UIColor.secondaryLabel
    static let hrLine = UIColor.separator

    static func syntax(_ token: SyntaxClass) -> UIColor {
        UIColor { traits in
            let dark = traits.userInterfaceStyle == .dark
            let rgb: UInt32
            switch (token, dark) {
            case (.keyword, false): rgb = 0xA626A4
            case (.keyword, true): rgb = 0xC678DD
            case (.type, false): rgb = 0xC18401
            case (.type, true): rgb = 0xE5C07B
            case (.function, false): rgb = 0x4078F2
            case (.function, true): rgb = 0x61AFEF
            case (.string, false): rgb = 0x50A14F
            case (.string, true): rgb = 0x98C379
            case (.number, false): rgb = 0x986801
            case (.number, true): rgb = 0xD19A66
            case (.comment, false): rgb = 0xA0A1A7
            case (.comment, true): rgb = 0x5C6370
            }
            return UIColor(
                red: CGFloat((rgb >> 16) & 0xFF) / 255,
                green: CGFloat((rgb >> 8) & 0xFF) / 255,
                blue: CGFloat(rgb & 0xFF) / 255,
                alpha: 1)
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  TextKitEditorCore — the engine→TextKit adapter, reachable from tests.
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
private final class FutoEditorTextView: UITextView {
    var onPasteImage: (() -> Bool)?
    var interactiveOverlayHitTest: ((CGPoint, UIEvent?) -> UIView?)?

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        interactiveOverlayHitTest?(point, event) ?? super.hitTest(point, with: event)
    }

    override func paste(_ sender: Any?) {
        if onPasteImage?() == true { return }
        super.paste(sender)
    }
}

@MainActor
private final class TableCellTextField: UITextField {
    let headerLine: Int
    let tableRow: Int32
    let tableColumn: Int
    let rowCount: Int
    let columnCount: Int
    private var committedText: String

    var onCommit: ((TableCellTextField) -> Void)?
    var onTab: ((TableCellTextField, Bool) -> Void)?
    var onReturn: ((TableCellTextField) -> Void)?
    var onEscape: ((TableCellTextField) -> Void)?
    var onVertical: ((TableCellTextField, Int) -> Void)?

    init(
        frame: CGRect, text: String, headerLine: Int, row: Int32, column: Int,
        rowCount: Int, columnCount: Int
    ) {
        self.headerLine = headerLine
        tableRow = row
        tableColumn = column
        self.rowCount = rowCount
        self.columnCount = columnCount
        committedText = text
        super.init(frame: frame)
        self.text = text
        borderStyle = .none
        addTarget(self, action: #selector(editingEnded), for: .editingDidEnd)
        addTarget(self, action: #selector(returnPressed), for: .editingDidEndOnExit)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func textRect(forBounds bounds: CGRect) -> CGRect {
        bounds.insetBy(dx: 14, dy: 0)
    }

    override func editingRect(forBounds bounds: CGRect) -> CGRect {
        bounds.insetBy(dx: 14, dy: 0)
    }

    @discardableResult
    func commitIfNeeded() -> Bool {
        let value = text ?? ""
        guard value != committedText else { return false }
        committedText = value
        onCommit?(self)
        return true
    }

    @objc private func editingEnded() { _ = commitIfNeeded() }
    @objc private func returnPressed() { onReturn?(self) }

    override var keyCommands: [UIKeyCommand]? {
        [
            UIKeyCommand(input: "\t", modifierFlags: [], action: #selector(tabForward)),
            UIKeyCommand(input: "\t", modifierFlags: [.shift], action: #selector(tabBackward)),
            UIKeyCommand(input: UIKeyCommand.inputEscape, modifierFlags: [], action: #selector(escape)),
            UIKeyCommand(input: UIKeyCommand.inputUpArrow, modifierFlags: [], action: #selector(arrowUp)),
            UIKeyCommand(input: UIKeyCommand.inputDownArrow, modifierFlags: [], action: #selector(arrowDown)),
        ]
    }

    @objc private func tabForward() { onTab?(self, false) }
    @objc private func tabBackward() { onTab?(self, true) }
    @objc private func escape() { onEscape?(self) }
    @objc private func arrowUp() { onVertical?(self, -1) }
    @objc private func arrowDown() { onVertical?(self, 1) }
}

@MainActor
private final class HorizontalTableScrollView: UIScrollView {
    let headerLine: Int
    var onHorizontalOffsetChange: ((CGFloat) -> Void)?
    private var applyingSynchronizedOffset = false

    init(frame: CGRect, headerLine: Int) {
        self.headerLine = headerLine
        super.init(frame: frame)
        alwaysBounceVertical = false
        alwaysBounceHorizontal = false
        isDirectionalLockEnabled = true
        delaysContentTouches = false
        keyboardDismissMode = .interactive
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var contentOffset: CGPoint {
        didSet {
            guard !applyingSynchronizedOffset, oldValue.x != contentOffset.x else { return }
            onHorizontalOffsetChange?(contentOffset.x)
        }
    }

    override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        if gestureRecognizer === panGestureRecognizer {
            let velocity = panGestureRecognizer.velocity(in: self)
            guard abs(velocity.x) > abs(velocity.y) else { return false }
        }
        return super.gestureRecognizerShouldBegin(gestureRecognizer)
    }

    func setSynchronizedOffset(_ offset: CGFloat) {
        let maximum = max(0, contentSize.width - bounds.width)
        let clamped = min(maximum, max(0, offset))
        guard contentOffset.x != clamped else { return }
        applyingSynchronizedOffset = true
        contentOffset = CGPoint(x: clamped, y: 0)
        applyingSynchronizedOffset = false
    }
}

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
    /// Lines owned by the interactive native table overlay. They are excluded
    /// from ordinary inline semantic composition and tested cell-by-cell.
    private var tableLines: Set<Int> = []
    /// Per-line visual plans derived from the ONE TableData payload emitted
    /// on TableFirst. Continuation lines never parse pipes in Swift.
    private var tableRowsByLine: [Int: TableOverlayRow] = [:]
    private var tableHorizontalOffsets: [Int: CGFloat] = [:]
    private var quoteDepthByLine: [Int: Int] = [:]
    /// Fenced-code geometry and labels are line-keyed because the engine is
    /// the only Markdown parser. The opening fence contributes the formatted
    /// language label to its first content line; content lines contribute the
    /// shared position class used for cap padding and corner geometry.
    private var codePositionByLine: [Int: CodePos] = [:]
    private var codeLabelsByLine: [Int: String] = [:]
    private var inlineCodeRangesByLine: [Int: [NSRange]] = [:]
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
    private static let tableRowHeight: CGFloat = 40
    private static let tableSeparatorHeight: CGFloat = 1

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
    private var pendingOrderedRenumberLines: Set<UInt32> = []
    private var orderedRenumberScheduled = false
    private var isApplyingOrderedRenumber = false
    private var suppressChangeNotification = false
    private var flushScheduled = false
    /// Test hook: called INSTEAD of `assertionFailure` when the mirror hash
    /// diverges (the resync still runs). Production leaves it nil.
    var onDivergence: ((String) -> Void)?
    /// Harness observability for the IME guard: whether damage is queued
    /// (i.e. restyle was deferred rather than applied).
    var hasQueuedDamage: Bool { !pendingDamage.isEmpty }
    var overlayLinesForTesting: Set<Int> { Set(overlaysByLine.keys) }
    var tableRowsForTesting: Set<Int> { Set(tableRowsByLine.keys) }
    func tableHorizontalScrollRangeForTesting(headerLine: Int) -> CGFloat {
        tableScrollViews(headerLine: headerLine)
            .map { max(0, $0.contentSize.width - $0.bounds.width) }
            .max() ?? 0
    }
    @discardableResult
    func setTableHorizontalOffsetForTesting(headerLine: Int, offset: CGFloat) -> Bool {
        guard !tableScrollViews(headerLine: headerLine).isEmpty else { return false }
        synchronizeTableOffset(headerLine: headerLine, offset: offset, source: nil)
        return true
    }
    func tableVisibleHorizontalOffsetsForTesting(headerLine: Int) -> Set<CGFloat> {
        Set(tableScrollViews(headerLine: headerLine).map { $0.contentOffset.x })
    }
    var tableCellIdentifiersForTesting: Set<String> {
        Set(
            overlaysByLine.values.flatMap { $0 }.flatMap(\.subviews)
                .compactMap { ($0 as? TableCellTextField)?.accessibilityIdentifier })
    }
    func quoteBarFramesForTesting(line: Int) -> [CGRect] {
        overlaysByLine[line]?
            .filter { $0.accessibilityIdentifier == "futo-quote-bar" }
            .map(\.frame) ?? []
    }
    func quoteBarsUseAccentForTesting(line: Int) -> Bool {
        let bars = overlaysByLine[line]?
            .filter { $0.accessibilityIdentifier == "futo-quote-bar" } ?? []
        return !bars.isEmpty && bars.allSatisfy {
            $0.backgroundColor?.isEqual(EditorPalette.accent) == true
        }
    }
    func checkboxFrameForTesting(line: Int) -> CGRect? {
        guard let widgets = widgetsByLine[line] else { return nil }
        return overlaysByLine[line]?.first(where: { view in
            guard view.tag >= 0, view.tag < widgets.count else { return false }
            if case .checkbox = widgets[view.tag].kind { return true }
            return false
        })?.frame
    }
    var codeBackgroundFramesForTesting: [CGRect] {
        overlaysByLine.values.flatMap { $0 }
            .filter { $0.accessibilityIdentifier == "futo-code-background" }
            .map(\.frame)
    }
    var codeLanguageLabelsForTesting: [String] {
        overlaysByLine.values.flatMap { $0 }
            .filter { $0.accessibilityIdentifier == "futo-code-language-label" }
            .compactMap { ($0 as? UILabel)?.text }
    }
    var inlineCodeBackgroundFramesForTesting: [CGRect] {
        overlaysByLine.values.flatMap { $0 }
            .filter { $0.accessibilityIdentifier == "futo-inline-code-background" }
            .map(\.frame)
    }
    var inlineCodeCornerRadiiForTesting: [CGFloat] {
        overlaysByLine.values.flatMap { $0 }
            .filter { $0.accessibilityIdentifier == "futo-inline-code-background" }
            .map(\.layer.cornerRadius)
    }
    var bulletLabelsForTesting: [String] {
        overlaysByLine.values.flatMap { $0 }
            .filter { $0.accessibilityIdentifier == "futo-bullet-widget" }
            .sorted { $0.frame.minY < $1.frame.minY }
            .compactMap { ($0 as? UILabel)?.text }
    }

    #if DEBUG
        /// Read-only mounted-view snapshot for the native-vs-CM6 factory. It
        /// exposes fixture hashes/geometry, never note text, and is compiled out
        /// of release builds.
        func parityDebugState() -> [String: Any] {
            forceLayout()
            refreshVisibleOverlaysForTesting()
            var bullets: [[String: Any]] = []
            var checkboxes: [[String: Any]] = []
            for line in overlaysByLine.keys.sorted() {
                guard let views = overlaysByLine[line], let widgets = widgetsByLine[line] else {
                    continue
                }
                let lineStart = lineStartOffsets.indices.contains(line) ? lineStartOffsets[line] : 0
                let indent =
                    (storage.attribute(
                        .paragraphStyle, at: min(lineStart, max(0, storage.length - 1)),
                        effectiveRange: nil) as? NSParagraphStyle)?.firstLineHeadIndent ?? 0
                for view in views where view.tag >= 0 && view.tag < widgets.count {
                    let widget = widgets[view.tag]
                    let frame = textView.convert(view.frame, to: nil)
                    switch widget.kind {
                    case .bullet:
                        bullets.append([
                            "line": line,
                            "glyph": ((view as? UILabel)?.text ?? "").trimmingCharacters(
                                in: .whitespaces),
                            "indent": indent,
                            "left": frame.minX,
                            "right": frame.maxX,
                            "top": frame.minY,
                            "bottom": frame.maxY,
                        ])
                    case .checkbox(let checked):
                        checkboxes.append([
                            "line": line, "checked": checked,
                            "left": frame.minX, "right": frame.maxX,
                            "top": frame.minY, "bottom": frame.maxY,
                        ])
                    default:
                        break
                    }
                }
            }
            return [
                "kind": "native",
                "contentHash": String(hashText(text: storage.string)),
                "contentLength": storage.length,
                "checkedPresent": storage.string.contains("- [x] toggle me"),
                "selection": [
                    "anchor": textView.selectedRange.location,
                    "head": textView.selectedRange.location + textView.selectedRange.length,
                ],
                "focused": textView.isFirstResponder,
                "keyboardVisible": textView.isFirstResponder,
                "bullets": bullets,
                "checkboxes": checkboxes,
            ]
        }
    #endif

    /// Image decoding seam. Production loads validated vault-relative files;
    /// the harness injects an in-memory bitmap so tests never touch disk.
    var imageLoader: (String) -> UIImage? = { src in
        guard !src.isEmpty, (src as NSString).lastPathComponent == src,
            VaultImages.mimeType(for: src) != nil
        else { return nil }
        return UIImage(
            contentsOfFile: NotesStore.resolveNotesRoot().appendingPathComponent(src).path)
    }
    var imageSaver: (Data, String) async -> String? = { data, ext in
        await VaultImages.save(data: data, preferredExtension: ext)
    }
    var pasteboardImageProvider: () -> (Data, String)? = {
        let pasteboard = UIPasteboard.general
        if let png = pasteboard.data(forPasteboardType: UTType.png.identifier) {
            return (png, "png")
        }
        if let jpeg = pasteboard.data(forPasteboardType: UTType.jpeg.identifier) {
            return (jpeg, "jpg")
        }
        if let image = pasteboard.image, let png = image.pngData() {
            return (png, "png")
        }
        return nil
    }
    private var imageCache: [String: UIImage] = [:]

    /// Fired after every MIRRORED USER edit with the engine's full text
    /// (never for programmatic setContent/resync — the guard lives in the
    /// storage delegate, so the shell's data-loss checks are belt only).
    var onChange: ((String) -> Void)?
    /// P4: resolved-wikilink tap — receives the RESOLVED note id.
    var onOpenNote: ((String) -> Void)?
    var onOpenURL: ((String) -> Void)?

    // ── P4 command/toolbar state ──

    /// Reactive inputs for the shared toolbar (EditorActionSink). Native and
    /// CM6 hosts expose the same generated surface, including image actions.
    let toolbarState = EditorToolbarState(showsImageItems: true)
    /// Whether the ENGINE currently holds focus/reveal state (any
    /// handleSelectionChanged since the last blur/reload). applyPlan echoes
    /// its post-plan selection into the engine only while focused, so a
    /// keyboard-down checkbox tap can never focus the engine and leave a
    /// permanent reveal behind.
    private var engineFocused = false
    /// Last note-id universe pushed (dedupe + re-apply on engine rebuild).
    private var currentNoteIds: [String]?
    /// Shared-engine `[[query` results. The option data is retained separately
    /// from the popup so the same completion path is directly testable without
    /// attaching the text view to a window.
    private var wikilinkCompletionOptions: [WikilinkCompletion] = []
    private var wikilinkCompletionView: UIView?
    var completionLabelsForTesting: [String] {
        wikilinkCompletionOptions.map(\.label)
    }

    override init() {
        // TextKit 2 explicitly (plan D5): the designated TextKit 2 UITextView
        // initializer. NEVER read `textView.layoutManager` — that one access
        // silently downgrades the whole view to TextKit 1.
        textView = FutoEditorTextView(usingTextLayoutManager: true)
        textView.isEditable = true  // P3: the editing loop is live
        textView.isSelectable = true
        textView.smartQuotesType = .no  // plan D5 input traps: smart quotes
        textView.smartDashesType = .no  // and dashes corrupt markdown syntax
        textView.backgroundColor = .clear
        textView.textContainerInset = UIEdgeInsets(top: 0, left: 20, bottom: 12, right: 20)
        textView.adjustsFontForContentSizeCategory = false
        super.init()
        (textView as? FutoEditorTextView)?.onPasteImage = { [weak self] in
            self?.pasteImageFromPasteboard() ?? false
        }
        (textView as? FutoEditorTextView)?.interactiveOverlayHitTest = { [weak self] point, event in
            self?.interactiveTableHitTest(at: point, event: event)
        }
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
        tableHorizontalOffsets = [:]
        quoteDepthByLine = [:]
        codePositionByLine = [:]
        codeLabelsByLine = [:]
        inlineCodeRangesByLine = [:]
        imageCache = [:]
        materializedOverlayLineRange = nil
        pendingDamage = []
        hideWikilinkCompletions()
        let engine = EditorEngine(markdown: markdown)
        self.engine = engine
        engineFocused = false
        // Fresh engine starts with no note universe — re-inject the current
        // one so wikilinks resolve broken-vs-live (full damage is fine: the
        // full initial style pass below covers it).
        if let ids = currentNoteIds { _ = engine.setNoteIds(ids: ids) }
        isProgrammaticMutation = true
        storage.setAttributedString(NSAttributedString(string: markdown))
        suppressSelectionEcho = true
        textView.selectedRange = NSRange(location: 0, length: 0)
        suppressSelectionEcho = false
        textView.setContentOffset(.zero, animated: false)
        isProgrammaticMutation = false
        applyStyles(lines: 0..<Int(engine.lineCount()))
        rebuildVisibleOverlays(resetExisting: true)
        refreshAccessibilityElements()
        // If the user was editing when an external adopt landed, restore the
        // engine's focus/reveal at the (clamped) platform caret.
        if textView.isFirstResponder { handleSelectionChanged() }
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during style pass")
    }

    /// CM6 `applyExternalContent` parity for live-sync adoption: retain native
    /// selection and scroll while replacing the backing document without an
    /// undo entry or change echo.
    func applyExternalContent(_ markdown: String) {
        guard markdown != currentContent else { return }
        let selection = textView.selectedRange
        let offset = textView.contentOffset
        let wasFocused = textView.isFirstResponder
        setContent(markdown)
        let length = storage.length
        let start = min(selection.location, length)
        let end = min(selection.location + selection.length, length)
        suppressSelectionEcho = true
        textView.selectedRange = NSRange(location: start, length: end - start)
        suppressSelectionEcho = false
        textView.layoutIfNeeded()
        textView.setContentOffset(offset, animated: false)
        if wasFocused {
            handleSelectionChanged()
        } else {
            _ = engine?.blur()
        }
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
        for range in damage.ranges {
            pendingOrderedRenumberLines.formUnion(range.start..<range.end)
        }
        scheduleOrderedRenumber()
        scheduleFlush()
        // 6. Change notification (the engine text — hash-verified equal to
        //    the storage; after a divergence resync the engine was rebuilt
        //    FROM the storage, so it is equal by construction).
        #if DEBUG
            probeMark = CACurrentMediaTime()
        #endif
        if !suppressChangeNotification {
            onChange?(self.engine?.text() ?? snapshot)
        }
        #if DEBUG
            probeLap(\.onChangeMs)
        #endif
    }

    private func applyPendingOrderedRenumberIfPossible() {
        guard !isComposing, !isApplyingOrderedRenumber,
            !pendingOrderedRenumberLines.isEmpty, let engine
        else { return }
        let lines = pendingOrderedRenumberLines.sorted()
        pendingOrderedRenumberLines.removeAll()
        let plan = engine.orderedListRenumber(affectedLines: lines)
        guard !plan.replacements.isEmpty else { return }
        isApplyingOrderedRenumber = true
        let wasSuppressing = suppressChangeNotification
        suppressChangeNotification = true
        applyPlan(plan)
        suppressChangeNotification = wasSuppressing
        isApplyingOrderedRenumber = false
        if !wasSuppressing {
            onChange?(engine.text())
        }
    }

    private func scheduleOrderedRenumber() {
        guard !orderedRenumberScheduled else { return }
        orderedRenumberScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.orderedRenumberScheduled = false
            self.applyPendingOrderedRenumberIfPossible()
        }
    }

    /// Harness seam for direct NSTextStorage edits, which do not receive
    /// UIKit's textViewDidChange callback. Production uses the same drain from
    /// textViewDidChange or the scheduled next-main-turn fallback.
    func flushPendingOrderedRenumberForTesting() {
        orderedRenumberScheduled = false
        applyPendingOrderedRenumberIfPossible()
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
        quoteDepthByLine = [:]
        codePositionByLine = [:]
        codeLabelsByLine = [:]
        inlineCodeRangesByLine = [:]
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
        refreshWikilinkCompletions()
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
        refreshWikilinkCompletions()
    }

    private func refreshWikilinkCompletions() {
        guard let engine else {
            wikilinkCompletionOptions = []
            hideWikilinkCompletionView()
            return
        }
        wikilinkCompletionOptions =
            engine.wikilinkCompletions(limit: 20)?.options ?? []
        guard !wikilinkCompletionOptions.isEmpty, !isComposing,
            textView.isFirstResponder, textView.window != nil
        else {
            hideWikilinkCompletionView()
            return
        }
        showWikilinkCompletionView()
    }

    @discardableResult
    func commitWikilinkCompletionForTesting(at index: Int) -> Bool {
        guard wikilinkCompletionOptions.indices.contains(index), let engine else {
            return false
        }
        let option = wikilinkCompletionOptions[index]
        applyPlan(engine.completeWikilink(id: option.id))
        hideWikilinkCompletions()
        return true
    }

    private func hideWikilinkCompletions() {
        wikilinkCompletionOptions = []
        hideWikilinkCompletionView()
    }

    private func hideWikilinkCompletionView() {
        wikilinkCompletionView?.removeFromSuperview()
        wikilinkCompletionView = nil
    }

    private func showWikilinkCompletionView() {
        hideWikilinkCompletionView()

        let scroll = UIScrollView()
        scroll.backgroundColor = .secondarySystemBackground
        scroll.layer.cornerRadius = 10
        scroll.layer.borderWidth = 1 / UIScreen.main.scale
        scroll.layer.borderColor = UIColor.separator.cgColor
        scroll.layer.shadowColor = UIColor.black.cgColor
        scroll.layer.shadowOpacity = 0.18
        scroll.layer.shadowRadius = 8
        scroll.layer.shadowOffset = CGSize(width: 0, height: 3)
        scroll.clipsToBounds = false
        scroll.accessibilityLabel = "Note suggestions"

        let stack = UIStackView()
        stack.axis = .vertical
        stack.alignment = .fill
        scroll.addSubview(stack)
        let width = min(320, max(220, textView.bounds.width - 24))
        for (index, option) in wikilinkCompletionOptions.enumerated() {
            let detail = option.detail ?? ""
            var configuration = UIButton.Configuration.plain()
            configuration.title = option.label
            configuration.subtitle = detail.isEmpty ? nil : detail
            configuration.titleAlignment = .leading
            configuration.contentInsets = NSDirectionalEdgeInsets(
                top: 7, leading: 12, bottom: 7, trailing: 12)
            let button = UIButton(configuration: configuration)
            button.contentHorizontalAlignment = .leading
            button.heightAnchor.constraint(greaterThanOrEqualToConstant: 46).isActive = true
            button.accessibilityLabel = detail.isEmpty
                ? option.label : "\(option.label), \(detail)"
            button.addAction(
                UIAction { [weak self] _ in
                    _ = self?.commitWikilinkCompletionForTesting(at: index)
                }, for: .touchUpInside)
            stack.addArrangedSubview(button)
        }

        textView.addSubview(scroll)
        wikilinkCompletionView = scroll
        let contentHeight = min(CGFloat(wikilinkCompletionOptions.count), 6) * 46
        scroll.frame.size = CGSize(width: width, height: contentHeight)
        stack.frame = CGRect(
            origin: .zero,
            size: CGSize(
                width: width,
                height: CGFloat(wikilinkCompletionOptions.count) * 46))
        scroll.contentSize = stack.frame.size
        positionWikilinkCompletionView()
    }

    private func positionWikilinkCompletionView() {
        guard let popup = wikilinkCompletionView,
            let selected = textView.selectedTextRange
        else { return }
        let caret = textView.caretRect(for: selected.end)
        let horizontalMargin: CGFloat = 12
        let x = min(
            max(horizontalMargin, caret.minX),
            max(horizontalMargin, textView.bounds.width - popup.bounds.width - horizontalMargin))
        let below = caret.maxY + 6
        let y = below + popup.bounds.height <= textView.bounds.maxY
            ? below : max(textView.bounds.minY, caret.minY - popup.bounds.height - 6)
        popup.frame.origin = CGPoint(x: x, y: y)
        textView.bringSubviewToFront(popup)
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

    /// Insert a picker-saved vault filename using the shared Rust plan, then
    /// apply it through NSTextStorage so undo, mirror sync, and autosave follow
    /// the same path as toolbar commands and typing.
    func insertImage(filename: String) {
        guard let engine else { return }
        applyPlan(engine.insertImage(filename: filename))
    }

    private func pasteImageFromPasteboard() -> Bool {
        guard let (data, ext) = pasteboardImageProvider() else { return false }
        Task { @MainActor [weak self] in
            await self?.handleImagePasteForTesting(
                data: data, preferredExtension: ext)
        }
        return true
    }

    func handleImagePasteForTesting(data: Data, preferredExtension ext: String) async {
        guard let filename = await imageSaver(data, ext) else { return }
        insertImage(filename: filename)
    }

    @discardableResult
    func commitTableCellForTesting(
        headerLine: Int, row: Int32, col: Int, text: String
    ) -> Bool {
        guard let engine, headerLine >= 0, col >= 0 else { return false }
        let plan = engine.tableSetCell(
            headerLine: UInt32(headerLine), row: row, col: UInt32(col), text: text)
        guard !plan.replacements.isEmpty else { return false }
        applyPlan(plan)
        return true
    }

    @discardableResult
    func insertTableRowForTesting(headerLine: Int, index: Int) -> Bool {
        guard let engine, headerLine >= 0, index >= 0 else { return false }
        let plan = engine.tableInsertRow(
            headerLine: UInt32(headerLine), index: UInt32(index))
        guard !plan.replacements.isEmpty else { return false }
        applyPlan(plan)
        return true
    }

    @discardableResult
    private func appendTableRow(headerLine: Int) -> Bool {
        guard let engine, headerLine >= 0 else { return false }
        let plan = engine.tableAppendRow(headerLine: UInt32(headerLine))
        guard !plan.replacements.isEmpty else { return false }
        applyPlan(plan)
        return true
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

    func openExternalURL(_ url: String) {
        onOpenURL?(url)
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
        tableCellTapAction(at: point) ?? overlayTapAction(at: point) ?? wikilinkTapAction(at: point)
            ?? externalLinkTapAction(at: point)
    }

    /// UITextView's private text-interaction recognizers can win a tap even
    /// when it lands on an interactive table subview. Route the same pre-tap
    /// geometry used by links/checkboxes through the editor-level recognizer,
    /// then hand focus back to the exact cell after TextKit's caret gesture has
    /// finished. Capturing coordinates instead of the field instance survives
    /// the reveal/re-conceal overlay rebuild triggered by that caret gesture.
    private func tableCellTapAction(at point: CGPoint) -> (() -> Void)? {
        for scrollView in tableScrollViews(headerLine: nil) {
            let visibleFrame = scrollView.convert(scrollView.bounds, to: textView)
            guard visibleFrame.contains(point) else { continue }
            for case let field as TableCellTextField in scrollView.subviews {
                let fieldFrame = field.convert(field.bounds, to: textView)
                guard fieldFrame.intersection(visibleFrame).contains(point) else { continue }
                let headerLine = field.headerLine
                let row = field.tableRow
                let column = field.tableColumn
                return { [weak self] in
                    self?.activateTableCell(headerLine: headerLine, row: row, col: column)
                }
            }
        }
        return nil
    }

    /// UITextView's private hit-testing prefers its text-interaction surface
    /// over arbitrary overlay subviews. Explicitly return the native table
    /// scroll view / text field beneath the touch so UIKit routes the original
    /// touch sequence to the control, not merely a corrective focus callback
    /// after the text caret has already won.
    private func interactiveTableHitTest(at point: CGPoint, event: UIEvent?) -> UIView? {
        for scrollView in tableScrollViews(headerLine: nil).reversed() {
            let local = scrollView.convert(point, from: textView)
            guard scrollView.bounds.contains(local) else { continue }
            if let hit = scrollView.hitTest(local, with: event) { return hit }
        }
        return nil
    }

    private func activateTableCell(headerLine: Int, row: Int32, col: Int) {
        // If the underlying TextKit gesture focused/revealed the source first,
        // ending that edit synchronously blurs the engine and restores the grid.
        // focusTableCell retries on the next main turn against the rebuilt rows.
        if textView.isFirstResponder {
            textView.resignFirstResponder()
        } else if engineFocused, let engine {
            engineFocused = false
            queueDamage(engine.blur())
            flushPendingDamage()
        }
        focusTableCell(headerLine: headerLine, row: row, col: col)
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

    private func externalLinkTapAction(at point: CGPoint) -> (() -> Void)? {
        guard let position = textView.closestPosition(to: point) else { return nil }
        let offset = textView.offset(from: textView.beginningOfDocument, to: position)
        let storage = self.storage
        for index in [offset, offset - 1] where index >= 0 && index < storage.length {
            guard
                let url = storage.attribute(.futoURLTarget, at: index, effectiveRange: nil)
                    as? String
            else { continue }
            return { [weak self] in self?.openExternalURL(url) }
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
        quoteDepthByLine = Dictionary(
            uniqueKeysWithValues: quoteDepthByLine.compactMap { key, value in
                remap(key).map { ($0, value) }
            })
        codePositionByLine = Dictionary(
            uniqueKeysWithValues: codePositionByLine.compactMap { key, value in
                remap(key).map { ($0, value) }
            })
        codeLabelsByLine = Dictionary(
            uniqueKeysWithValues: codeLabelsByLine.compactMap { key, value in
                remap(key).map { ($0, value) }
            })
        inlineCodeRangesByLine = Dictionary(
            uniqueKeysWithValues: inlineCodeRangesByLine.compactMap { key, value in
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
        let inlineCodeRanges = render.spans.compactMap { span -> NSRange? in
            guard span.styles.contains(where: {
                if case .inlineCode = $0 { return true }
                return false
            }) else { return nil }
            return clampedRange(
                start: Int(span.start), end: Int(span.end), within: lineRange)
        }
        inlineCodeRangesByLine[line] = inlineCodeRanges.isEmpty ? nil : inlineCodeRanges
        if let label = render.widgets.compactMap({ widget -> String? in
            if case .codeLangLabel(let label) = widget.kind { return label }
            return nil
        }).first {
            codeLabelsByLine[line + 1] = label
        }

        // The engine emits one TableData payload on TableFirst; derive visual
        // continuation rows from that payload. No source/pipe parsing here.
        let tableRow = prepareTableRow(line: line, render: render)
        let isTableLine = tableRow != nil
        if isTableLine { tableLines.insert(line) } else { tableLines.remove(line) }

        // 1. Line-style base attributes.
        var baseFont = EditorFont.body()
        var baseColor = EditorPalette.text
        let para = NSMutableParagraphStyle()
        para.lineSpacing = 0
        para.paragraphSpacing = 0
        var isHeading = false
        var headingLevel: Int?
        var isCodeBlock = false
        var isList = false
        var isQuote = false
        var quoteDepth = 0
        for style in render.lineStyles {
            switch style {
            case .heading(let level):
                isHeading = true
                headingLevel = Int(level)
                baseFont = EditorFont.heading(Int(level))
                if level >= 5 { baseColor = UIColor.secondaryLabel }
            case .codeBlock(let pos):
                isCodeBlock = true
                baseFont = EditorFont.mono()
                codePositionByLine[line] = pos
            case .quote(let depth):
                isQuote = true
                quoteDepth = Int(depth)
                let indent = CGFloat(depth) * 16
                para.firstLineHeadIndent = indent
                para.headIndent = indent
                baseColor = EditorPalette.quoteText
            case .list(let indentLevel):
                isList = true
                let indent = CGFloat(indentLevel) * 20
                para.firstLineHeadIndent = indent
                para.headIndent = 0
            }
        }
        quoteDepthByLine[line] = quoteDepth > 0 ? quoteDepth : nil
        if !isCodeBlock { codePositionByLine[line] = nil }
        let isRuleLine = render.widgets.contains {
            if case .hr = $0.kind { return true }
            return false
        }
        if isHeading {
            // CM6 heading lines have an explicit font-size × line-height and
            // no CSS margins. Blank source lines provide all inter-block gap.
            para.paragraphSpacingBefore = 0
            para.paragraphSpacing = 0
        }
        if isQuote {
            para.paragraphSpacing = 0
        }
        if isList {
            para.lineSpacing = 0
            para.paragraphSpacing = 0
        }
        if isCodeBlock {
            para.lineSpacing = 0
            para.paragraphSpacing = 0
            if let position = codePositionByLine[line] {
                switch position {
                case .single, .first, .middle, .last:
                    para.firstLineHeadIndent = 24
                    para.headIndent = 24
                    para.tailIndent = -24
                    if position == .single || position == .first {
                        para.paragraphSpacingBefore = 24
                    }
                    if position == .single || position == .last {
                        para.paragraphSpacing = 24
                    }
                case .openingFence, .closingFence:
                    baseFont = EditorFont.concealed()
                    para.minimumLineHeight = 0.01
                    para.maximumLineHeight = 0.01
                }
            }
        }
        if isRuleLine {
            para.paragraphSpacingBefore = EditorSpacing.ruleBefore
            para.paragraphSpacing = EditorSpacing.ruleAfter
        }
        // Match CM6's explicit per-line CSS metrics. Blank source lines—not
        // invented paragraph margins—provide inter-block whitespace.
        if let headingLevel {
            let lineHeight = EditorFont.headingLineHeight(headingLevel)
            para.minimumLineHeight = lineHeight
            // CSS lets the 28px Barlow H1 glyph overflow its 30.8px line box.
            // TextKit clips that glyph completely when the same maximum is
            // imposed, so H1 keeps the CSS minimum without a clipping cap.
            para.maximumLineHeight = headingLevel == 1 ? 0 : lineHeight
        } else if let tableRow {
            para.minimumLineHeight =
                tableRow.kind == .separator
                ? Self.tableSeparatorHeight : Self.tableRowHeight
            para.maximumLineHeight = para.minimumLineHeight
            para.lineSpacing = 0
            para.paragraphSpacing = 0
        } else if isCodeBlock {
            let position = codePositionByLine[line]
            if position != .openingFence && position != .closingFence {
                para.minimumLineHeight = EditorSpacing.codeLineHeight
                para.maximumLineHeight = EditorSpacing.codeLineHeight
            }
        } else if let imageHeight = imageHeight(for: render) {
            let lineHeight = max(EditorSpacing.bodyLineHeight, imageHeight)
            para.minimumLineHeight = lineHeight
            para.maximumLineHeight = lineHeight
        } else {
            let lineHeight = lineRange.length == 0
                ? EditorSpacing.blankLineHeight : EditorSpacing.bodyLineHeight
            para.minimumLineHeight = lineHeight
            para.maximumLineHeight = lineHeight
        }

        let base: [NSAttributedString.Key: Any] = [
            .font: baseFont,
            .foregroundColor: baseColor,
            .paragraphStyle: para,
            .obliqueness: isQuote ? 0.2 : 0,
        ]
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
                    // Barlow has no bundled italic face. WebKit synthesizes
                    // CSS italics; TextKit's obliqueness preserves Barlow's
                    // exact weight and metrics while producing the same slant.
                    attrs[.obliqueness] = 0.2
                case .strikethrough:
                    attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
                case .inlineCode:
                    font = EditorFont.mono()
                    attrs[.foregroundColor] = EditorPalette.accent
                case .wikilink(let broken):
                    attrs[.foregroundColor] =
                        broken ? EditorPalette.brokenWikilink : EditorPalette.accent
                    attrs[.underlineStyle] =
                        NSUnderlineStyle.single.union(.patternDash).rawValue
                    attrs[.underlineColor] = EditorPalette.accent.withAlphaComponent(0.35)
                case .link, .autolink:
                    attrs[.foregroundColor] = EditorPalette.accent
                    attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
                case .tag:
                    attrs[.foregroundColor] = EditorPalette.accent
                case .headingMarker, .emphasisMarker, .strongMarker,
                    .strikethroughMarker, .codeMarker, .inlineMarker, .quoteMarker:
                    // Revealed markers render dimmed (concealment below wins
                    // when the marker is hidden).
                    attrs[.foregroundColor] = EditorPalette.marker
                    attrs[.obliqueness] = 0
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
            if let url = span.attrs.first(where: { $0.key == "data-url" })?.value {
                attrs[.futoURLTarget] = url
            }
            storage.addAttributes(attrs, range: range)
        }

        // Token boundaries come from the shared Rust syntax highlighter;
        // TextKit contributes only the theme-aware Atom One palette.
        for token in render.syntaxSpans {
            guard
                let range = clampedRange(
                    start: Int(token.start), end: Int(token.end), within: lineRange)
            else { continue }
            storage.addAttributes(
                [
                    .foregroundColor: EditorPalette.syntax(token.`class`),
                    .futoSyntaxClass: syntaxClassName(token.`class`),
                ],
                range: range)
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
            if case .bullet(let depth) = widget.kind, depth > 0, range.length > 0 {
                storage.addAttribute(
                    .kern, value: 8,
                    range: NSRange(location: NSMaxRange(range) - 1, length: 1))
            }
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
            let header = TableOverlayRow(
                table: table, cells: table.headers, kind: .header,
                headerLine: line, row: -1)
            tableRowsByLine[line] = header
            tableRowsByLine[line + 1] = TableOverlayRow(
                table: table, cells: [], kind: .separator,
                headerLine: line, row: -1)
            for (index, cells) in table.rows.enumerated() {
                tableRowsByLine[line + 2 + index] = TableOverlayRow(
                    table: table, cells: cells, kind: .body,
                    headerLine: line, row: Int32(index))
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
        for line in visible
        where widgetsByLine[line] != nil || tableRowsByLine[line] != nil
            || quoteDepthByLine[line] != nil || codePositionByLine[line] != nil
            || inlineCodeRangesByLine[line] != nil
        {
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
        let lineHeight = max(EditorSpacing.bodyLineHeight, 1)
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
        var views: [UIView] = []
        if let inlineRanges = inlineCodeRangesByLine[line] {
            for docRange in inlineRanges {
                guard let range = textRange(for: docRange, in: tcm) else { continue }
                tlm.ensureLayout(for: range)
                tlm.enumerateTextSegments(in: range, type: .standard, options: []) {
                    _, segmentRect, _, _ in
                    var rect = segmentRect
                    rect.origin.x += inset.left - 6
                    rect.origin.y += inset.top - 2
                    rect.size.width += 12
                    rect.size.height += 4
                    let background = UIView(frame: rect)
                    background.backgroundColor = EditorPalette.inlineCodeBackground
                    background.accessibilityIdentifier = "futo-inline-code-background"
                    background.accessibilityElementsHidden = true
                    background.isUserInteractionEnabled = false
                    background.layer.cornerRadius = 4
                    background.tag = -1
                    textView.addSubview(background)
                    textView.sendSubviewToBack(background)
                    views.append(background)
                    return true
                }
            }
        }
        if let position = codePositionByLine[line],
            position != .openingFence, position != .closingFence
        {
            var codeRect: CGRect?
            if let range = textRange(for: lineRange, in: tcm) {
                tlm.ensureLayout(for: range)
                codeRect = textSegmentUnionRect(textRange: range, tlm: tlm)
            }
            if codeRect == nil,
                let textPosition = textView.position(
                    from: textView.beginningOfDocument, offset: lineRange.location)
            {
                codeRect = textView.caretRect(for: textPosition)
            }
            if var rect = codeRect {
                let topPadding: CGFloat =
                    position == .single || position == .first ? 24 : 0
                let bottomPadding: CGFloat =
                    position == .single || position == .last ? 24 : 0
                rect.origin.x = inset.left
                rect.origin.y += inset.top - topPadding
                rect.size.width = max(1, textView.bounds.width - inset.left - inset.right)
                rect.size.height = max(
                    EditorFont.mono().lineHeight, rect.height) + topPadding + bottomPadding

                let background = UIView(frame: rect)
                background.backgroundColor = EditorPalette.codeBlockBackground
                background.accessibilityIdentifier = "futo-code-background"
                background.accessibilityElementsHidden = true
                background.isUserInteractionEnabled = false
                background.layer.cornerRadius = 6
                background.tag = -1
                background.layer.maskedCorners = {
                    switch position {
                    case .single:
                        return [
                            .layerMinXMinYCorner, .layerMaxXMinYCorner,
                            .layerMinXMaxYCorner, .layerMaxXMaxYCorner,
                        ]
                    case .first:
                        return [.layerMinXMinYCorner, .layerMaxXMinYCorner]
                    case .last:
                        return [.layerMinXMaxYCorner, .layerMaxXMaxYCorner]
                    default:
                        return []
                    }
                }()
                textView.addSubview(background)
                textView.sendSubviewToBack(background)
                views.append(background)

                if (position == .single || position == .first),
                    let language = codeLabelsByLine[line], !language.isEmpty
                {
                    let label = UILabel()
                    label.text = language
                    label.font = EditorFont.semibold(size: 14)
                    label.textColor = EditorPalette.marker
                    label.accessibilityIdentifier = "futo-code-language-label"
                    label.accessibilityElementsHidden = true
                    label.isUserInteractionEnabled = false
                    label.tag = -1
                    label.sizeToFit()
                    label.frame.origin = CGPoint(
                        x: rect.maxX - 20 - label.frame.width,
                        y: rect.minY + max(2, (topPadding - label.frame.height) / 2))
                    textView.addSubview(label)
                    views.append(label)
                }
            }
        }
        if let depth = quoteDepthByLine[line], depth > 0 {
            var quoteRect: CGRect?
            if let range = textRange(for: lineRange, in: tcm) {
                tlm.ensureLayout(for: range)
                quoteRect = widgetAnchorRect(
                    docRange: lineRange, textRange: range, tlm: tlm)
            }
            if quoteRect == nil,
                let position = textView.position(
                    from: textView.beginningOfDocument, offset: lineRange.location)
            {
                quoteRect = textView.caretRect(for: position)
            }
            if var rect = quoteRect {
                rect.origin.y += inset.top
                for level in 0..<depth {
                    let bar = UIView(
                        frame: CGRect(
                            x: inset.left + CGFloat(level) * 16 + 4,
                            y: rect.minY,
                            width: 2,
                            height: max(rect.height, EditorFont.body().lineHeight)))
                    bar.backgroundColor = EditorPalette.accent
                    bar.accessibilityIdentifier = "futo-quote-bar"
                    bar.accessibilityElementsHidden = true
                    bar.isUserInteractionEnabled = false
                    bar.tag = -1
                    textView.addSubview(bar)
                    views.append(bar)
                }
            }
        }
        guard let widgets = widgetsByLine[line] else {
            if !views.isEmpty { overlaysByLine[line] = views }
            return
        }
        for (index, widget) in widgets.enumerated() {
            if case .codeLangLabel = widget.kind { continue }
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

    private func textSegmentUnionRect(
        textRange: NSTextRange, tlm: NSTextLayoutManager
    ) -> CGRect? {
        var frame: CGRect?
        tlm.enumerateTextSegments(in: textRange, type: .standard, options: []) {
            _, rect, _, _ in
            frame = frame.map { $0.union(rect) } ?? rect
            return true
        }
        return frame
    }

    private func overlayView(for kind: WidgetKind, at rect: CGRect) -> UIView? {
        switch kind {
        case .bullet, .number, .wikilinkDisplay, .codeLangLabel:
            let label = UILabel()
            label.text = widgetDisplayText(kind)
            switch kind {
            case .bullet(let depth):
                label.text = widgetDisplayText(kind) + " "
                label.accessibilityIdentifier = "futo-bullet-widget"
                label.font = depth > 0
                    ? UIFont.systemFont(ofSize: 14) : EditorFont.body()
                label.textColor = EditorPalette.marker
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
        let columnWidths = tableColumnWidths(for: row.table, viewportWidth: width)
        let contentWidth = columnWidths.reduce(0, +)
        let view = HorizontalTableScrollView(
            frame: CGRect(x: rect.minX, y: rect.minY, width: width, height: height),
            headerLine: row.headerLine)
        view.contentSize = CGSize(width: contentWidth, height: height)
        view.showsHorizontalScrollIndicator = contentWidth > width
        view.setSynchronizedOffset(tableHorizontalOffsets[row.headerLine] ?? 0)
        view.onHorizontalOffsetChange = { [weak self, weak view] offset in
            guard let self, let view else { return }
            self.synchronizeTableOffset(
                headerLine: row.headerLine, offset: offset, source: view)
        }
        view.accessibilityIdentifier = "futo-table-row"
        view.isAccessibilityElement = false
        // Reading mode exposes one engine-derived semantic node per row; its
        // activation focuses these native fields without duplicating them in
        // VoiceOver's traversal.
        view.accessibilityElementsHidden = true
        if row.kind == .separator {
            let rule = UIView(frame: CGRect(x: 0, y: height / 2, width: contentWidth, height: 1))
            rule.backgroundColor = EditorPalette.hrLine
            view.addSubview(rule)
            return view
        }

        let columns = max(1, row.table.headers.count)
        var columnX: CGFloat = 0
        for column in 0..<columns {
            let columnWidth = columnWidths[column]
            let value = row.cells.indices.contains(column) ? row.cells[column] : ""
            let field = TableCellTextField(
                frame: CGRect(
                    x: columnX, y: 0,
                    width: columnWidth, height: height),
                text: value,
                headerLine: row.headerLine,
                row: row.row,
                column: column,
                rowCount: row.table.rows.count,
                columnCount: columns)
            field.font = row.kind == .header ? EditorFont.tableHeader() : EditorFont.tableBody()
            field.textColor = EditorPalette.text
            field.tintColor = EditorPalette.accent
            field.backgroundColor =
                row.kind == .header
                ? UIColor.secondarySystemBackground
                : (row.row % 2 == 1
                    ? UIColor.tertiarySystemFill.withAlphaComponent(0.18) : .clear)
            field.layer.borderColor = UIColor.separator.cgColor
            field.layer.borderWidth = 0.5
            field.returnKeyType = .next
            field.accessibilityIdentifier =
                "futo-table-cell-\(row.headerLine)-\(row.row)-\(column)"
            field.accessibilityLabel =
                row.row == -1
                ? "Table header, column \(column + 1)"
                : "Table row \(Int(row.row) + 1), column \(column + 1)"
            switch row.table.alignments.indices.contains(column)
                ? row.table.alignments[column] : .left
            {
            case .left: field.textAlignment = .left
            case .center: field.textAlignment = .center
            case .right: field.textAlignment = .right
            }
            field.onCommit = { [weak self] field in
                _ = self?.commitTableCellForTesting(
                    headerLine: field.headerLine, row: field.tableRow,
                    col: field.tableColumn, text: field.text ?? "")
            }
            field.onTab = { [weak self] field, backward in
                self?.moveTableCell(field, delta: backward ? -1 : 1)
            }
            field.onReturn = { [weak self] field in self?.returnFromTableCell(field) }
            field.onEscape = { [weak self] field in self?.escapeTableCell(field) }
            field.onVertical = { [weak self] field, delta in
                self?.moveTableCellVertically(field, delta: delta)
            }
            view.addSubview(field)
            columnX += columnWidth
        }
        return view
    }

    private func tableColumnWidths(for table: TableData, viewportWidth: CGFloat) -> [CGFloat] {
        let columns = max(1, table.headers.count)
        var widths = Array(repeating: CGFloat(80), count: columns)
        func consider(_ cells: [String], font: UIFont) {
            for column in 0..<columns {
                let value = cells.indices.contains(column) ? cells[column] : ""
                let measured = (value as NSString).size(withAttributes: [.font: font]).width + 28
                widths[column] = max(widths[column], ceil(measured))
            }
        }
        consider(table.headers, font: EditorFont.tableHeader())
        for row in table.rows { consider(row, font: EditorFont.tableBody()) }
        let total = widths.reduce(0, +)
        if total < viewportWidth {
            let extra = (viewportWidth - total) / CGFloat(columns)
            widths = widths.map { $0 + extra }
        }
        return widths
    }

    private func tableScrollViews(headerLine: Int?) -> [HorizontalTableScrollView] {
        overlaysByLine.values.flatMap { $0 }
            .compactMap { $0 as? HorizontalTableScrollView }
            .filter { headerLine == nil || $0.headerLine == headerLine }
    }

    private func synchronizeTableOffset(
        headerLine: Int, offset: CGFloat, source: HorizontalTableScrollView?
    ) {
        let maximum = tableScrollViews(headerLine: headerLine)
            .map { max(0, $0.contentSize.width - $0.bounds.width) }
            .max() ?? 0
        let clamped = min(maximum, max(0, offset))
        tableHorizontalOffsets[headerLine] = clamped
        for view in tableScrollViews(headerLine: headerLine) where view !== source {
            view.setSynchronizedOffset(clamped)
        }
    }

    private func moveTableCell(_ field: TableCellTextField, delta: Int) {
        _ = field.commitIfNeeded()
        var row = Int(field.tableRow)
        var col = field.tableColumn + delta
        if col >= field.columnCount {
            col = 0
            row += 1
        } else if col < 0 {
            col = field.columnCount - 1
            row -= 1
        }
        if row >= field.rowCount {
            guard appendTableRow(headerLine: field.headerLine) else { return }
            row = field.rowCount
            col = 0
        }
        if row < -1 {
            row = -1
            col = 0
        }
        focusTableCell(headerLine: field.headerLine, row: Int32(row), col: col)
    }

    private func moveTableCellVertically(_ field: TableCellTextField, delta: Int) {
        guard let selection = field.selectedTextRange else { return }
        let caret = field.offset(from: field.beginningOfDocument, to: selection.start)
        let length = (field.text ?? "").utf16.count
        guard (delta < 0 && caret == 0) || (delta > 0 && caret == length) else { return }
        let next = min(max(Int(field.tableRow) + delta, -1), field.rowCount - 1)
        guard next != Int(field.tableRow) else { return }
        _ = field.commitIfNeeded()
        focusTableCell(
            headerLine: field.headerLine, row: Int32(next), col: field.tableColumn)
    }

    private func returnFromTableCell(_ field: TableCellTextField) {
        _ = field.commitIfNeeded()
        let newRow = max(0, Int(field.tableRow) + 1)
        guard insertTableRowForTesting(headerLine: field.headerLine, index: newRow) else { return }
        focusTableCell(
            headerLine: field.headerLine, row: Int32(newRow), col: field.tableColumn)
    }

    private func escapeTableCell(_ field: TableCellTextField) {
        _ = field.commitIfNeeded()
        let lastLine = field.headerLine + 1 + field.rowCount
        let caret = NSMaxRange(nsRange(ofLine: lastLine))
        textView.selectedRange = NSRange(location: caret, length: 0)
        textView.becomeFirstResponder()
    }

    private func focusTableCell(headerLine: Int, row: Int32, col: Int) {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.rebuildVisibleOverlays()
            let target = self.overlaysByLine.values
                .flatMap { $0 }
                .flatMap(\.subviews)
                .compactMap { $0 as? TableCellTextField }
                .first {
                    $0.headerLine == headerLine && $0.tableRow == row
                        && $0.tableColumn == col
                }
            if let target {
                target.becomeFirstResponder()
                target.selectedTextRange = target.textRange(
                    from: target.beginningOfDocument, to: target.endOfDocument)
            }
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
            } else if let tableRow = tableRowsByLine[line], tableRow.kind != .separator {
                element.accessibilityTraits = .button
                element.accessibilityHint = "Double tap to edit this table row."
                element.onActivate = { [weak self] in
                    guard let self else { return false }
                    self.focusTableCell(
                        headerLine: tableRow.headerLine, row: tableRow.row, col: 0)
                    return true
                }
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
        guard textView.markedTextRange == nil, let engine else {
            return true
        }
        if text.isEmpty {
            let selection = textView.selectedRange
            queueDamage(
                engine.setSelection(
                    anchor: UInt64(selection.location),
                    head: UInt64(selection.location + selection.length)))
            engineFocused = true
            let plan = engine.command(cmd: .backspace)
            guard !plan.replacements.isEmpty else { return true }
            applyPlan(plan)
            return false
        }
        guard text == "\n" else { return true }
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
        applyPendingOrderedRenumberIfPossible()
        flushPendingDamage()
        refreshWikilinkCompletions()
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
        hideWikilinkCompletions()
        queueDamage(engine.blur())
        flushPendingDamage()
        refreshAccessibilityElements()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        scheduleOverlayReposition()
        positionWikilinkCompletionView()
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
        case .pickImage(let source):
            ImagePicker.present(source: source) { [weak self] data, ext in
                guard let self, let data else { return }
                Task { @MainActor in
                    guard let filename = await VaultImages.save(
                        data: data, preferredExtension: ext)
                    else { return }
                    self.insertImage(filename: filename)
                }
            }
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
    var onOpenURL: ((String) -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let core = context.coordinator.core
        EditorHost.shared.nativeCore = core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.onOpenURL = onOpenURL
        core.setTheme(theme)
        core.setNoteIds(noteIds)
        core.setContent(content)
        if autoFocus {
            // Raise the keyboard once the view is in the hierarchy.
            DispatchQueue.main.async { core.textView.becomeFirstResponder() }
        }
        return core.textView
    }

    static func dismantleUIView(_ uiView: UITextView, coordinator: Coordinator) {
        if EditorHost.shared.nativeCore === coordinator.core {
            EditorHost.shared.nativeCore = nil
        }
    }

    func updateUIView(_ uiView: UITextView, context: Context) {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.onOpenURL = onOpenURL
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
