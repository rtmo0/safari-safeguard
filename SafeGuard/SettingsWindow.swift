import SwiftUI

/// The panes of the Settings window, in toolbar order.
enum SettingsPane: String, CaseIterable, Identifiable {
    case general, protection, network, websites, search, media, updates, backup, advanced

    var id: String { rawValue }

    var title: LocalizedStringKey {
        switch self {
        case .general: return "General"
        case .protection: return "Protection"
        case .network: return "Network"
        case .websites: return "Websites"
        case .search: return "Search"
        case .media: return "Media"
        case .updates: return "Updates"
        case .backup: return "Backup"
        case .advanced: return "Advanced"
        }
    }

    var systemImage: String {
        switch self {
        case .general: return "gearshape"
        case .protection: return "shield.lefthalf.filled"
        case .network: return "network"
        case .websites: return "globe"
        case .search: return "magnifyingglass"
        case .media: return "music.note"
        case .updates: return "arrow.triangle.2.circlepath"
        case .backup: return "externaldrive"
        case .advanced: return "gearshape.2"
        }
    }
}

/// Which pane the Settings window shows, and any sheet a deep link asked for.
/// It outlives the window, so a request made before the window opens still lands.
@MainActor
final class SettingsRouter: ObservableObject {
    static let shared = SettingsRouter()

    @Published var pane: SettingsPane = .general
    @Published var siteOverridesRequest: SiteOverridesRequest?

    struct SiteOverridesRequest: Identifiable, Equatable {
        let id = UUID()
        let host: String?
    }

    func showSiteOverrides(host: String?) {
        pane = .websites
        siteOverridesRequest = SiteOverridesRequest(host: host)
    }
}

/// Safari's settings layout: a column of right-aligned labels ending in a colon,
/// with the controls lined up to their right.
struct SettingsPaneLayout<Content: View>: View {
    static var labelWidth: CGFloat { 170 }
    @ViewBuilder let content: Content

    var body: some View {
        // The window has the column's size; a long pane scrolls.
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                content
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 16)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            // The window is as tall as the pane (within the column's bounds).
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                SettingsHeight.shared.content = height
            }
        }
        .frame(minWidth: 300, idealWidth: WindowStack.width, minHeight: 200, idealHeight: 480)
    }
}

/// Settings tells the window column how tall it wants to be: the header and
/// pane strip plus the open pane's content.
@MainActor
final class SettingsHeight {
    static let shared = SettingsHeight()
    var chrome: CGFloat = 0 { didSet { report() } }
    var content: CGFloat = 0 { didSet { report() } }

    private func report() {
        guard chrome > 0, content > 0 else { return }
        WindowStack.shared.setPreferredHeight(chrome + content, rank: 0)
    }
}

struct SettingsRow<Content: View>: View {
    let label: LocalizedStringKey?
    @ViewBuilder let content: Content

    init(_ label: LocalizedStringKey?, @ViewBuilder content: () -> Content) {
        self.label = label
        self.content = content()
    }

    var body: some View {
        // Narrow window: the label sits over its controls.
        VStack(alignment: .leading, spacing: 6) {
            if let label {
                Text(label)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            VStack(alignment: .leading, spacing: 6) {
                content
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// A checkbox with an optional footnote under its title, indented to the title.
struct SettingsCheckbox: View {
    let title: LocalizedStringKey
    @Binding var isOn: Bool
    var note: Text? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Toggle(title, isOn: $isOn)
                .toggleStyle(.checkbox)
            if let note {
                SettingsNote(note)
                    .padding(.leading, 20)
            }
        }
    }
}

/// Small gray explanatory text.
struct SettingsNote: View {
    let text: Text

    init(_ text: Text) { self.text = text }
    init(_ key: LocalizedStringKey) { self.text = Text(key) }

    var body: some View {
        text
            .font(.callout)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// A thin rule between groups of rows, as Safari draws.
struct SettingsDivider: View {
    var body: some View {
        Divider().padding(.vertical, 4)
    }
}

/// A page that used to be pushed inside Settings, shown as a sheet with Done.
struct SettingsSheet<Content: View>: View {
    @Environment(\.dismiss) private var dismiss
    @ViewBuilder let content: Content

    var body: some View {
        CompatibleNavigationStack {
            content
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { dismiss() }
                            .keyboardShortcut(.defaultAction)
                    }
                }
        }
        .frame(minWidth: 340, idealWidth: 360, minHeight: 420, idealHeight: 560)
    }
}

/// The panes as a row of icons; the chosen one is highlighted.
struct SettingsPaneStrip: View {
    @Binding var selection: SettingsPane

    var body: some View {
        HStack(spacing: 2) {
            ForEach(SettingsPane.allCases) { pane in
                Button { selection = pane } label: {
                    Image(systemName: pane.systemImage)
                        .font(.system(size: 14, weight: .medium))
                        .frame(maxWidth: .infinity, minHeight: 28)
                        .foregroundStyle(pane == selection ? Color.accentColor : Color.secondary)
                        .background {
                            if pane == selection {
                                RoundedRectangle(cornerRadius: 7, style: .continuous)
                                    .fill(Color.accentColor.opacity(0.16))
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(Text(pane.title))
            }
        }
    }
}
