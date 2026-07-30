import Foundation
import Testing

@testable import FutoNotesNative

@Suite("Editor WebView navigation policy")
struct EditorNavigationDecisionTests {
  @Test("allows the bundled editor file load")
  func allowsEditorFileLoad() throws {
    let url = try #require(URL(string: "file:///app/editor.html"))

    #expect(editorNavigationDecision(for: url, isMainFrame: true) == .allow)
  }

  @Test("allows about:blank for the missing-editor fallback")
  func allowsAboutBlankFallback() throws {
    let url = try #require(URL(string: "about:blank"))

    #expect(editorNavigationDecision(for: url, isMainFrame: true) == .allow)
  }

  @Test("opens HTTP and HTTPS main-frame navigations externally")
  func opensHttpAndHttpsMainFramesExternally() throws {
    let externalUrls = [
      try #require(URL(string: "http://example.com/note")),
      try #require(URL(string: "https://example.com/note")),
    ]

    for url in externalUrls {
      #expect(
        editorNavigationDecision(for: url, isMainFrame: true)
          == .openExternally(url)
      )
    }
  }

  @Test("opens mail and telephone links externally")
  func opensMailAndTelephoneLinksExternally() throws {
    let externalUrls = [
      try #require(URL(string: "mailto:notes@example.com")),
      try #require(URL(string: "tel:+15551234567")),
    ]

    for url in externalUrls {
      #expect(
        editorNavigationDecision(for: url, isMainFrame: true)
          == .openExternally(url)
      )
    }
  }

  @Test("denies unsafe and unknown main-frame schemes")
  func deniesUnsafeAndUnknownMainFrameSchemes() throws {
    let deniedUrls = [
      try #require(URL(string: "javascript:alert(1)")),
      try #require(URL(string: "data:text/html,away")),
      try #require(URL(string: "futo-custom://editor/away")),
    ]

    for url in deniedUrls {
      #expect(editorNavigationDecision(for: url, isMainFrame: true) == .deny)
    }
  }

  @Test("denies a main-frame navigation without a URL")
  func deniesMissingMainFrameUrl() {
    #expect(editorNavigationDecision(for: nil, isMainFrame: true) == .deny)
  }

  @Test("allows non-main-frame loads without changing existing behavior")
  func allowsNonMainFrameLoad() throws {
    let url = try #require(URL(string: "futo-asset://image.png"))

    #expect(editorNavigationDecision(for: url, isMainFrame: false) == .allow)
  }
}
