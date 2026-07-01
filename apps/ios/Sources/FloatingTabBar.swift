import SwiftUI
import UIKit

/// The four destinations in the bottom tab bar (order == left→right in the bar).
/// Mirrors the "App Concepts" Figma navbar: Search · Home · Recents · Settings.
/// (The concept's third slot was "Tabs" with an open-tab count; the native app
/// has no open-tabs model, so it's a Recently-opened list here.)
enum Tab: Int, CaseIterable, Hashable {
    case search, home, recents, settings

    var title: String {
        switch self {
        case .search: return "Search"
        case .home: return "Home"
        case .recents: return "Recents"
        case .settings: return "Settings"
        }
    }

    /// SF Symbol matching the concept's icon for each slot.
    var icon: String {
        switch self {
        case .search: return "magnifyingglass"
        case .home: return "house"
        case .recents: return "clock"
        case .settings: return "gearshape"
        }
    }
}

/// Shared layout constants for the floating bar. `reserve` is the bottom
/// content inset scroll views add so their last rows clear the floating bar.
enum TabBarMetrics {
    static let barHeight: CGFloat = 52
    static let reserve: CGFloat = 96
}

/// Thin wrapper over UIKit haptics so call sites don't build a generator each
/// time. Tab switches use SwiftUI's `.sensoryFeedback(.selection:)`; this is for
/// the compose FAB and other discrete actions.
enum Haptics {
    static func impact(_ style: UIImpactFeedbackGenerator.FeedbackStyle = .light) {
        let generator = UIImpactFeedbackGenerator(style: style)
        generator.prepare()
        generator.impactOccurred()
    }
}

/// The floating pill navbar + compose FAB from the Figma concept. Purely
/// presentational: it reports the selected tab back through `selection` and
/// raises the two create actions through closures the owner (RootTabView) wires
/// to its create dialogs.
struct FloatingTabBar: View {
    @Binding var selection: Tab
    var onNewNote: () -> Void
    var onNewFolder: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            pill
            fab
        }
        .padding(.horizontal, 8)
    }

    // MARK: Pill

    private var pill: some View {
        HStack(spacing: 0) {
            ForEach(Tab.allCases, id: \.self) { tab in
                TabBarButton(tab: tab, isSelected: selection == tab) {
                    selection = tab
                }
            }
        }
        .padding(4)
        .frame(maxWidth: .infinity)
        .frame(height: TabBarMetrics.barHeight)
        .background(Theme.floatingSurface, in: Capsule())
        .overlay(Capsule().strokeBorder(Theme.hairline, lineWidth: 0.75))
        .shadow(color: .black.opacity(0.1), radius: 4, x: 0, y: 4)
    }

    // MARK: Compose FAB

    private var fab: some View {
        // Tapping the FAB reveals the Note / Folder menu, mirroring the concept
        // where the FAB expands into a two-item create menu.
        Menu {
            Button(action: onNewNote) {
                Label("New Note", systemImage: "square.and.pencil")
            }
            Button(action: onNewFolder) {
                Label("New Folder", systemImage: "folder.badge.plus")
            }
        } label: {
            fabLabel
        }
        .accessibilityLabel("Create")
        .accessibilityIdentifier("nav-compose")
    }

    private var fabLabel: some View {
        ZStack {
            // Warm accent glow behind the button (concept's "TEST glow").
            Circle()
                .fill(Theme.accentGlow)
                .frame(width: 46, height: 46)
                .blur(radius: 14)
                .opacity(0.45)

            Circle()
                .fill(Theme.floatingSurface)
                .overlay(Circle().strokeBorder(Theme.hairline, lineWidth: 1))
                // Subtle glass top-highlight → bottom-shade, matching the
                // concept's inset shadows on the FAB.
                .overlay(
                    Circle().stroke(
                        LinearGradient(
                            colors: [.white.opacity(0.6), .clear, .black.opacity(0.06)],
                            startPoint: .top, endPoint: .bottom),
                        lineWidth: 1)
                )

            Image(systemName: "square.and.pencil")
                .font(.system(size: 22, weight: .regular))
                .foregroundStyle(Theme.primary)
        }
        .frame(width: TabBarMetrics.barHeight, height: TabBarMetrics.barHeight)
        .shadow(color: .black.opacity(0.12), radius: 6, x: 0, y: 4)
        .contentShape(Circle())
    }
}

/// A single tab inside the pill: stacked icon + label, wrapped in an accent
/// pill (with the little top dot indicator) when selected.
private struct TabBarButton: View {
    let tab: Tab
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: tab.icon)
                    .font(.system(size: 16, weight: .medium))
                    .frame(height: 16)
                Text(tab.title)
                    .font(.system(size: 12, weight: .medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
            }
            .foregroundStyle(isSelected ? Theme.accent : Theme.tabInactive)
            .frame(maxWidth: .infinity)
            .frame(height: 44)
            .background(alignment: .top) {
                if isSelected {
                    Capsule()
                        .fill(Theme.accentSoft)
                        .overlay(alignment: .top) {
                            // Accent dot indicator on the active tab.
                            Capsule()
                                .fill(Theme.accent)
                                .frame(width: 4, height: 2)
                                .padding(.top, 4)
                        }
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tab.title)
        .accessibilityIdentifier("tab-\(tab.title.lowercased())")
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }
}
