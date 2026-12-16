import Foundation
import Darwin
import os.log
import SafeGuardCore

let logger = Logger(subsystem: "com.rtmo0.SafeGuard.FilterUpdateAgent", category: "AutoUpdate")

Task {
    logger.info("Launch agent helper started")
    let success = await FilterAutoUpdateRunner.run(trigger: "LaunchAgent", timeout: 180)
    logger.info("Launch agent helper finished with success=\(success, privacy: .public)")
    exit(success ? EXIT_SUCCESS : EXIT_FAILURE)
}

dispatchMain()
