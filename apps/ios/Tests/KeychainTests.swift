import Foundation
import Security
import Testing
@testable import FutoNotesNative

// Keychain (Sources/Keychain.swift) persists the single sync password so the app
// can auto-reconnect after a force-quit / cold relaunch (SyncManager.restoreSession)
// without the user re-entering it. These tests pin two things:
//
//   1. The round-trip contract through `Keychain.syncPassword` — set/read/clear,
//      last-write-wins on overwrite, and that an empty string round-trips
//      DISTINCTLY from nil (set "" reads back "", not nil; nil clears the item).
//      A regression in the get/set glue (e.g. swallowing empties, or write() not
//      replacing the prior item) would silently break auto-reconnect.
//
//   2. The dev/prod service-string SEPARATION (F10): Debug builds key the keychain
//      item under "com.futo.notes.dev.sync" and Release under "com.futo.notes.sync"
//      so a dev build can never read/overwrite a production sync credential. We
//      assert against the SAME `#if FUTO_DEBUG_BUILD` condition the production code
//      selects the value with — NOT a hard-coded literal — so the test tracks the
//      split instead of needing a hand-edit whenever it changes. The test bundle
//      compiles with FUTO_DEBUG_BUILD defined (project.yml), so the dev branch is
//      what actually runs here; the #else arm documents/guards the Release contract.
//
// `Keychain.service` is `internal` (TEST-5 widened it from `private`) precisely so
// the separation assertion can read it via `@testable import FutoNotesNative` (this
// is a hosted test bundle; the host app owns the symbols).
//
// SIGNING NOTE: keychain access requires an `application-identifier` entitlement,
// which only a SIGNED build carries. The headless simulator build here is unsigned
// (CODE_SIGNING_ALLOWED=NO), so every SecItem call returns errSecMissingEntitlement
// (-34018) regardless of host app. The three round-trip tests therefore guard on
// `.enabled(if: Self.keychainAvailable)`: they RUN on a signed build (a real device,
// or a signed simulator build) and are SKIPPED — not failed — on this unsigned path.
// The dev/prod service-separation test is a pure string check and always runs.
//
// `.security` is the cross-suite tag declared in FutoAssetSchemeHandlerTests.swift
// (TEST-3, the canonical first user in this bundle). We REFERENCE it here and must
// NOT redeclare it — a second `@Tag static var security` in the same bundle is a
// redeclaration error.
//
// The suite is `.serialized` and uses a class so `init`/`deinit` can bracket every
// test with a clean keychain item: all tests mutate the SAME global generic-password
// item (one service+account), so they must not interleave and each must start/end
// from a known-empty state for order-independent, repeatable runs.

// Not @MainActor: every symbol touched here (Keychain's nonisolated static
// `syncPassword`/`service`, all backed by SecItem* C calls) is nonisolated and
// Sendable-safe, so the suite needs no actor isolation. A class (not a struct) is
// used solely for `deinit` cleanup; `.serialized` keeps the shared keychain item
// from racing across tests.
@Suite(.serialized, .tags(.security))
final class KeychainTests {
    /// Whether this process can actually use the keychain. On an unsigned build
    /// (the headless simulator path, CODE_SIGNING_ALLOWED=NO) there is no
    /// `application-identifier` entitlement, so SecItem returns -34018 and the
    /// round-trip tests can't run — they require a signed build (device / signed
    /// sim). Probes once with a throwaway item; skips (not fails) when false.
    static let keychainAvailable: Bool = {
        let probe: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "com.futo.notes.test.keychain-probe",
            kSecAttrAccount as String: "probe",
            kSecValueData as String: Data("x".utf8),
        ]
        SecItemDelete(probe as CFDictionary)
        let status = SecItemAdd(probe as CFDictionary, nil)
        SecItemDelete(probe as CFDictionary)
        return status == errSecSuccess
    }()

    /// Start each test from a known-empty keychain so set/read assertions are
    /// independent of any item a prior test (or a prior run) left behind.
    init() {
        Keychain.syncPassword = nil
    }

    /// Leave no residue: clear the item after each test so repeated runs and the
    /// surrounding test process see a clean slate.
    deinit {
        Keychain.syncPassword = nil
    }

    /// set → read → clear: storing a password reads it back verbatim, and setting
    /// nil removes the item so a subsequent read is nil.
    @Test(.enabled(if: Self.keychainAvailable)) func roundTripStoreReadClear() {
        Keychain.syncPassword = "p"
        #expect(Keychain.syncPassword == "p")

        Keychain.syncPassword = nil
        #expect(Keychain.syncPassword == nil)
    }

    /// Overwrite is last-write-wins: write() deletes any existing item before
    /// adding the new one, so a second store fully replaces the first (no stale
    /// SecItemAdd duplicate, no read of the old value).
    @Test(.enabled(if: Self.keychainAvailable)) func overwriteKeepsLatestValue() {
        Keychain.syncPassword = "a"
        Keychain.syncPassword = "b"
        #expect(Keychain.syncPassword == "b")
    }

    /// An empty string is a real, distinct stored value — not a synonym for
    /// "nothing stored". Storing "" must read back "" (the get/set glue must not
    /// collapse empties to nil), and only an explicit nil clears the item.
    @Test(.enabled(if: Self.keychainAvailable)) func emptyStringRoundTripsDistinctlyFromNil() {
        Keychain.syncPassword = ""
        #expect(Keychain.syncPassword == "")
        #expect(Keychain.syncPassword != nil)

        Keychain.syncPassword = nil
        #expect(Keychain.syncPassword == nil)
    }

    /// Dev/prod service separation (F10). Assert against the SAME
    /// `#if FUTO_DEBUG_BUILD` condition the production code selects the service
    /// with, so the test tracks the split rather than pinning a literal. The
    /// suffix is the load-bearing invariant: ".dev.sync" for Debug, ".sync" for
    /// Release — and the two must never be equal so the credentials can't collide.
    @Test func serviceStringIsConfigSeparated() {
        #if FUTO_DEBUG_BUILD
        #expect(Keychain.service.hasSuffix(".dev.sync"))
        #expect(Keychain.service == "com.futo.notes.dev.sync")
        #else
        #expect(Keychain.service.hasSuffix(".sync"))
        #expect(Keychain.service.hasSuffix(".dev.sync") == false)
        #expect(Keychain.service == "com.futo.notes.sync")
        #endif
    }
}
