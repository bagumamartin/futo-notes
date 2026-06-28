import Foundation
import FoundationModels

/// CLI harness for the note auto-title experiment, against the REAL Apple
/// on-device Foundation Models model. Mirrors the Node/Ollama runner
/// (experiments/auto-title/runner-ollama.mjs): same dataset.json + prompts.json
/// in, same results JSON schema out, so experiments/auto-title/score.mjs and
/// judge.mjs work unchanged on Apple-model output.
///
/// Build + run (macOS, requires Apple Intelligence enabled) OR on a simulator/
/// device target where the model is available:
///   cd apps/ios
///   xcrun swiftc -parse-as-library -O Harness/RenameHarness.swift -o /tmp/rename-harness
///   /tmp/rename-harness --data <scratchpad>/auto-title/data \
///       --prompts experiments/auto-title/prompts.json --out <scratchpad>/auto-title/results
///
/// Variants are the same V0..V5 defined in prompts.json. V5 uses @Generable
/// structured output (the Apple-native equivalent of the Ollama JSON mode).

// ── dataset.json ──
struct Dataset: Codable {
    struct FewShot: Codable { let title: String; let body: String }
    struct TestCase: Codable {
        let id: String
        let title: String
        let body: String
        let firstLine: String
        let titleIsFirstLine: Bool
    }
    let titleSample: [String]
    let fewshotPool: [FewShot]
    let test: [TestCase]
}

// ── prompts.json ──
struct Prompts: Codable {
    struct Variant: Codable {
        let id: String
        let desc: String
        let strategy: String
        let system: String?
        let user: String?
        let temperature: Double?
        let maxTokens: Int?
    }
    let styleRules: String
    let variants: [Variant]
}

// ── results.json (matches the Node schema) ──
struct CaseResult: Codable {
    let id: String
    let gold: String
    let gen: String
    let raw: String
    let alternatives: [String]
    let latencyMs: Int
    let titleIsFirstLine: Bool
}
struct VariantResult: Codable { let desc: String; let strategy: String; var cases: [CaseResult] }
struct RunResult: Codable {
    let model: String
    let runner: String
    var variants: [String: VariantResult]
}

// ── structured output for V5 ──
@Generable(description: "A title for a personal note, matching the writer's casual style")
struct TitleSuggestion {
    @Guide(description: "The title: 2-5 words, no quotes, no trailing period, specific to the note")
    var title: String
    @Guide(description: "Two alternative titles in the same style", .count(2))
    var alternatives: [String]
}

@main
struct RenameHarness {
    static let FEWSHOT_N = 5
    static let TITLES_N = 50
    static let BODY_MAX = 1500

