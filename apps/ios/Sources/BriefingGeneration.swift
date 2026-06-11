import Foundation
import FoundationModels

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "Structured facts extracted from one markdown note")
struct GeneratedNoteDistillation {
    @Guide(description: "One of meeting, task-list, idea, journal, reading, other",
           .anyOf(["meeting", "task-list", "idea", "journal", "reading", "other"]))
    var note_type: String

    @Guide(description: "One-line summary under 25 words")
    var one_line_summary: String

    var people: [String]
    var organizations: [String]
    var dates_mentioned: [String]
    var action_items: [String]
    var decisions: [String]
    var open_questions: [String]

    func asBriefingDistillation() -> BriefingDistillation {
        BriefingDistillation(
            note_type: note_type,
            one_line_summary: one_line_summary,
            people: people,
            organizations: organizations,
            dates_mentioned: dates_mentioned,
            action_items: action_items,
            decisions: decisions,
            open_questions: open_questions
        )
    }
}

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "A daily briefing digest grounded in the provided notes")
struct GeneratedDigestSections {
    @Guide(description: "The 1 to 3 things that matter most today, most important first")
    var top_priorities: [GeneratedDigestPoint]

    @Guide(description: "Open questions or blockers found in the notes. Empty if there are none")
    var open_questions: [GeneratedDigestPoint]

    @Guide(description: "The 2 to 5 concrete next actions, as imperatives, most important first")
    var next_actions: [GeneratedDigestPoint]
}

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "One briefing point grounded in a single source note")
struct GeneratedDigestPoint {
    @Guide(description: "One concrete, specific sentence using facts from the note. No generic advice")
    var point: String

    @Guide(description: "The exact title of the source note this point came from")
    var source_note_title: String
}

/// Structured digest with model-chosen sections — keeps guided generation's
/// guarantees (citations by construction, no mid-sentence truncation) while
/// letting a user-described briefing style dictate the sections themselves.
@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "A briefing fulfilling the user's requested style, grounded in the provided notes")
struct GeneratedFlexibleDigest {
    @Guide(description: "1 to 4 sections that together fulfill the user's requested briefing")
    var sections: [GeneratedFlexibleSection]
}

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "One section of the briefing")
struct GeneratedFlexibleSection {
    @Guide(description: "Short section heading matching the user's request")
    var heading: String

    var points: [GeneratedDigestPoint]
}

/// The Foundation Models calls shared by the iOS app (BriefingEngine) and the
/// macOS harness (apps/ios/Harness). UIKit-free on purpose: everything here
/// must behave identically on both platforms so a harness run on a Mac
/// exercises the same prompts, budgets, and retry logic the phone runs.
@available(iOS 26.0, macOS 26.0, *)
enum BriefingGeneration {
    static let distillInstructions = """
    Extract structured facts from the user's note. Only state things present in the note. Use empty arrays when nothing matches. Keep one_line_summary under 25 words.
    """

    static let digestInstructions = """
    You are my chief of staff. From the provided notes tell me: the 3 things that matter most today, anything blocked and why, and what I should do next. Be opinionated and concrete. After each claim, cite the source note title in double square brackets exactly as given, like [[Note title]]. Never state anything not present in the notes. Maximum 180 words.
    """

    /// Longest accepted user style description (~150 estimated tokens of the
    /// prompt budget).
    static let briefingStyleMaxLength = 600

    /// Digest instructions honoring the user's own description of the briefing
    /// they want (Settings → Labs → briefing style). The style text shapes
    /// focus, tone, and structure; the grounding/citation contract is fixed
    /// and stated LAST — at this model size trailing instructions dominate,
    /// and softly-appended rules get dropped (the recency-dated experiment
    /// variant lost every citation that way).
    static func composedDigestInstructions(custom: String?) -> String {
        let trimmed = custom?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else { return digestInstructions }
        let clipped = String(trimmed.prefix(briefingStyleMaxLength))
        return """
        You are generating a personal daily briefing from the user's notes.

        The user describes the briefing they want like this: "\(clipped)"

        Write the briefing the user asked for. Do not restate, explain, or outline their request — output only the briefing itself.

        Rules that always apply, regardless of the description above: Only state things present in the provided notes — never invent facts, names, links, or dates. If the notes don't contain what the description asks for, say so briefly instead of inventing it. After each claim, cite the source note title in double square brackets exactly as given, like [[Note title]]. Maximum 200 words.
        """
    }

    /// The on-device model's context window is 4,096 real tokens shared by
    /// instructions + prompt + response. Budgets below are in ESTIMATED tokens
    /// (~4 chars each); dense markdown can run ~3 chars/token, so the initial
    /// distill budget stays conservative and overflow retries at half size.
    static let maxDistillPromptTokens = 3_000

