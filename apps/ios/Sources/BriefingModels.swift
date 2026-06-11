import Foundation

enum BriefingTextMetrics {
    static let tokenCountSource = "estimated (~4 chars/token; SDK lacks tokenCount(for:))"

    static func estimatedTokenCount(_ text: String) -> Int {
        max(1, Int(ceil(Double(text.count) / 4.0)))
    }

    static func removingLongWhitespaceFreeRuns(_ text: String, maxRunLength: Int = 100) -> String {
        var out = ""
        out.reserveCapacity(text.count)
        var run = ""

        func flushRun() {
            if !run.isEmpty {
                if run.count <= maxRunLength {
                    out += run
                }
                run.removeAll(keepingCapacity: true)
            }
        }

        for char in text {
            if char.isWhitespace {
                flushRun()
                out.append(char)
            } else {
                run.append(char)
            }
        }
        flushRun()
        return out
    }

    static func truncateToEstimatedTokenBudget(
        _ text: String,
        instructions: String,
        maxPromptTokens: Int
    ) -> String {
        let instructionTokens = estimatedTokenCount(instructions)
        let budget = max(1, maxPromptTokens - instructionTokens)
        let maxCharacters = budget * 4
        guard text.count > maxCharacters else { return text }
        return String(text.prefix(maxCharacters))
    }
}

struct BriefingProgress: Equatable {
    var stage: String
    var detail: String
    var completed: Int
    var total: Int
    var indeterminate: Bool

    static let idle = BriefingProgress(
        stage: "Ready",
        detail: "Generate a daily briefing from recent notes.",
        completed: 0,
        total: 0,
        indeterminate: false
    )
}

struct BriefingDistillation: Codable, Equatable, Sendable {
    var note_type: String
    var one_line_summary: String
    var people: [String]
    var organizations: [String]
    var dates_mentioned: [String]
    var action_items: [String]
    var decisions: [String]
    var open_questions: [String]
}

struct BriefingDistillationCache: Codable, Sendable {
    var version: Int
    var noteId: String
    var title: String
    var contentHash: String
    var distillation: BriefingDistillation
}

struct BriefingDistillationNoteStats: Codable, Identifiable, Sendable {
    var id: String { noteId }
    var noteId: String
    var title: String
    var status: String
    var promptTokens: Int
    var outputTokens: Int
    var wallMs: Int
    var effectiveTokensPerSecond: Double?
    var error: String?
}

struct BriefingStageTiming: Codable, Identifiable, Sendable {
    var id: String { name }
    var name: String
    var wallMs: Int
}

struct BriefingEnvironmentStats: Codable, Sendable {
    var foregroundState: String
    var thermalStateStart: String
    var thermalStateEnd: String
    var batteryLevelStart: String
    var batteryLevelEnd: String
    var batteryStateStart: String
    var batteryStateEnd: String
    var iOSVersion: String
    var deviceModel: String
}

struct BriefingRunStats: Codable, Sendable {
    var startedAt: Date
    var finishedAt: Date?
    var modelAvailability: String
    var generationSource: String
    var tokenCountSource: String
    var selectedNotes: Int
    var distilledNotes: Int
    var skippedCached: Int
    var failedDistillations: Int
    var notesIncludedInC2: Int
    var digestPromptTokens: Int
    var digestOutputTokens: Int
    var digestWallMs: Int
    var digestEffectiveTokensPerSecond: Double?
    var stageTimings: [BriefingStageTiming]
    var distillationStats: [BriefingDistillationNoteStats]
    var verificationFlags: [String]
    var outputNoteId: String?
    var environment: BriefingEnvironmentStats
    var error: String?
    var canceled: Bool
    /// The user's briefing style description, when one was set (nil = default
    /// chief-of-staff brief). Optional so older persisted runs still decode.
    var customStyle: String?

    var totalWallMs: Int {
        guard let finishedAt else { return 0 }
        return Int(finishedAt.timeIntervalSince(startedAt) * 1000)
    }
}

