import SwiftUI
import UIKit

// ═══════════════════════════════════════════════════════════════════════════
//  EditorTextKitView — native TextKit 2 markdown editor (POC, plan
//  docs/plan/ios-textkit2-editor-poc.md §3 D1/D5, milestone P2).
//
//  P2 scope: READ-ONLY render. The text view shows the raw markdown source
//  and the shared Rust engine (`EditorEngine`, futo-notes-ffi) decides every
//  decoration: styled spans, line styles, widget substitutions, and concealed
//  marker ranges. Swift applies exactly what the engine computes as
//  NSAttributedString attributes — no markdown semantics live here (that is
//  the "thin layer" claim the POC exists to test).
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
// Stamped on every styled run so the layer-2 conformance harness (and the P3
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
// the payload P3's dev URL scheme (futonotes-dev://dump-editor-state) will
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
final class TextKitEditorCore {
    let textView: UITextView

    private(set) var engine: EditorEngine?
    private(set) var currentContent = ""
    /// UTF-16 offsets of every document line start in `currentContent`
    /// (engine line convention: split on "\n"; trailing newline yields a
    /// final empty line). Static in P2 — content only changes via setContent.
    private var lineStartOffsets: [Int] = [0]
    private var sourceText: NSString = ""
    /// Widgets applied per line (kind payloads drive overlay glyphs and the
    /// dump's display-text composition; zero-length widget ranges can't be
    /// stamped as storage attributes, so this table is authoritative).
    private var widgetsByLine: [Int: [WidgetAt]] = [:]
    /// Lines rendered as raw monospace source because they belong to a table
    /// region (plan §5: no table layout in the POC adapter).
    private var tableLines: Set<Int> = []
    private var widgetOverlays: [UIView] = []

    /// P3 wiring points — plumbed through EditorTextKitView, unused while P2
    /// is read-only.
    var onChange: ((String) -> Void)?
    var onOpenNote: ((String) -> Void)?

    init() {
        // TextKit 2 explicitly (plan D5): the designated TextKit 2 UITextView
        // initializer. NEVER read `textView.layoutManager` — that one access
        // silently downgrades the whole view to TextKit 1.
        textView = UITextView(usingTextLayoutManager: true)
        textView.isEditable = false  // P2 read-only; P3 wires the editing loop
        textView.isSelectable = true
        textView.smartQuotesType = .no  // plan D5 input traps: smart quotes
        textView.smartDashesType = .no  // and dashes corrupt markdown syntax
        textView.backgroundColor = .clear
        textView.textContainerInset = UIEdgeInsets(top: 12, left: 8, bottom: 12, right: 8)
        textView.adjustsFontForContentSizeCategory = false
        assert(
            textView.textLayoutManager != nil,
            "TextKit 2 downgraded to TextKit 1 — some code touched a TextKit 1 API (plan D5)")
    }

    /// The TextKit 2 text storage, reached through the content manager (never
    /// via any TextKit 1 accessor).
    private var storage: NSTextStorage {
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
    /// full-document pass is the initial-load exception to the damage rule;
    /// P3 calls `applyStyles(lines:)` per damage instead.
    func setContent(_ markdown: String) {
        currentContent = markdown
        sourceText = markdown as NSString
        lineStartOffsets = Self.lineStarts(of: sourceText)
        widgetsByLine = [:]
        tableLines = []
        let engine = EditorEngine(markdown: markdown)
        self.engine = engine
        storage.setAttributedString(NSAttributedString(string: markdown))
        applyStyles(lines: 0..<Int(engine.lineCount()))
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during style pass")
    }

    // ── Styling ──

    /// Apply the engine's `lineDecor` to the storage for `lines` (half-open
    /// document line range). Idempotent per line: the pass resets the line's
    /// attributes from scratch, so P3 can call it for damaged lines only.
    func applyStyles(lines: Range<Int>) {
        guard let engine else { return }
        let lineCount = Int(engine.lineCount())
        let storage = self.storage
        storage.beginEditing()
        for line in lines where line >= 0 && line < lineCount {
            applyLine(line, render: engine.lineDecor(line: UInt32(line)), storage: storage)
        }
        storage.endEditing()
        rebuildWidgetOverlays()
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
        // metrics) but paint them clear; `rebuildWidgetOverlays` draws the
        // widget glyph over the vacated space. Display-only — the storage
        // text stays the raw markdown.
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
    // P2 renders widget glyphs as lightweight non-interactive subviews placed
    // at the (clear-painted) source range's layout frame. Subviews of the
    // text view live in content coordinates, so they scroll with the text.

    private func rebuildWidgetOverlays() {
        for overlay in widgetOverlays {
            overlay.removeFromSuperview()
        }
        widgetOverlays = []
        guard let tlm = textView.textLayoutManager,
            let tcm = tlm.textContentManager as? NSTextContentStorage
        else { return }
        tlm.ensureLayout(for: tlm.documentRange)
        let inset = textView.textContainerInset

        for (line, widgets) in widgetsByLine.sorted(by: { $0.key < $1.key }) {
            guard !tableLines.contains(line) else { continue }
            let lineRange = nsRange(ofLine: line)
            for widget in widgets {
                let docRange = NSRange(
                    location: lineRange.location + Int(widget.start),
                    length: max(0, Int(widget.end) - Int(widget.start)))
                guard let textRange = textRange(for: docRange, in: tcm) else { continue }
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
                    view.isUserInteractionEnabled = false  // P2: display-only
                    textView.addSubview(view)
                    widgetOverlays.append(view)
                }
            }
        }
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
        textView.layoutIfNeeded()
        textView.textLayoutManager?.ensureLayout(
            for: textView.textLayoutManager!.documentRange)
        assert(textView.textLayoutManager != nil, "TextKit 2 downgraded during layout")
    }

    // ── semanticDump ──

    /// Ground truth for the layer-2 harness: per document line, the visible
    /// text (concealed runs excluded, widget display text substituted),
    /// styled runs, concealed ranges (both read back from the storage's
    /// stamped attributes), and widget positions. See `LineSemantics`.
    func semanticDump() -> [LineSemantics] {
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
    /// P3: focus + raise keyboard on open. Unused while P2 is read-only.
    var autoFocus: Bool = false
    /// P3: content-change callback. Plumbed but never fired in P2.
    let onChange: (String) -> Void
    /// P4: resolved-wikilink tap. Plumbed but never fired in P2.
    var onOpenNote: ((String) -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.setTheme(theme)
        core.setContent(content)
        return core.textView
    }

    func updateUIView(_ uiView: UITextView, context: Context) {
        let core = context.coordinator.core
        core.onChange = onChange
        core.onOpenNote = onOpenNote
        core.setTheme(theme)
        // Full reload on external content change (initial disk read, live-sync
        // adopt). P2 read-only: every change is a load, so the full-document
        // style pass is the sanctioned initial-load exception.
        if core.currentContent != content {
            core.setContent(content)
        }
    }

    @MainActor
    final class Coordinator {
        let core = TextKitEditorCore()
    }
}
