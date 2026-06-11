import XCTest
@testable import FutoNotesNative

final class BriefingModelsTests: XCTestCase {
    func testRecentSelectionExcludesGeneratedBriefingsAndOldNotes() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        let recent = note(id: "Work/Meeting", title: "Meeting", modified: now.addingTimeInterval(-60))
        let generated = note(
            id: "Briefings/Daily Briefing 2026-06-11",
            title: "Daily Briefing 2026-06-11",
            modified: now
        )
        let old = note(
            id: "Archive/Old",
            title: "Old",
            modified: now.addingTimeInterval(-22 * 24 * 60 * 60)
        )

        // Any generated output in Briefings/ must be excluded, not just daily
        // briefings — a digest citing its own previous output is feedback, not
        // briefing (observed on-device 2026-06-11).
        let experiments = note(
            id: "Briefings/Digest Experiments 2026-06-11",
            title: "Digest Experiments 2026-06-11",
            modified: now
        )

        let selected = BriefingSelection.recentNotes(
            from: [old, generated, recent, experiments],
            now: now
        )

        XCTAssertEqual(selected.map(\.id), ["Work/Meeting"])
    }

    func testC2BuilderOmitsEmptyFieldsAndTracksIncludedNotes() {
        let item = BriefingC2Item(
            note: BriefingSelectedNote(
                id: "Work/Meeting",
                title: "Meeting",
                modified: Date(),
                content: "body"
            ),
            distillation: BriefingDistillation(
                note_type: "meeting",
                one_line_summary: "Sarah blocked launch on missing copy.",
                people: ["Sarah"],
                organizations: [],
                dates_mentioned: [],
                action_items: ["Send launch copy"],
                decisions: [],
                open_questions: []
            )
        )

        let result = BriefingC2Builder.build(
            items: [item],
            instructions: "Digest",
            todayLine: "Today is 2026-06-11."
        )

        XCTAssertEqual(result.included.count, 1)
        XCTAssertTrue(result.bundle.contains("### Meeting"))
        XCTAssertTrue(result.bundle.contains("- people: Sarah"))
        XCTAssertTrue(result.bundle.contains("  - Send launch copy"))
        XCTAssertFalse(result.bundle.contains("organizations"))
    }

    func testVerifierFlagsUnknownWikilinkCitationButNotKnownOne() {
        let item = meetingItem()
        let c2 = BriefingC2Builder.blockText(for: item)

        let flags = BriefingVerifier.verify(
            digest: "Do the launch follow-up [[Unknown Note]]. Sarah is waiting [[Meeting]].",
            included: [item],
            c2Bundle: c2
        )

        XCTAssertTrue(flags.contains("Citation not in C2 bundle: Unknown Note"))
        XCTAssertFalse(flags.contains("Citation not in C2 bundle: Meeting"))
    }

    func testVerifierParentheticalFallbackIgnoresAsidesButFlagsNearMissTitles() {
        // No wikilinks present → parenthetical fallback. "(End of Week)" is an
        // aside sharing no words with any title; "(Mason Takehome Meeting)" is
        // a near-miss citation of the real "Mason takehome" note.
        let flags = BriefingVerifier.citationFlags(
            digest: "Prep the demo (End of Week). Review decisions (Mason Takehome Meeting).",
            includedTitles: ["Mason takehome"]
        )

        XCTAssertFalse(flags.contains { $0.contains("End of Week") })
        XCTAssertTrue(flags.contains("Citation not in C2 bundle: Mason Takehome Meeting"))
    }

    func testVerifierIgnoresSentenceInitialWordsAndHeadings() {
        let item = meetingItem()
        let c2 = BriefingC2Builder.blockText(for: item)

        let digest = """
        ### Three Things That Matter Most Today

        1. **Launch Prep:** Ensure the rollout works. Gather feedback from Sarah and ship via Quarterly Roadmap.
        2. Prioritize testing. Given the timeline, move fast.
        """
        let flags = BriefingVerifier.verify(digest: digest, included: [item], c2Bundle: c2)
        let entityFlags = flags.filter { $0.hasPrefix("Possible uncited entity") }

        // Heading words, bold bullet leads, and sentence-initial verbs are
        // structural capitalization, not entities.
        for noise in ["Three Things", "Most Today", "Launch Prep", "Ensure", "Gather", "Prioritize", "Given"] {
            XCTAssertFalse(
                entityFlags.contains { $0.contains(noise) },
                "should not flag structural capitalization: \(noise)"
            )
        }
        // A mid-sentence entity that's absent from the bundle is still caught.
        XCTAssertTrue(entityFlags.contains { $0.contains("Quarterly Roadmap") })
        // Mid-sentence entity present in the bundle is fine.
        XCTAssertFalse(entityFlags.contains { $0.contains("Sarah") })
    }

    func testDigestRepairTrimsMidSentenceTruncationOnly() {
        // ~600-token cap; build text near the cap that ends mid-sentence.
        let sentence = "This is a complete sentence about the launch plan and what happens next."
        let body = Array(repeating: sentence, count: 28).joined(separator: " ")
        let truncated = body + " Focus on refining the integration with the CLI and optimizing the hosted version for E2EE to"

        let repaired = BriefingDigestRepair.repair(truncated, responseTokenCap: 600)
        XCTAssertTrue(repaired.truncated)
        XCTAssertTrue(repaired.text.hasSuffix("happens next."))
        XCTAssertFalse(repaired.text.contains("for E2EE to"))

        // Same tail but far below the cap → legitimate short output, untouched.
        let short = "Review the plan. Then decide what to do about the demo"
        let shortRepair = BriefingDigestRepair.repair(short, responseTokenCap: 600)
        XCTAssertFalse(shortRepair.truncated)
        XCTAssertEqual(shortRepair.text, short)

        // Near the cap but ending on terminal punctuation → complete, untouched.
        let complete = body + " All done."
        let completeRepair = BriefingDigestRepair.repair(complete, responseTokenCap: 600)
        XCTAssertFalse(completeRepair.truncated)
    }

    func testLocalFallbackDistillsActionsAndDigestCitesTitles() {
        let note = BriefingSelectedNote(
            id: "Work/Launch",
            title: "Launch",
            modified: Date(),
            content: """
            # Launch

            Sarah reviewed the plan.
            - [ ] Follow up on launch copy
            What is blocked?
            """
        )
        let distillation = BriefingLocalFallback.distill(note: note)
        let item = BriefingC2Item(note: note, distillation: distillation)
        let digest = BriefingLocalFallback.digest(
            todayLine: "Today is 2026-06-11.",
            included: [item]
        )

        XCTAssertEqual(distillation.note_type, "task-list")
        XCTAssertTrue(distillation.action_items.contains("Follow up on launch copy"))
        XCTAssertTrue(digest.contains("[[Launch]]"))
        XCTAssertTrue(digest.contains("3 things that matter most today"))
    }

    func testCautionBannerAppearsOnlyWhenUngroundedNamesSpike() {
        let benign = [
            "Digest hit the response token cap; trailing incomplete sentence was trimmed.",
            "Possible uncited entity absent from C2 bundle: Eldergrove",
            "Possible uncited entity absent from C2 bundle: Ancients"
        ]
        XCTAssertNil(BriefingVerifier.cautionBanner(for: benign))

        let spike = benign + [
            "Citation not in C2 bundle: Sage of the Woods",
            "Possible uncited entity absent from C2 bundle: NPC"
        ]
        let banner = BriefingVerifier.cautionBanner(for: spike)
        XCTAssertNotNil(banner)
        XCTAssertTrue(banner!.contains("4 names"))
        XCTAssertTrue(banner!.hasPrefix("> ⚠️"))
    }

    private func note(id: String, title: String, modified: Date) -> NoteItem {
        NoteItem(id: id, title: title, folder: "", modified: modified, preview: "", tags: [])
    }

    private func meetingItem(title: String = "Meeting") -> BriefingC2Item {
        BriefingC2Item(
            note: BriefingSelectedNote(
                id: "Work/\(title)",
                title: title,
                modified: Date(),
                content: "body"
            ),
            distillation: BriefingDistillation(
                note_type: "meeting",
                one_line_summary: "Discussed Sarah.",
                people: ["Sarah"],
                organizations: [],
                dates_mentioned: [],
                action_items: [],
                decisions: [],
                open_questions: []
            )
        )
    }
}
