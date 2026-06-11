import SwiftUI

/// Labs → Digest experiments: runs every digest variant over the same
/// distillation bundle and opens the side-by-side comparison note.
struct BriefingExperimentsView: View {
    @EnvironmentObject private var store: NotesStore
    @Environment(\.dismiss) private var dismiss

    @State private var navPath: [Route] = []
    @State private var progress = BriefingProgress.idle
    @State private var running = false
    @State private var started = false
    @State private var noteId: String?
    @State private var errorText: String?
    @State private var runTask: Task<Void, Never>?
    @State private var previousIdleTimerDisabled = false

    private let engine = BriefingEngine()

    var body: some View {
        NavigationStack(path: $navPath) {
            Form {
                Section("Digest experiments") {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 10) {
                            if running {
                                ProgressView()
                            } else {
                                Image(systemName: errorText == nil ? "checkmark.circle" : "exclamationmark.triangle")
                                    .foregroundStyle(errorText == nil ? Color.green : Theme.danger)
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

                    if let errorText {
                        Text(errorText)
                            .font(.caption)
                            .foregroundStyle(Theme.danger)
                    }

                    if running {
                        Button(role: .destructive) {
                            runTask?.cancel()
                        } label: {
                            Label("Cancel", systemImage: "xmark.circle")
                        }
                    }

                    if let noteId {
                        Button {
                            navPath.append(.note(noteId))
                        } label: {
                            Label("Open comparison", systemImage: "doc.text")
                        }
                    }
                }

                Section {
                    Text("Each variant gets the same distilled notes, so differences come from the prompt/pipeline strategy alone. Distillations are cached — re-runs only pay for the digests.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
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

    private func startRun() {
        guard !running else { return }
        started = true
        running = true
        noteId = nil
        errorText = nil
        progress = BriefingProgress(
            stage: "Starting",
            detail: "Preparing digest experiments.",
            completed: 0,
            total: 0,
            indeterminate: true
        )
        previousIdleTimerDisabled = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true

        runTask = Task(priority: .utility) {
            let result = await engine.runExperiments(store: store) { newProgress in
                progress = newProgress
            }
            await MainActor.run {
                noteId = result.noteId
                errorText = result.error
                running = false
                if result.error != nil {
                    progress = BriefingProgress(
                        stage: "Stopped", detail: result.error ?? "",
                        completed: 0, total: 0, indeterminate: false
                    )
                }
                UIApplication.shared.isIdleTimerDisabled = previousIdleTimerDisabled
            }
        }
    }
}
