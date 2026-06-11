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
