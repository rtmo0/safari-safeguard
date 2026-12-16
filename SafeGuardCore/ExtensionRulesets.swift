import Foundation

/// Filter lists the Safe Guard extension blocks with bundled declarativeNetRequest
/// rulesets, so Safe Guard needs one content blocker.
///
/// Safari allows a content blocker 150,000 rules, and an extension the same for
/// all its DNR rules together (WebKit merges its rulesets into one rule list).
/// Lists that do not fit the blocker move to the extension, largest first,
/// when a release bundled a ruleset for them. Those rulesets were compiled when
/// the release was built, so they update with Safe Guard rather than daily.
public enum ExtensionRulesets {
    public struct Ruleset: Codable, Hashable, Sendable {
        /// The manifest's `rule_resources` id.
        public let id: String
        public let rules: Int
    }

    /// `dnr-rulesets.json` in SafeGuardCore's resources: catalog URL to the
    /// ruleset `scripts/build-dnr-rulesets.sh` compiled for it.
    struct Index: Decodable {
        let lists: [String: Ruleset]
    }

    public static let selectionFilename = "extension_rulesets.json"

    /// What the bundled rulesets may hold together; the rest of the 150,000 is
    /// for the extension's dynamic rules.
    public static let ruleBudget = 120_000
    /// Safari turns on at most 50 static rulesets; one is the CSP ruleset.
    public static let maxRulesets = 49

    private final class BundleMarker {}

    public static let bundledIndex: [String: Ruleset] = {
        let bundle = Bundle(for: BundleMarker.self)
        guard let url = bundle.url(forResource: "dnr-rulesets", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let index = try? JSONDecoder().decode(Index.self, from: data)
        else { return [:] }
        return index.lists
    }()

    /// `filters` split between the content blocker and the extension. With
    /// `index` empty, as in builds without bundled rulesets, every list stays
    /// in the blocker.
    public static func split(
        _ filters: [FilterList],
        index: [String: Ruleset] = bundledIndex,
        blockerBudget: Int = ContentBlockerMappingService.shardBudget,
        extensionBudget: Int = ruleBudget
    ) -> (blocker: [FilterList], extension: [(filter: FilterList, ruleset: Ruleset)]) {
        var load = filters.reduce(0) { $0 + max(0, $1.sourceRuleCount ?? 0) }
        guard load > blockerBudget, !index.isEmpty else { return (filters, []) }
        let candidates = filters
            .compactMap { filter in index[filter.url.absoluteString].map { (filter: filter, ruleset: $0) } }
            .sorted { ($0.filter.sourceRuleCount ?? 0, $1.ruleset.id) > ($1.filter.sourceRuleCount ?? 0, $0.ruleset.id) }
        var moved: [(filter: FilterList, ruleset: Ruleset)] = []
        var extensionRules = 0
        for candidate in candidates where load > blockerBudget && moved.count < maxRulesets {
            guard extensionRules + candidate.ruleset.rules <= extensionBudget else { continue }
            moved.append(candidate)
            extensionRules += candidate.ruleset.rules
            load -= max(0, candidate.filter.sourceRuleCount ?? 0)
        }
        let movedIDs = Set(moved.map(\.filter.id))
        return (filters.filter { !movedIDs.contains($0.id) }, moved)
    }

    /// Records the rulesets the extension turns on for `selectedFilters`.
    public static func saveSelection(for selectedFilters: [FilterList], containerURL: URL) throws {
        let ids = split(selectedFilters).extension.map(\.ruleset.id).sorted()
        try write(ids, containerURL: containerURL)
    }

    public static func clearSelection(containerURL: URL) throws {
        try write([], containerURL: containerURL)
    }

    /// The ruleset ids the extension should have on.
    public static func savedSelection(containerURL: URL) -> [String] {
        let url = containerURL.appendingPathComponent(selectionFilename, isDirectory: false)
        guard let data = try? Data(contentsOf: url),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let ids = object["enabled"] as? [String]
        else { return [] }
        return ids
    }

    private static func write(_ ids: [String], containerURL: URL) throws {
        let url = containerURL.appendingPathComponent(selectionFilename, isDirectory: false)
        let data = try JSONSerialization.data(withJSONObject: ["enabled": ids], options: [.sortedKeys])
        if (try? Data(contentsOf: url)) == data { return }
        try data.write(to: url, options: .atomic)
    }
}
