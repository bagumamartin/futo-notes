import Foundation
import SwiftUI

/// Thin Swift wrapper over the Rust `SyncClient` (UniFFI). All sync/auth/E2EE
/// logic lives in Rust (crates/futo-notes-sync); this just drives it and
/// surfaces status to the UI.
@MainActor
final class SyncManager: ObservableObject {
    @Published var serverURL: String =
        UserDefaults.standard.string(forKey: "futo.serverURL") ?? "http://localhost:3005"
    @Published private(set) var connected = false
    @Published private(set) var status = "Not connected"
    @Published private(set) var busy = false
    @Published var lastError: String?

    /// The Rust client (holds token + vault key + object map in memory).
    private var client: SyncClient?

    private func summarize(_ s: SyncSummary) -> String {
        "Synced — ↑\(s.uploaded) ↓\(s.downloaded) ✕\(s.deleted) ⚠\(s.conflicts)"
    }

    /// Connect (login + unwrap vault key) then run an initial sync.
    func connectAndSync(notesRoot: String, password: String) async {
        busy = true
        lastError = nil
        status = "Connecting…"
        defer { busy = false }
        UserDefaults.standard.set(serverURL, forKey: "futo.serverURL")
        do {
            let c = SyncClient(notesRoot: notesRoot, serverUrl: serverURL)
            let info = try await c.connect(password: password)
            client = c
            connected = true
            status = "Connected (\(info.authMode)) · syncing…"
            let summary = try await c.syncNow()
            status = summarize(summary)
        } catch {
            connected = client != nil
            lastError = describe(error)
            status = "Error"
        }
    }

    /// Run a sync against an already-connected client.
    func syncNow() async {
        guard let c = client else { return }
        busy = true
        lastError = nil
        status = "Syncing…"
        defer { busy = false }
        do {
            let summary = try await c.syncNow()
            status = summarize(summary)
        } catch {
            lastError = describe(error)
            status = "Error"
        }
    }

    func disconnect() async {
        if let c = client { try? await c.disconnect() }
        client = nil
        connected = false
        status = "Not connected"
        lastError = nil
    }

    private func describe(_ error: Error) -> String {
        if let e = error as? SyncError {
            switch e {
            case .Http(let m): return "HTTP: \(m)"
            case .Crypto(let m): return "Crypto: \(m)"
            case .Io(let m): return "IO: \(m)"
            case .Auth(let m): return "Auth: \(m)"
            case .NotConnected: return "Not connected"
            }
        }
        return "\(error)"
    }
}
