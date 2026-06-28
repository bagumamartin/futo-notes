import SwiftUI

/// The "magic wand" popup. Fetches an on-device title suggestion for the note,
/// shows it in an editable field with a couple of alternatives, and calls
/// `onAccept` with the chosen/edited title. Presented from NoteEditorView.
@available(iOS 26.0, *)
struct TitleSuggestionSheet: View {
    let noteBody: String
    let recentTitles: [String]
    /// Called with the final title when the user taps "Use Title".
    let onAccept: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var field = ""
    @State private var alternatives: [String] = []
    @State private var phase: Phase = .loading

    private enum Phase: Equatable { case loading, ready, failed(String) }

    var body: some View {
        NavigationStack {
            Group {
                switch phase {
                case .loading:
                    VStack(spacing: 14) {
                        ProgressView()
                        Text("Reading your note…")
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)

                case .failed(let message):
                    VStack(spacing: 14) {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.largeTitle).foregroundStyle(.secondary)
                        Text(message)
                            .multilineTextAlignment(.center)
                            .foregroundStyle(.secondary)
                            .padding(.horizontal)
                        Button("Try Again") { Task { await generate() } }
                            .buttonStyle(.borderedProminent)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)

                case .ready:
                    Form {
                        Section("Suggested title") {
                            TextField("Title", text: $field)
                                .font(.title3)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                        }
                        if !alternatives.isEmpty {
                            Section("Other ideas") {
                                ForEach(alternatives, id: \.self) { alt in
                                    Button {
                                        field = alt
                                    } label: {
                                        HStack {
                                            Text(alt)
                                            Spacer()
                                            if field == alt {
                                                Image(systemName: "checkmark").foregroundStyle(.tint)
                                            }
                                        }
                                    }
                                    .tint(.primary)
                                }
                            }
                        }
                        Section {
                            Button {
                                Task { await generate() }
                            } label: {
                                Label("Suggest another", systemImage: "wand.and.stars")
                            }
                        }
                    }
                }
            }
            .navigationTitle("Suggest a Title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Use Title") {
                        let t = field.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !t.isEmpty { onAccept(t) }
                        dismiss()
                    }
                    .disabled(field.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || phase != .ready)
                }
            }
        }
        .presentationDetents([.medium])
        .task { await generate() }
    }

    @MainActor
    private func generate() async {
        phase = .loading
        do {
            let s = try await TitleSuggestionService.suggest(body: noteBody, recentTitles: recentTitles)
            field = s.title
            alternatives = s.alternatives
            phase = .ready
        } catch {
            phase = .failed((error as? LocalizedError)?.errorDescription ?? "Couldn't suggest a title.")
        }
    }
}
