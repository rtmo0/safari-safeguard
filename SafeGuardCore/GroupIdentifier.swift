//
//  GroupIdentifier.swift
//  safari-blocker
//
//  Created by Andrey Meshkov on 01/02/2025.
//

import Foundation


/// GroupIdentifier provides access to the app group shared by the app and its
/// extensions.
///
/// The group carries the Team ID prefix. On macOS a team-prefixed group needs no
/// provisioning profile and does not trigger the "would like to access data from
/// other apps" prompt, so locally signed builds work without registering it.
public final class GroupIdentifier: @unchecked Sendable {
    /// Shared singleton instance of GroupIdentifier.
    public static let shared = GroupIdentifier()

    /// The app group identifier, as listed in every target's entitlements.
    public static let applicationGroup = "9RPGMR27AY.com.rtmo0.SafeGuard"

    /// The app group identifier string used to access the shared container.
    public let value: String

    /// Cached `UserDefaults` suite for the app group.
    public let sharedDefaults: UserDefaults?

    /// Cached shared container URL for the app group.
    public let sharedContainerURL: URL?

    private init() {
        value = Self.applicationGroup
        sharedDefaults = UserDefaults(suiteName: value)
        sharedContainerURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: value
        )
    }

    /// Returns the cached `UserDefaults` for the default group identifier, or creates
    /// a suite instance when an explicit custom identifier is provided (e.g. in tests).
    public func userDefaults(for groupIdentifier: String) -> UserDefaults? {
        groupIdentifier == value ? sharedDefaults : UserDefaults(suiteName: groupIdentifier)
    }

    /// Returns the cached container URL for the default group identifier, or queries
    /// `fileManager` when a custom identifier or custom `FileManager` is provided.
    public func containerURL(for groupIdentifier: String, fileManager: FileManager = .default) -> URL? {
        if groupIdentifier == value, fileManager === FileManager.default {
            return sharedContainerURL
        }
        return fileManager.containerURL(forSecurityApplicationGroupIdentifier: groupIdentifier)
    }
}