struct BriefingSelectedNote: Sendable {
    var id: String
    var title: String
    var modified: Date
    var content: String
}

struct BriefingC2Item: Sendable {
    var note: BriefingSelectedNote
    var distillation: BriefingDistillation
    /// True when the distillation came from the heuristic fallback rather than
    /// the model. Heuristic distillations quote note lines VERBATIM, so they
    /// can carry content the digest guardrails reject — guardrail retries drop
    /// these items first.
    var heuristic: Bool = false
}

struct BriefingC2Result: Sendable {
    var bundle: String
    var included: [BriefingC2Item]
    var promptTokens: Int
}

enum BriefingSelection {
    static func recentNotes(
        from notes: [NoteItem],
        now: Date = Date(),
        days: Int = 21,
        limit: Int = 40
    ) -> [NoteItem] {
        let cutoff = Calendar.current.date(byAdding: .day, value: -days, to: now) ?? now
        return notes
            .filter { $0.modified >= cutoff }
            .filter { !isGeneratedBriefingId($0.id) }
            .sorted { lhs, rhs in
                if lhs.modified == rhs.modified { return lhs.id < rhs.id }
                return lhs.modified > rhs.modified
            }
            .prefix(limit)
            .map { $0 }
    }

    /// The whole Briefings/ folder is excluded from selection — it holds
    /// generated output (daily briefings, experiment comparisons). Feeding a
    /// generated briefing back in as an input note makes the next digest cite
    /// its own previous output instead of real notes.
    static func isGeneratedBriefingId(_ id: String) -> Bool {
        id.hasPrefix("Briefings/")
    }
}

enum BriefingC2Builder {
    /// Default budget keeps instructions + prompt + the 600-token digest
    /// response inside the model's 4,096-token window even when the ~4
    /// chars/token estimate undercounts (dense markdown runs ~3 chars/token).
    static func build(
        items: [BriefingC2Item],
        instructions: String,
        todayLine: String,
        maxPromptTokens: Int = 2_800
    ) -> BriefingC2Result {
        var lines: [String] = []
        var included: [BriefingC2Item] = []

        for item in items {
            let block = blockText(for: item)
            let candidate = (lines + [block]).joined(separator: "\n\n")
            let fullPrompt = todayLine + "\n\n" + candidate
            let tokens = BriefingTextMetrics.estimatedTokenCount(instructions + "\n" + fullPrompt)
            if tokens > maxPromptTokens {
                break
            }
            lines.append(block)
            included.append(item)
        }

        let bundle = lines.joined(separator: "\n\n")
        let promptTokens = BriefingTextMetrics.estimatedTokenCount(
            instructions + "\n" + todayLine + "\n\n" + bundle
        )
        return BriefingC2Result(bundle: bundle, included: included, promptTokens: promptTokens)
    }

    static func blockText(for item: BriefingC2Item) -> String {
        var lines = ["### \(item.note.title)"]
        let distillation = item.distillation
        appendScalar("type", distillation.note_type, to: &lines)
        appendScalar("summary", distillation.one_line_summary, to: &lines)
        appendList("people", distillation.people, to: &lines)
        appendList("organizations", distillation.organizations, to: &lines)
        appendList("dates_mentioned", distillation.dates_mentioned, to: &lines)
        appendBullets("open action_items", distillation.action_items, to: &lines)
        appendBullets("decisions", distillation.decisions, to: &lines)
        appendBullets("open_questions", distillation.open_questions, to: &lines)
        return lines.joined(separator: "\n")
    }

    private static func appendScalar(_ label: String, _ value: String, to lines: inout [String]) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lines.append("- \(label): \(trimmed)")
    }

    private static func appendList(_ label: String, _ values: [String], to lines: inout [String]) {
        let cleaned = values.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        guard !cleaned.isEmpty else { return }
        lines.append("- \(label): \(cleaned.joined(separator: ", "))")
    }

    private static func appendBullets(_ label: String, _ values: [String], to lines: inout [String]) {
        let cleaned = values.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        guard !cleaned.isEmpty else { return }
        lines.append("- \(label):")
        lines += cleaned.map { "  - \($0)" }
    }
}