    static func main() async {
        guard #available(macOS 26.0, iOS 26.0, *) else {
            FileHandle.standardError.write(Data("error: needs macOS/iOS 26 (Foundation Models)\n".utf8))
            exit(1)
        }
        await run()
    }

    @available(macOS 26.0, iOS 26.0, *)
    static func run() async {
        var dataDir = "data"
        var promptsPath = "prompts.json"
        var outDir = "results"
        var onlyVariants: [String]? = nil
        var limit = 0
        var tag: String? = nil

        var i = 1
        let a = CommandLine.arguments
        while i < a.count {
            switch a[i] {
            case "--data": i += 1; dataDir = a[i]
            case "--prompts": i += 1; promptsPath = a[i]
            case "--out": i += 1; outDir = a[i]
            case "--variants": i += 1; onlyVariants = a[i].split(separator: ",").map(String.init)
            case "--limit": i += 1; limit = Int(a[i]) ?? 0
            case "--tag": i += 1; tag = a[i]
            default: break
            }
            i += 1
        }

        let model = SystemLanguageModel.default
        print("model availability: \(model.availability)")
        guard case .available = model.availability else {
            FileHandle.standardError.write(Data("error: Foundation Models unavailable (enable Apple Intelligence, or run on a device/simulator where the model is available).\n".utf8))
            exit(2)
        }

        let dec = JSONDecoder()
        guard let dsData = try? Data(contentsOf: URL(fileURLWithPath: "\(dataDir)/dataset.json")),
              let dataset = try? dec.decode(Dataset.self, from: dsData) else {
            FileHandle.standardError.write(Data("error: cannot read \(dataDir)/dataset.json\n".utf8)); exit(3)
        }
        guard let pData = try? Data(contentsOf: URL(fileURLWithPath: promptsPath)),
              let prompts = try? dec.decode(Prompts.self, from: pData) else {
            FileHandle.standardError.write(Data("error: cannot read \(promptsPath)\n".utf8)); exit(3)
        }

        let fewshot = dataset.fewshotPool.prefix(FEWSHOT_N).map {
            "Example note:\n\(String($0.body.prefix(500)))\nTitle: \($0.title)"
        }.joined(separator: "\n\n") + "\n\n"
        let titles = dataset.titleSample.prefix(TITLES_N).map { "- \($0)" }.joined(separator: "\n")

        func fill(_ tmpl: String?, _ c: Dataset.TestCase) -> String {
            (tmpl ?? "")
                .replacingOccurrences(of: "{{styleRules}}", with: prompts.styleRules)
                .replacingOccurrences(of: "{{fewshot}}", with: fewshot)
                .replacingOccurrences(of: "{{titles}}", with: titles)
                .replacingOccurrences(of: "{{firstLine}}", with: c.firstLine)
                .replacingOccurrences(of: "{{body}}", with: String(c.body.prefix(BODY_MAX)))
        }

        var test = dataset.test
        if limit > 0 { test = Array(test.prefix(limit)) }

        let variants = prompts.variants.filter { onlyVariants == nil || onlyVariants!.contains($0.id) }
        var out = RunResult(model: "apple-fm", runner: "apple-fm", variants: [:])
        print("variants=\(variants.map { $0.id }.joined(separator: ",")) cases=\(test.count)")

        for variant in variants {
            let v0 = Date()
            var cases: [CaseResult] = []
            for c in test {
                let t0 = Date()
                if variant.strategy == "heuristic" {
                    let gen = heuristic(c.firstLine)
                    cases.append(CaseResult(id: c.id, gold: c.title, gen: gen, raw: gen, alternatives: [], latencyMs: 0, titleIsFirstLine: c.titleIsFirstLine))
                    continue
                }
                let sys = fill(variant.system, c)
                let usr = fill(variant.user, c)
                let opts = GenerationOptions(temperature: variant.temperature ?? 0.2, maximumResponseTokens: variant.maxTokens ?? 32)
                var gen = "", raw = "", alts: [String] = []
                do {
                    if variant.strategy == "structured" {
                        let session = LanguageModelSession(instructions: sys)
                        let resp = try await session.respond(to: usr, generating: TitleSuggestion.self, options: opts)
                        gen = clean(resp.content.title)
                        alts = resp.content.alternatives.map(clean).filter { !$0.isEmpty }
                        raw = "\(resp.content.title) | \(resp.content.alternatives.joined(separator: ", "))"
                    } else {
                        let session = LanguageModelSession(instructions: sys)
                        let resp = try await session.respond(to: usr, options: opts)
                        raw = resp.content
                        gen = clean(resp.content)
                    }
                } catch {
                    raw = "ERROR: \(error)"
                }
                cases.append(CaseResult(id: c.id, gold: c.title, gen: gen, raw: raw, alternatives: alts, latencyMs: Int(Date().timeIntervalSince(t0) * 1000), titleIsFirstLine: c.titleIsFirstLine))
            }
            out.variants[variant.id] = VariantResult(desc: variant.desc, strategy: variant.strategy, cases: cases)
            let blank = cases.filter { $0.gen.isEmpty }.count
            let avg = cases.map { $0.latencyMs }.reduce(0, +) / max(1, cases.count)
            print(String(format: "  %@ done in %.1fs avgLat=%dms blank=%d", variant.id, Date().timeIntervalSince(v0), avg, blank))
        }

        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted]
        try? FileManager.default.createDirectory(atPath: outDir, withIntermediateDirectories: true)
        let outPath = "\(outDir)/\(tag ?? "apple-fm").json"
        if let data = try? enc.encode(out) { try? data.write(to: URL(fileURLWithPath: outPath)) }
        print("\nwrote \(outPath)")
    }

    static func heuristic(_ firstLine: String) -> String {
        firstLine.split(separator: " ").prefix(6).joined(separator: " ")
            .trimmingCharacters(in: CharacterSet(charactersIn: ".;:, "))
    }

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
