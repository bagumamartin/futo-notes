import Foundation
import FoundationModels

/// On-device note auto-titling via Apple Foundation Models.
///
/// Chosen approach (from experiments/auto-title): **structured generation**
/// (`@Generable` title + alternatives, which feed the UI's "try another") with a
/// **title-list style anchor** — a sample of the user's own recent titles, which
/// the experiment showed transfers the user's terse, casual style far better than
/// a zero-shot prompt (zero-shot drifts to long, formal, ChatGPT-y titles).
///
/// Guardrails are `permissiveContentTransformations`: we are titling the user's
/// OWN content, and the briefing work showed default guardrails refuse ordinary
/// personal notes (see BriefingGeneration.DistillerKind).
@available(iOS 26.0, macOS 26.0, *)
enum TitleSuggestionService {

    struct Suggestion: Equatable {
        var title: String
        var alternatives: [String]
    }

    enum Failure: Error, LocalizedError {
        case unavailable
        case empty
        var errorDescription: String? {
            switch self {
            case .unavailable: return "On-device model isn't available. Enable Apple Intelligence in Settings."
            case .empty: return "Couldn't suggest a title for this note."
            }
        }
    }

    static var isAvailable: Bool {
        if case .available = SystemLanguageModel.default.availability { return true }
        return false
    }

    @Generable(description: "A title for a personal note, in the writer's own casual style")
    struct GeneratedTitle {
        @Guide(description: "The title: 2-5 words, specific to the note, no quotes, no trailing period, not generic like 'Notes' or 'Summary'")
        var title: String
        @Guide(description: "Two alternative titles in the same style", .count(2))
        var alternatives: [String]
    }

    /// Instruction string. Combines the two best findings from
    /// experiments/auto-title: the **title-list style anchor** (appended below
    /// from the user's recent titles) and the **GEPA-evolved extractive rule** —
    /// the single most important lesson was "use the note's own exact words and
    /// nouns; don't paraphrase or invent". The extractive phrasing is what lifted
    /// the model above a naive zero-shot prompt on the user's real notes.
    static let baseInstructions = """
    You write the title for a personal note, in the writer's own style.
    Rules for the title:
    - Use the writer's exact phrasing and nouns from the note. Do not paraphrase, \
    summarize, or invent — pull the title from the note's own words.
    - 2 to 5 words. Never a full sentence.
    - No quotation marks, no trailing period.
    - Avoid generic or formal words like "Notes", "Summary", "Overview", "Thoughts".
    - Keep the writer's casual tone and capitalization; do not force Title Case.
    """

    /// Suggest a title for `body`, anchoring on a sample of the user's `recentTitles`.
    static func suggest(body: String, recentTitles: [String]) async throws -> Suggestion {
        #if targetEnvironment(simulator)
        // The simulator borrows the HOST Mac's FoundationModels model, which works
        // only when the host runs macOS 26 with Apple Intelligence enabled AND the
        // model assets have finished downloading. Try the real on-device model
        // first; if the sim runtime still can't reach it, log the exact error and
        // fall back to the host dev bridge (Gemma 4) so the UX stays demoable.
        do {
            return try await suggestViaFoundationModels(body: body, recentTitles: recentTitles)
        } catch {
            NSLog("⚠️ [autotitle] simulator FoundationModels failed: \(error) | availability=\(String(describing: SystemLanguageModel.default.availability)). Falling back to host bridge.")
            return try await suggestViaBridge(body: body, recentTitles: recentTitles)
        }
        #else
        return try await suggestViaFoundationModels(body: body, recentTitles: recentTitles)
        #endif
    }

    /// The real on-device path: Apple FoundationModels with the V4 title-list
    /// anchor + extractive rule (best config from experiments/auto-title).
    private static func suggestViaFoundationModels(body: String, recentTitles: [String]) async throws -> Suggestion {
        guard isAvailable else { throw Failure.unavailable }

        var instructions = baseInstructions
        let anchors = recentTitles.prefix(40).filter { !$0.isEmpty }
        if !anchors.isEmpty {
            instructions += "\n\nTitles the writer has used before (match their style, length, and tone):\n"
                + anchors.map { "- \($0)" }.joined(separator: "\n")
        }

        let model = SystemLanguageModel(useCase: .general, guardrails: .permissiveContentTransformations)
        let session = LanguageModelSession(model: model, instructions: instructions)
        let prompt = "Note:\n" + String(body.prefix(2000)) + "\n\nSuggest a title."

        let response = try await session.respond(
            to: prompt,
            generating: GeneratedTitle.self,
            options: GenerationOptions(temperature: 0.3, maximumResponseTokens: 80)
        )
        let title = clean(response.content.title)
        guard !title.isEmpty else { throw Failure.empty }
        let alts = response.content.alternatives.map(clean).filter { !$0.isEmpty && $0 != title }
        return Suggestion(title: title, alternatives: Array(alts.prefix(2)))
    }

    #if targetEnvironment(simulator)
    /// DEV-ONLY (simulator): fetch a title from the host bridge at
    /// 127.0.0.1:8765 (experiments/auto-title/titler-bridge.mjs → Gemma 4). Debug
    /// builds allow plain-http localhost via Info.debug.plist's ATS exception.
    private static func suggestViaBridge(body: String, recentTitles: [String]) async throws -> Suggestion {
        var req = URLRequest(url: URL(string: "http://127.0.0.1:8765/title")!)
        req.httpMethod = "POST"
        req.timeoutInterval = 30
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let payload: [String: Any] = [
            "body": String(body.prefix(2000)),
            "recentTitles": Array(recentTitles.prefix(40)),
        ]
        req.httpBody = try JSONSerialization.data(withJSONObject: payload)
        let (data, _) = try await URLSession.shared.data(for: req)
        let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        let title = clean((obj?["title"] as? String) ?? "")
        guard !title.isEmpty else { throw Failure.empty }
        return Suggestion(title: title, alternatives: [])
    }
    #endif

    /// Strip model artifacts: leading "Title:", surrounding quotes, trailing period.
    static func clean(_ raw: String) -> String {
        var t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        t = t.split(separator: "\n").first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        if let r = t.range(of: #"^(title|note title|suggested title)\s*[:\-–]\s*"#, options: [.regularExpression, .caseInsensitive]) {
            t.removeSubrange(r)
        }
        t = t.trimmingCharacters(in: CharacterSet(charactersIn: "\"'`*_# "))
        t = t.trimmingCharacters(in: CharacterSet(charactersIn: ".;: "))
        return t.trimmingCharacters(in: .whitespaces)
    }
}