/// Detects a digest the model left unfinished because it hit the response
/// token cap, and trims it back to the last complete sentence. Both signals
/// must agree before trimming: the estimated output size is near the cap AND
/// the tail ends mid-word/mid-sentence (no terminal punctuation). Lists that
/// legitimately end without periods stay untouched unless the output is also
/// at the cap.
enum BriefingDigestRepair {
    struct Result: Equatable {
        var text: String
        var truncated: Bool
    }

    static func repair(_ digest: String, responseTokenCap: Int) -> Result {
        let trimmed = digest.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return Result(text: trimmed, truncated: false) }

        let estimated = BriefingTextMetrics.estimatedTokenCount(trimmed)
        guard Double(estimated) >= 0.85 * Double(responseTokenCap) else {
            return Result(text: trimmed, truncated: false)
        }

        let terminal: Set<Character> = [".", "!", "?", ")", "]", "\"", "”", "’", "'", "*", "_", "…", "`"]
        guard let last = trimmed.last, !terminal.contains(last) else {
            return Result(text: trimmed, truncated: false)
        }

        // Cut back to the end of the last complete sentence; keep everything
        // if no sentence boundary exists (still flag so the note says why).
        let enders: Set<Character> = [".", "!", "?"]
        if let cutIndex = trimmed.lastIndex(where: { enders.contains($0) }) {
            let kept = String(trimmed[...cutIndex]).trimmingCharacters(in: .whitespacesAndNewlines)
            if !kept.isEmpty {
                return Result(text: kept, truncated: true)
            }
        }
        return Result(text: trimmed, truncated: true)
    }
}

enum BriefingVerifier {
    /// How many ungrounded-name flags before the briefing gets a visible
    /// caution banner. Custom briefing styles that mismatch the notes (e.g.
    /// "brief me on my D&D campaign" against dev notes) make the model invent
    /// entire storylines — the entity flags spike and the reader must be told.
    static let cautionThreshold = 3

    static func cautionBanner(for flags: [String]) -> String? {
        let suspect = flags.filter {
            $0.hasPrefix("Possible uncited entity") || $0.hasPrefix("Citation not in C2 bundle")
        }.count
        guard suspect >= cautionThreshold else { return nil }
        return "> ⚠️ \(suspect) names in this briefing could not be traced back to your notes — treat specifics with suspicion (see Verification flags below)."
    }

    static func verify(digest: String, included: [BriefingC2Item], c2Bundle: String) -> [String] {
        var flags = citationFlags(digest: digest, includedTitles: included.map { $0.note.title })
        flags += entityFlags(digest: digest, c2Bundle: c2Bundle)
        return flags
    }

    /// Citations are [[wikilinks]] (what the digest instructions ask for).
    /// When the model emits none and falls back to parentheses, only
    /// parentheticals that share a significant word with a real note title are
    /// treated as (mis)citations — ordinary asides like "(End of Week)" are
    /// not citations and must not be flagged. Fully hallucinated names are
    /// still caught by the entity check below.
    static func citationFlags(digest: String, includedTitles: [String]) -> [String] {
        let known = Set(includedTitles.map { normalized($0) })

        let wikilinks = regexMatches(pattern: #"\[\[([^\[\]\n]{1,120})\]\]"#, text: digest)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        if !wikilinks.isEmpty {
            return orderedUnique(wikilinks).compactMap { citation in
                let normalizedCitation = normalized(citation)
                guard !normalizedCitation.isEmpty else { return nil }
                if known.contains(normalizedCitation) { return nil }
                return "Citation not in C2 bundle: \(citation)"
            }
        }

        let titleWords = Set(includedTitles.flatMap { significantWords(in: $0) })
        return orderedUnique(parenthesizedPhrases(in: digest)).compactMap { phrase in
            let normalizedPhrase = normalized(phrase)
            guard !normalizedPhrase.isEmpty else { return nil }
            if known.contains(normalizedPhrase) { return nil }
            let words = significantWords(in: phrase)
            guard !words.isEmpty, !titleWords.isDisjoint(with: words) else { return nil }
            return "Citation not in C2 bundle: \(phrase)"
        }
    }

