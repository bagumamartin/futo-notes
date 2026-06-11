import SwiftUI
import UIKit

struct BriefingView: View {
    @EnvironmentObject private var store: NotesStore
    @Environment(\.dismiss) private var dismiss

    @State private var navPath: [Route] = []
    @State private var progress = BriefingProgress.idle
    @State private var stats: BriefingRunStats?
    @State private var running = false
    @State private var started = false
    @State private var runTask: Task<Void, Never>?
    @State private var previousIdleTimerDisabled = false

    private let engine = BriefingEngine()

    var body: some View {
        NavigationStack(path: $navPath) {
            Form {
                Section("Daily briefing") {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 10) {
                            if running {
                                ProgressView()
                            } else {
                                Image(systemName: stats?.error == nil ? "checkmark.circle" : "exclamationmark.triangle")
                                    .foregroundStyle(stats?.error == nil ? Color.green : Theme.danger)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(progress.stage)
                                    .font(.headline)
                                Text(progress.detail)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }

                        if progress.indeterminate {
                            ProgressView()
                        } else if progress.total > 0 {
                            ProgressView(value: Double(progress.completed), total: Double(progress.total))
                        }
                    }

                    if !started {
                        Button {
                            startRun()
                        } label: {
                            Label("Generate Daily Briefing", systemImage: "sparkles")
                        }
                    }

                    if running {
                        Button(role: .destructive) {
                            runTask?.cancel()
                        } label: {
                            Label("Cancel", systemImage: "xmark.circle")
                        }
                    }

                    if let noteId = stats?.outputNoteId {
                        Button {
                            navPath.append(.note(noteId))
                        } label: {
                            Label("Open briefing", systemImage: "doc.text")
                        }
                    }
                }

                if let stats {
                    statsSections(stats)
                }
            }
            .navigationTitle("Labs")
            .navigationBarTitleDisplayMode(.inline)
            .tint(Theme.primary)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                        .disabled(running)
                }
            }
            .navigationDestination(for: Route.self) { route in
                switch route {
                case .note(let id):
                    NoteEditorView(noteId: id, autoFocus: false, navPath: $navPath)
                        .environmentObject(store)
                        .id(id)
                case .newNote(let id):
                    NoteEditorView(noteId: id, autoFocus: true, navPath: $navPath)
                        .environmentObject(store)
                        .id(id)
                case .folder:
                    EmptyView()
                }
            }
        }
        .interactiveDismissDisabled(running)
        .onAppear {
            if !started {
                startRun()
            }
        }
        .onDisappear {
            if running {
                runTask?.cancel()
            }
        }
    }

    @ViewBuilder
    private func statsSections(_ stats: BriefingRunStats) -> some View {
        Section("Summary") {
            valueRow("Total", BriefingFormatting.milliseconds(stats.totalWallMs))
            valueRow("Availability", stats.modelAvailability)
            valueRow("Selected", "\(stats.selectedNotes)")
            valueRow("Included", "\(stats.notesIncludedInC2)")
            valueRow("Distilled", "\(stats.distilledNotes)")
            valueRow("Cached", "\(stats.skippedCached)")
            valueRow("Failed", "\(stats.failedDistillations)")
            if let error = stats.error {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(stats.canceled ? .secondary : Theme.danger)
            }
        }

        Section("Digest") {
            valueRow("Prompt tokens", "\(stats.digestPromptTokens)")
            valueRow("Output tokens", "\(stats.digestOutputTokens)")
            valueRow("Effective tok/s", BriefingFormatting.rate(stats.digestEffectiveTokensPerSecond))
            Text(stats.tokenCountSource)
                .font(.caption)
                .foregroundStyle(.secondary)
        }

        Section("Verification") {
            valueRow("Flags", "\(stats.verificationFlags.count)")
            ForEach(stats.verificationFlags, id: \.self) { flag in
                Text(flag)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }

        Section("Stages") {
            ForEach(stats.stageTimings) { timing in
                valueRow(timing.name, BriefingFormatting.milliseconds(timing.wallMs))
            }
        }

        Section("Environment") {
            valueRow("iOS", stats.environment.iOSVersion)
            valueRow("Device", stats.environment.deviceModel)
            valueRow("Thermal start", stats.environment.thermalStateStart)
            valueRow("Thermal end", stats.environment.thermalStateEnd)
            valueRow("Battery start", "\(stats.environment.batteryLevelStart) \(stats.environment.batteryStateStart)")
            valueRow("Battery end", "\(stats.environment.batteryLevelEnd) \(stats.environment.batteryStateEnd)")
        }

        Section("Distillation") {
            ForEach(stats.distillationStats) { note in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(note.title)
                            .font(.subheadline)
                        Spacer()
                        Text(note.status)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Text("\(note.outputTokens) output tokens · \(BriefingFormatting.milliseconds(note.wallMs)) · \(BriefingFormatting.rate(note.effectiveTokensPerSecond))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    if let error = note.error {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(Theme.danger)
                    }
                }
            }
        }
    }

    private func valueRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
            Spacer()
            Text(value)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.trailing)
        }
    }

    private func startRun() {
        guard !running else { return }
        started = true
        running = true
        stats = nil
        progress = BriefingProgress(
            stage: "Starting",
            detail: "Preparing daily briefing run.",
            completed: 0,
            total: 0,
            indeterminate: true
        )
        previousIdleTimerDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true

        runTask = Task(priority: .utility) {
            let result = await engine.run(store: store) { newProgress in
                progress = newProgress
            }
            await MainActor.run {
                stats = result
                running = false
                UIApplication.shared.isIdleTimerDisabled = previousIdleTimerDisabled
            }
        }
    }
}
