//
//  SafariProcessAvailability.swift
//  SafeGuardCore
//

import Foundation
import AppKit

/// macOS-only process checks for Safari and Safari Technology Preview.
public enum SafariProcessAvailability {
    /// True when Safari or Safari Technology Preview has a running, non-terminated instance.
    public static var isSafariOrTechnologyPreviewRunning: Bool {
        let bundleIdentifiers = [
            "com.apple.Safari",
            "com.apple.SafariTechnologyPreview"
        ]
        return bundleIdentifiers.contains { bundleIdentifier in
            NSRunningApplication.runningApplications(withBundleIdentifier: bundleIdentifier)
                .contains { !$0.isTerminated }
        }
    }
}