    /// Flags capitalized phrases in the digest that don't appear anywhere in
    /// the C2 bundle. Only mid-sentence phrases count: words that are
    /// capitalized because they open a sentence, bullet, or heading say
    /// nothing about entity drift and produced pure noise ("Ensure", "Given",
    /// "Three Things That Matter").
    private static func entityFlags(digest: String, c2Bundle: String) -> [String] {
        let knownText = normalized(c2Bundle)
        let candidates = midSentenceCapitalizedPhrases(in: digest)
        return candidates.compactMap { candidate in
            let normalizedCandidate = normalized(candidate)
            guard normalizedCandidate.count > 2 else { return nil }
            guard !knownText.contains(normalizedCandidate) else { return nil }
            return "Possible uncited entity absent from C2 bundle: \(candidate)"
        }
    }

    private static func parenthesizedPhrases(in text: String) -> [String] {
        regexMatches(pattern: #"\(([^()]{1,120})\)"#, text: text).flatMap { match in
            match.split(separator: ";").flatMap { part in
                part.split(separator: ",")
            }
        }
        .map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }
        .filter { !$0.isEmpty }
    }

    static func midSentenceCapitalizedPhrases(in text: String) -> [String] {
        let stop = Set([
            "I", "Today", "Daily", "Briefing", "Generated", "Apple", "Foundation", "Models",
            "Notes", "Next", "Blocked", "Action", "Actions", "June", "July", "August",
            "September", "October", "November", "December", "January", "February", "March",
            "April", "May", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday",
            "Saturday", "Sunday", "Day", "Week", "Month", "Year", "End", "Start",
            "Foundation Models", "Apple Foundation Models"
        ].map { normalized($0) })
        let pattern = #"\b(?:[A-Z][a-z0-9]+|[A-Z]{2,})(?:\s+(?:[A-Z][a-z0-9]+|[A-Z]{2,})){0,3}\b"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }

        var found: [String] = []
        for rawLine in text.split(separator: "\n", omittingEmptySubsequences: true) {
            let lineText = String(rawLine)
            // Headings are capitalized by construction, not because they name entities.
            if lineText.range(of: #"^\s{0,3}#{1,6}\s"#, options: .regularExpression) != nil {
                continue
            }
            // Strip markdown decoration so emphasis/citation markers don't sit
            // between a sentence start and its first word.
            var line = lineText
                .replacingOccurrences(of: "**", with: "")
                .replacingOccurrences(of: "__", with: "")
                .replacingOccurrences(of: "[[", with: " ")
                .replacingOccurrences(of: "]]", with: " ")
                .replacingOccurrences(of: "`", with: "")
            // A bullet's bold lead ("1. **Android Bugs and User Feedback:** …")
            // is a model-written topic label — structural, like a heading.
            // Drop everything through the lead colon before scanning.
            if line.range(of: #"^\s*(?:[-*+•]|\d+[.)])\s"#, options: .regularExpression) != nil,
               let colonRange = line.range(of: ":"),
               line.distance(from: line.startIndex, to: colonRange.lowerBound) <= 80 {
                line = String(line[colonRange.upperBound...])
            }

            let nsRange = NSRange(line.startIndex..<line.endIndex, in: line)
            for match in regex.matches(in: line, range: nsRange) {
                guard let swiftRange = Range(match.range, in: line) else { continue }
                guard !isSentenceInitial(line: line, matchStart: swiftRange.lowerBound) else { continue }
                let phrase = String(line[swiftRange]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !phrase.isEmpty, !stop.contains(normalized(phrase)) {
                    found.append(phrase)
                }
            }
        }
        return Array(Set(found)).sorted()
    }

    /// True when the phrase opens the line or directly follows a sentence end
    /// or list/heading marker — i.e. its capitalization is structural.
    private static func isSentenceInitial(line: String, matchStart: String.Index) -> Bool {
        let prefix = line[line.startIndex..<matchStart]
        let meaningful = prefix.reversed().drop { $0.isWhitespace }
        guard let lastChar = meaningful.first else { return true }
        if [".", "!", "?", ":", ";", "-", "*", "+", ">", "•", "—", "–", "(", "\"", "“", "‘"].contains(String(lastChar)) {
            return true
        }
        return false
    }

    private static func significantWords(in value: String) -> Set<String> {
        Set(normalized(value).split(separator: " ").map(String.init).filter { $0.count >= 4 })
    }

    private static func orderedUnique(_ values: [String]) -> [String] {
        var seen = Set<String>()
        return values.filter { seen.insert($0).inserted }
    }

    private static func regexMatches(pattern: String, text: String) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        let nsRange = NSRange(text.startIndex..<text.endIndex, in: text)
        return regex.matches(in: text, range: nsRange).compactMap { match in
            let range = match.numberOfRanges > 1 ? match.range(at: 1) : match.range
            guard let swiftRange = Range(range, in: text) else { return nil }
            return String(text[swiftRange])
        }
    }

    private static func normalized(_ value: String) -> String {
        value.lowercased()
            .replacingOccurrences(of: #"[^a-z0-9 ]"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

enum BriefingLocalFallback {
    static func distill(note: BriefingSelectedNote) -> BriefingDistillation {
        let body = normalizedBody(note.content)
        let lines = body.split(separator: "\n").map(String.init)
        let summary = firstUsefulSentence(from: body, fallback: note.title)
        let actions = actionItems(from: lines)
        let questions = openQuestions(from: lines)
        let people = Array(capitalizedPhrases(in: body)
            .filter { !stopEntities.contains($0.lowercased()) }
            .prefix(8))

        return BriefingDistillation(
            note_type: noteType(title: note.title, body: body, actions: actions),
            one_line_summary: summary,
            people: people,
            organizations: [],
            dates_mentioned: dateMentions(in: body),
            action_items: actions,
            decisions: decisions(from: lines),
            open_questions: questions
        )
    }

    static func digest(todayLine: String, included: [BriefingC2Item]) -> String {
        guard !included.isEmpty else {
            return "No recent notes could be distilled into a briefing."
        }

        let top = included.prefix(3).map { item in
            "- \(item.distillation.one_line_summary) [[\(item.note.title)]]"
        }
        let actions = included.flatMap { item in
            item.distillation.action_items.prefix(2).map { "- \($0) [[\(item.note.title)]]" }
        }
        let questions = included.flatMap { item in
            item.distillation.open_questions.prefix(1).map { "- \($0) [[\(item.note.title)]]" }
        }

        var lines = [
            "### 3 things that matter most today",
            top.joined(separator: "\n")
        ]

        lines += ["", "### Blocked"]
        if questions.isEmpty {
            lines.append("- No explicit blockers were found in the included notes.")
        } else {
            lines.append(questions.joined(separator: "\n"))
        }

        lines += ["", "### Next"]
        if actions.isEmpty {
            let titles = included.prefix(3).map { $0.note.title }.joined(separator: ", ")
            lines.append("- Review the newest notes and decide what needs follow-up (\(titles)).")
        } else {
            lines.append(actions.prefix(5).joined(separator: "\n"))
        }

        lines += [
            "",
            "_Simulator local fallback because Foundation Models generation failed; use device output for model quality judgment._"
        ]
        return lines.joined(separator: "\n")
    }

    private static let stopEntities = Set([
        "welcome", "futo", "notes", "markdown", "folder", "support", "specs", "daily",
        "briefing", "body", "some", "first", "second", "third"
    ])

    private static func normalizedBody(_ content: String) -> String {
        content
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\t", with: " ")
            .replacingOccurrences(of: #"(?m)^#{1,6}\s*"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func firstUsefulSentence(from body: String, fallback: String) -> String {
        let cleaned = body
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let candidates = cleaned.components(separatedBy: CharacterSet(charactersIn: ".!?\n"))
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { $0.count >= 12 }
        let sentence = candidates.first ?? cleaned
        guard !sentence.isEmpty else { return fallback }
        return String(sentence.prefix(160))
    }

    private static func actionItems(from lines: [String]) -> [String] {
        let items = lines.compactMap { raw in
            let line = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            let lower = line.lowercased()
            if lower.hasPrefix("- [ ]") {
                return trimMarkdownBullet(String(line.dropFirst(5)))
            }
            if lower.contains("todo") || lower.contains("next") || lower.contains("should")
                || lower.contains("need to") || lower.contains("follow up") {
                return trimMarkdownBullet(line)
            }
            return nil
        }
        .filter { !$0.isEmpty }
        return Array(items.prefix(8))
    }

    private static func openQuestions(from lines: [String]) -> [String] {
        let items = lines.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { $0.contains("?") }
            .map(trimMarkdownBullet)
        return Array(items.prefix(8))
    }

    private static func decisions(from lines: [String]) -> [String] {
        let items = lines.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter {
                let lower = $0.lowercased()
                return lower.contains("decided") || lower.contains("decision")
            }
            .map(trimMarkdownBullet)
        return Array(items.prefix(8))
    }

    private static func dateMentions(in body: String) -> [String] {
        let items = regexMatches(
            pattern: #"\b(?:20\d{2}-\d{2}-\d{2}|(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*\.?\s+\d{1,2})\b"#,
            text: body
        )
        return Array(items.prefix(8))
    }

    private static func noteType(title: String, body: String, actions: [String]) -> String {
        let text = (title + "\n" + body).lowercased()
        if text.contains("meeting") { return "meeting" }
        if !actions.isEmpty || text.contains("- [ ]") { return "task-list" }
        if text.contains("journal") { return "journal" }
        if text.contains("read") || text.contains("article") { return "reading" }
        if text.contains("idea") { return "idea" }
        return "other"
    }

    private static func trimMarkdownBullet(_ value: String) -> String {
        value
            .replacingOccurrences(of: #"^\s*[-*]\s*(?:\[[ xX]\]\s*)?"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func capitalizedPhrases(in text: String) -> [String] {
        Array(Set(regexMatches(
            pattern: #"\b(?:[A-Z][a-z0-9]+|[A-Z]{2,})(?:\s+(?:[A-Z][a-z0-9]+|[A-Z]{2,})){0,2}\b"#,
            text: text
        )))
        .sorted()
    }

    private static func regexMatches(pattern: String, text: String) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        let nsRange = NSRange(text.startIndex..<text.endIndex, in: text)
        return regex.matches(in: text, range: nsRange).compactMap { match in
            guard let range = Range(match.range, in: text) else { return nil }
            return String(text[range]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        .filter { !$0.isEmpty }
    }
}

enum BriefingFormatting {
    static let outputDateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter
    }()

    static let timestampFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter
    }()

    static func outputNoteId(for date: Date) -> String {
        "Briefings/Daily Briefing \(outputDateFormatter.string(from: date))"
    }

    static func milliseconds(_ value: Int) -> String {
        if value >= 1_000 {
            return String(format: "%.1fs", Double(value) / 1_000.0)
        }
        return "\(value)ms"
    }

    static func rate(_ value: Double?) -> String {
        guard let value else { return "n/a" }
        return String(format: "%.1f tok/s", value)
    }
}
