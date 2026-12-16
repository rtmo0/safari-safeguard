import Foundation
@testable import SafeGuardCore

// How selected lists split between the one content blocker and the
// declarativeNetRequest rulesets bundled with the Safe Guard extension.

private func fail(_ message: String) -> Never {
    fputs("FAIL: \(message)\n", stderr)
    exit(1)
}

private func expectEqual<T: Equatable>(_ actual: T, _ expected: T, _ message: String) {
    if actual != expected { fail("\(message)\nactual: \(actual)\nexpected: \(expected)") }
}

@main
struct ExtensionRulesetsSuite {
    typealias Ruleset = ExtensionRulesets.Ruleset

    static func list(_ name: String, rules: Int) -> FilterList {
        var filter = FilterList(name: name, url: URL(string: "https://example.com/\(name).txt")!, category: .ads, isSelected: true)
        filter.sourceRuleCount = rules
        return filter
    }

    static func index(_ entries: [(String, Int)]) -> [String: Ruleset] {
        Dictionary(uniqueKeysWithValues: entries.map { ("https://example.com/\($0.0).txt", Ruleset(id: "list-\($0.0)", rules: $0.1)) })
    }

    static func main() throws {
        let a = list("a", rules: 60_000), b = list("b", rules: 50_000), c = list("c", rules: 40_000), d = list("d", rules: 30_000)
        let bundled = index([("a", 55_000), ("b", 48_000), ("c", 39_000)])

        // Everything fits: nothing moves.
        var split = ExtensionRulesets.split([a, b], index: bundled, blockerBudget: 150_000, extensionBudget: 120_000)
        expectEqual(split.blocker.map(\.name), ["a", "b"], "lists that fit stay in the blocker")
        expectEqual(split.extension.count, 0, "no rulesets when the blocker has room")

        // Over budget: the largest bundled list moves first, until the blocker fits.
        split = ExtensionRulesets.split([a, b, c, d], index: bundled, blockerBudget: 150_000, extensionBudget: 120_000)
        expectEqual(split.extension.map(\.ruleset.id), ["list-a"], "the largest list moves")
        expectEqual(split.blocker.map(\.name), ["b", "c", "d"], "the rest keep their order")

        // The extension budget is respected: a ruleset that does not fit is skipped.
        split = ExtensionRulesets.split([a, b, c, d], index: bundled, blockerBudget: 40_000, extensionBudget: 100_000)
        expectEqual(split.extension.map(\.ruleset.id), ["list-a", "list-c"], "rulesets stay within the extension budget")
        expectEqual(split.blocker.map(\.name), ["b", "d"], "lists that do not fit anywhere stay in the blocker")

        // Lists without a bundled ruleset never move; an empty index moves nothing.
        split = ExtensionRulesets.split([d, list("e", rules: 200_000)], index: bundled, blockerBudget: 150_000, extensionBudget: 120_000)
        expectEqual(split.extension.count, 0, "only bundled lists move")
        split = ExtensionRulesets.split([a, b, c, d], index: [:], blockerBudget: 1, extensionBudget: 120_000)
        expectEqual(split.extension.count, 0, "builds without rulesets keep every list in the blocker")

        // The selection file round-trips and clears.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        expectEqual(ExtensionRulesets.savedSelection(containerURL: dir), [], "no file means no rulesets")
        try ExtensionRulesets.clearSelection(containerURL: dir)
        expectEqual(ExtensionRulesets.savedSelection(containerURL: dir), [], "a cleared selection is empty")

        print("PASS extension-rulesets")
    }
}
