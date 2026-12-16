//
//  ContentBlockerTargets.swift
//  Safe Guard
//
//  Created by Alexander Skula on 5/25/25.
//

import Foundation

public enum Platform: Sendable {
    case macOS
}

public struct ContentBlockerTargetInfo: Hashable, Sendable {
    /// Stable slot index shown to users (e.g. "Safe Guard Blocker 1").
    public let slot: Int
    public let platform: Platform
    public let bundleIdentifier: String
    public let rulesFilename: String
    public let displayName: String

    init(slot: Int, platform: Platform, bundleIdentifier: String, rulesFilename: String, displayName: String) {
        self.slot = slot
        self.platform = platform
        self.bundleIdentifier = bundleIdentifier
        self.rulesFilename = rulesFilename
        self.displayName = displayName
    }

    // Implement Hashable
    public func hash(into hasher: inout Hasher) {
        hasher.combine(bundleIdentifier)
    }

    public static func == (lhs: ContentBlockerTargetInfo, rhs: ContentBlockerTargetInfo) -> Bool {
        lhs.bundleIdentifier == rhs.bundleIdentifier
    }
}

public class ContentBlockerTargetManager {
    public static let shared = ContentBlockerTargetManager()

    public let targets: [ContentBlockerTargetInfo]

    private init() {
        // One content blocker; lists past its limit go to the Safe Guard
        // extension's declarativeNetRequest rulesets.
        targets = [
            ContentBlockerTargetInfo(slot: 1, platform: .macOS, bundleIdentifier: "com.rtmo0.SafeGuard.Blocker-Ads", rulesFilename: "rules_ads_macos.json", displayName: "Safe Guard Blocker")
        ]
    }
    
    public func allTargets(forPlatform platform: Platform) -> [ContentBlockerTargetInfo] {
        targets.filter { $0.platform == platform }.sorted { $0.slot < $1.slot }
    }

    public func targetInfo(forBundleIdentifier bundleIdentifier: String, platform: Platform) -> ContentBlockerTargetInfo? {
        targets.first { $0.platform == platform && $0.bundleIdentifier == bundleIdentifier }
    }
}
