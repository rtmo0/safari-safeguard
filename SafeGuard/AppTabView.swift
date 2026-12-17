import SwiftUI

@MainActor
final class AppTabSelection: ObservableObject {
    // Shared with incoming Safari links, including requests before ContentView appears.
    static let shared = AppTabSelection()
    static let settingsTab = 3
    @Published var value = 0
}

/// Owns selection invalidation while keeping the supplied page values unchanged.
struct AppTabView<Filters: View, Userscripts: View, Features: View, Preferences: View, Accessory: View>: View {
    @ObservedObject var selection: AppTabSelection
    let filters: Filters
    let userscripts: Userscripts
    let features: Features
    let settings: Preferences
    var secondTabTitle: LocalizedStringKey = "Userscripts"
    var tabBarIdentity: String = "advanced"
    var isBottomAccessoryEnabled: Bool = false
    let bottomAccessory: () -> Accessory

    init(
        selection: AppTabSelection,
        filters: Filters,
        userscripts: Userscripts,
        features: Features,
        settings: Preferences,
        secondTabTitle: LocalizedStringKey = "Userscripts",
        tabBarIdentity: String = "advanced",
        isBottomAccessoryEnabled: Bool = false,
        @ViewBuilder bottomAccessory: @escaping () -> Accessory
    ) {
        self.selection = selection
        self.filters = filters
        self.userscripts = userscripts
        self.features = features
        self.settings = settings
        self.secondTabTitle = secondTabTitle
        self.tabBarIdentity = tabBarIdentity
        self.isBottomAccessoryEnabled = isBottomAccessoryEnabled
        self.bottomAccessory = bottomAccessory
    }

    var body: some View {
        Group {
            if #available(macOS 26.0, *) {
                nativeTabs
            } else {
                legacyTabs
            }
        }
        .modifier(
            MacBottomAccessoryCompat(
                isEnabled: isBottomAccessoryEnabled,
                accessory: bottomAccessory
            )
        )
    }

    private var nativeTabs: some View {
        // Recreate the macOS 26 tab bar when the second tab's title changes
        // ("Extras" <-> "Userscripts") so AppKit does not leave a stale
        // selection pill rendered on the resized segment.
        TabView(selection: $selection.value) {
            filters
                .tag(0)
                .tabItem { Label("Filters", systemImage: "shield.lefthalf.filled") }
            userscripts
                .tag(1)
                .tabItem { Label(secondTabTitle, systemImage: "puzzlepiece.extension") }
            features
                .tag(2)
                .tabItem { Label("Features", systemImage: "square.grid.2x2") }
            settings
                .tag(AppTabSelection.settingsTab)
                .tabItem { Label("Settings", systemImage: "gearshape") }
        }
        .id(tabBarIdentity)
        .frame(minWidth: MacTabWindow.minimumWidth, idealWidth: MacTabWindow.minimumWidth, minHeight: 550, idealHeight: 720)
    }

    private var legacyTabs: some View {
        Group {
            switch selection.value {
            case 1:
                userscripts
            case 2:
                features
            case AppTabSelection.settingsTab:
                settings
            default:
                filters
            }
        }
        .frame(minWidth: 480, idealWidth: 540, minHeight: 550, idealHeight: 720)
        .toolbar {
            ToolbarItem(placement: .principal) {
                Picker("SafeGuard", selection: $selection.value) {
                    Text("Filters").tag(0)
                    Text(secondTabTitle).tag(1)
                    Text("Features").tag(2)
                    Text("Settings").tag(AppTabSelection.settingsTab)
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                .frame(width: 420)
            }
        }
    }
}

extension AppTabView where Accessory == EmptyView {
    init(
        selection: AppTabSelection,
        filters: Filters,
        userscripts: Userscripts,
        features: Features,
        settings: Preferences,
        secondTabTitle: LocalizedStringKey = "Userscripts"
    ) {
        self.init(
            selection: selection,
            filters: filters,
            userscripts: userscripts,
            features: features,
            settings: settings,
            secondTabTitle: secondTabTitle,
            isBottomAccessoryEnabled: false,
            bottomAccessory: { EmptyView() }
        )
    }
}


private struct MacBottomAccessoryCompat<Accessory: View>: ViewModifier {
    let isEnabled: Bool
    let accessory: () -> Accessory

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if isEnabled {
                    floatingAccessory
                        .padding(.horizontal, 20)
                        .padding(.bottom, 14)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .motion(.layout, value: isEnabled)
    }

    @ViewBuilder
    private var floatingAccessory: some View {
        if #available(macOS 26.0, *) {
            accessory()
                .glassEffect(.regular, in: .capsule)
        } else {
            accessory()
                .background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
        }
    }
}

enum MacTabWindow {
    /// Narrow enough for the toolbar and no narrower. Below it AppKit moved
    /// the tab picker into the overflow menu and packed the other buttons
    /// against it (#1000). The picker's segments share the widest title's
    /// width, about 1.2 times its width at the system font size, so longer
    /// localized titles widen the window instead of hiding the tabs.
    /// Measures both "Userscripts" and "Extras" so switching modes never resizes
    /// the window (#404).
    static let minimumWidth: CGFloat = {
        let font = NSFont.systemFont(ofSize: NSFont.systemFontSize)
        let widestTitle = ["Filters", "Userscripts", "Extras", "Features", "Settings"]
            .map { (String(localized: String.LocalizationValue($0)) as NSString).size(withAttributes: [.font: font]).width }
            .max() ?? 0
        // Four tabs, including Settings.
        return max(560, (290 + 4 * 1.2 * widestTitle).rounded(.up))
    }()
}