    /// Digest context budget in ESTIMATED tokens. iOS/macOS 26.4 rebuilt the
    /// on-device model with an 8,192-token window (was 4,096), so devices
    /// there get roughly double the distillations per digest. Compiled
    /// against the 26.2 SDK we can't read `model.contextSize` / use real
    /// `tokenCount(for:)` (26.4 APIs — adopt after an Xcode upgrade); the
    /// version gate is the compile-compatible proxy, and the digest's
    /// half-budget overflow retry is the safety net if a device's window is
    /// smaller than assumed.
    static var digestPromptTokenBudget: Int {
        if #available(iOS 26.4, macOS 26.4, *) {
            return 5_600
        }
        return 2_800
    }
    static let distillResponseTokenCap = 500
    static let digestResponseTokenCap = 600

    struct DistillOutput {
        var distillation: BriefingDistillation
        var promptTokens: Int
        var retriedAfterContextOverflow: Bool
    }

    /// Which model/guardrail configuration runs a distillation.
    enum DistillerKind: String, CaseIterable, Sendable {
        /// Default general model, default guardrails (production behavior).
        case standard
        /// The contentTagging use case — Apple's extractor-tuned variant.
        case contentTagging
        /// General model with `permissiveContentTransformations` guardrails —
        /// intended for summarization/extraction over the user's OWN content;
        /// candidate fix for guardrail refusals on edgy-but-personal notes.
        case permissiveGuardrails

        @available(iOS 26.0, macOS 26.0, *)
        func makeSession(instructions: String) -> LanguageModelSession {
            switch self {
            case .standard:
                return LanguageModelSession(instructions: instructions)
            case .contentTagging:
                return LanguageModelSession(
                    model: SystemLanguageModel(useCase: .contentTagging),
                    instructions: instructions
                )
            case .permissiveGuardrails:
                return LanguageModelSession(
                    model: SystemLanguageModel(
                        useCase: .general,
                        guardrails: .permissiveContentTransformations
                    ),
                    instructions: instructions
                )
            }
        }
    }

    static func distill(content: String, kind: DistillerKind = .standard) async throws -> DistillOutput {
        let guarded = BriefingTextMetrics.removingLongWhitespaceFreeRuns(content)
        do {
            return try await distillOnce(guarded, maxPromptTokens: maxDistillPromptTokens, retried: false, kind: kind)
        } catch {
            guard isContextOverflow(error) else { throw error }
            return try await distillOnce(guarded, maxPromptTokens: maxDistillPromptTokens / 2, retried: true, kind: kind)
        }
    }

    private static func distillOnce(
        _ guarded: String,
        maxPromptTokens: Int,
        retried: Bool,
        kind: DistillerKind = .standard
    ) async throws -> DistillOutput {
        let prompt = BriefingTextMetrics.truncateToEstimatedTokenBudget(
            guarded,
            instructions: distillInstructions,
            maxPromptTokens: maxPromptTokens
        )
        let session = kind.makeSession(instructions: distillInstructions)
        let response = try await session.respond(
            to: prompt,
            generating: GeneratedNoteDistillation.self,
            options: GenerationOptions(temperature: 0.1, maximumResponseTokens: distillResponseTokenCap)
        )
        return DistillOutput(
            distillation: response.content.asBriefingDistillation(),
            promptTokens: BriefingTextMetrics.estimatedTokenCount(distillInstructions + "\n" + prompt),
            retriedAfterContextOverflow: retried
        )
    }

    /// Production digest instructions for structured generation. Carries the
    /// strict-template experiment's rules: concrete facts only, no generic
    /// advice, bounded per-note repetition. Citations and sectioning are
    /// enforced by the schema, not the prose.
    static let structuredDigestInstructions = """
    You are my chief of staff. From the provided notes extract: the things that matter most today, any open questions or blockers recorded in the notes, and the concrete next actions. Every point must state a specific fact from the notes — never generic advice like "gather feedback" or "allocate resources". Most important first. Do not draw more than two points from the same note. source_note_title must exactly match one of the note titles in the input.
    """

    /// The production digest: structured generation, markdown + [[wikilinks]]
    /// rendered in code. Chosen over free-form prose after on-device judging
    /// (2026-06-11): zero grounding defects, citations valid by construction,
    /// no mid-sentence truncation, ~10× faster than the free-form baseline.
    /// With a user style, the model picks sections fitting the request but
    /// every point still carries its source. Free-form `digest()` remains the
    /// engine's fallback if this throws.
    static func structuredDigest(
        todayLine: String,
        bundle: String,
        custom: String? = nil
    ) async throws -> String {
        let trimmed = custom?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let options = GenerationOptions(temperature: 0.3, maximumResponseTokens: 700)
        if trimmed.isEmpty {
            let session = LanguageModelSession(instructions: structuredDigestInstructions)
            let response = try await session.respond(
                to: todayLine + "\n\n" + bundle,
                generating: GeneratedDigestSections.self,
                options: options
            )
            let sections = response.content
            return renderGuidedDigest(
                topPriorities: sections.top_priorities.map { ($0.point, $0.source_note_title) },
                openQuestions: sections.open_questions.map { ($0.point, $0.source_note_title) },
                nextActions: sections.next_actions.map { ($0.point, $0.source_note_title) }
            )
        }
        let session = LanguageModelSession(instructions: composedDigestInstructions(custom: trimmed))
        let response = try await session.respond(
            to: todayLine + "\n\n" + bundle,
            generating: GeneratedFlexibleDigest.self,
            options: options
        )
        return renderFlexibleDigest(response.content.sections.map { section in
            (section.heading, section.points.map { ($0.point, $0.source_note_title) })
        })
    }

    static func digest(
        todayLine: String,
        bundle: String,
        custom: String? = nil,
        greedy: Bool = false
    ) async throws -> String {
        let session = LanguageModelSession(instructions: composedDigestInstructions(custom: custom))
        let options = greedy
            ? GenerationOptions(sampling: .greedy, maximumResponseTokens: digestResponseTokenCap)
            : GenerationOptions(temperature: 0.4, maximumResponseTokens: digestResponseTokenCap)
        let response = try await session.respond(
            to: todayLine + "\n\n" + bundle,
            options: options
        )
        return response.content.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    // ── Structured digest rendering (shared by production + experiments) ──

    /// Structured-output source titles sometimes echo the bundle's "### "
    /// block headers — strip markdown heading markers so [[wikilinks]] match
    /// real note titles.
    static func cleanedSourceTitle(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: #"^#{1,6}\s*"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Markdown for variant C's structured output.
    static func renderGuidedDigest(
        topPriorities: [(point: String, title: String)],
        openQuestions: [(point: String, title: String)],
        nextActions: [(point: String, title: String)]
    ) -> String {
        func bullets(_ points: [(point: String, title: String)]) -> [String] {
            points.map { point in
                let text = point.point.trimmingCharacters(in: .whitespacesAndNewlines)
                let title = cleanedSourceTitle(point.title)
                return title.isEmpty ? "- \(text)" : "- \(text) [[\(title)]]"
            }
        }
        var lines = ["## Top priorities"]
        lines += bullets(topPriorities)
        lines += ["", "## Open questions"]
        lines += openQuestions.isEmpty ? ["- No open questions in the notes."] : bullets(openQuestions)
        lines += ["", "## Do next"]
        lines += bullets(nextActions)
        return lines.joined(separator: "\n")
    }

    static func renderFlexibleDigest(_ sections: [(heading: String, points: [(point: String, title: String)])]) -> String {
        var lines: [String] = []
        for section in sections {
            if !lines.isEmpty { lines.append("") }
            lines.append("## \(section.heading.trimmingCharacters(in: .whitespacesAndNewlines))")
            for point in section.points {
                let text = point.point.trimmingCharacters(in: .whitespacesAndNewlines)
                let title = cleanedSourceTitle(point.title)
                lines.append(title.isEmpty ? "- \(text)" : "- \(text) [[\(title)]]")
            }
        }
        return lines.joined(separator: "\n")
    }

    static func isRateLimited(_ error: Error) -> Bool {
        guard let generationError = error as? LanguageModelSession.GenerationError else { return false }
        if case .rateLimited = generationError { return true }
        return false
    }

    static func isContextOverflow(_ error: Error) -> Bool {
        guard let generationError = error as? LanguageModelSession.GenerationError else { return false }
        if case .exceededContextWindowSize = generationError { return true }
        return false
    }

    /// Errors where a model retry can't help but a heuristic distillation
    /// keeps the note in the briefing: guardrails refusing ordinary personal
    /// notes, and structured-output decoding failures.
    static func isHeuristicFallbackWorthy(_ error: Error) -> Bool {
        guard let generationError = error as? LanguageModelSession.GenerationError else { return false }
        switch generationError {
        case .guardrailViolation, .refusal, .decodingFailure:
            return true
        default:
            return false
        }
    }

    static func errorDescription(_ error: Error) -> String {
        if let generationError = error as? LanguageModelSession.GenerationError {
            switch generationError {
            case .rateLimited(let context):
                return "rateLimited: \(context.debugDescription)"
            case .exceededContextWindowSize(let context):
                return "exceededContextWindowSize: \(context.debugDescription)"
            case .assetsUnavailable(let context):
                return "assetsUnavailable: \(context.debugDescription)"
            case .guardrailViolation(let context):
                return "guardrailViolation: \(context.debugDescription)"
            case .unsupportedGuide(let context):
                return "unsupportedGuide: \(context.debugDescription)"
            case .unsupportedLanguageOrLocale(let context):
                return "unsupportedLanguageOrLocale: \(context.debugDescription)"
            case .decodingFailure(let context):
                return "decodingFailure: \(context.debugDescription)"
            case .concurrentRequests(let context):
                return "concurrentRequests: \(context.debugDescription)"
            case .refusal(_, let context):
                return "refusal: \(context.debugDescription)"
            @unknown default:
                return generationError.localizedDescription
            }
        }
        return error.localizedDescription
    }
}
