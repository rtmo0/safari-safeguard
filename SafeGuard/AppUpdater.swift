import Combine
import Sparkle
import SafeGuardCore

/// Self-updates from GitHub Releases through Sparkle.
///
/// The feed (`SUFeedURL`) is the `appcast.xml` attached to the latest release,
/// and every archive is signed with the EdDSA key named by `SUPublicEDKey`.
/// `scripts/release.sh` produces both.
@MainActor
final class AppUpdater: ObservableObject {
    static let shared = AppUpdater()

    @Published private(set) var canCheckForUpdates = false
    @Published var automaticallyChecksForUpdates: Bool {
        didSet { controller.updater.automaticallyChecksForUpdates = automaticallyChecksForUpdates }
    }

    private let controller: SPUStandardUpdaterController
    private var started = false

    private init() {
        controller = SPUStandardUpdaterController(
            startingUpdater: false,
            updaterDelegate: nil,
            userDriverDelegate: nil
        )
        automaticallyChecksForUpdates = controller.updater.automaticallyChecksForUpdates
        controller.updater.publisher(for: \.canCheckForUpdates)
            .receive(on: RunLoop.main)
            .assign(to: &$canCheckForUpdates)
    }

    /// Starts scheduled checks. Headless launches from the filter-update agent
    /// never show update UI, so they skip it.
    func startIfNeeded() {
        guard !started, !HeadlessLaunch.isHeadlessProcess else { return }
        started = true
        controller.startUpdater()
    }

    func checkForUpdates() {
        startIfNeeded()
        controller.checkForUpdates(nil)
    }
}
