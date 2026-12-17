//
//  SafeGuardApp.swift
//  Safe Guard
//
//  Created by Alexander Skula on 5/23/25.
//

import AppKit
import SafeGuardCore

@MainActor
enum SafeGuardLaunchSetup {
    static func run() async {
        await ProtobufDataManager.shared.waitUntilLoaded()
        await UserScriptManager.shared.waitUntilReady()
    }
}

@main
@MainActor
enum SafeGuardApp {
    static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.setActivationPolicy(.accessory)
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }
}
