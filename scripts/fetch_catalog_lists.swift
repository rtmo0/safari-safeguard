import Foundation
import SafeGuardCore

/// Downloads every catalog list and preprocesses it as the app does
/// (`!#if`, `!#include`), for `scripts/build-dnr-rulesets.sh`.
/// Usage: fetch_catalog_lists OUTDIR
/// Writes OUTDIR/<id>.txt and OUTDIR/catalog.tsv (id, URL, name per line).
@main
struct FetchCatalogLists {
    static func main() async throws {
        guard CommandLine.arguments.count == 2 else {
            FileHandle.standardError.write(Data("usage: fetch_catalog_lists OUTDIR\n".utf8))
            exit(2)
        }
        let out = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let lists = FilterListLoader().getDefaultFilterLists()
        let preprocessor = FilterPreprocessor()
        var catalog: [String] = []
        var seen = Set<String>()
        for list in lists {
            let id = rulesetID(list.name)
            guard seen.insert(id).inserted else { continue }
            do {
                var request = URLRequest(url: list.url, timeoutInterval: 120)
                request.setValue("Safe Guard ruleset builder", forHTTPHeaderField: "User-Agent")
                let (data, response) = try await URLSession.shared.data(for: request)
                guard (response as? HTTPURLResponse)?.statusCode == 200 else {
                    print("skip \(list.name): HTTP \((response as? HTTPURLResponse)?.statusCode ?? 0)")
                    continue
                }
                let text = await preprocessor.preprocess(content: String(decoding: data, as: UTF8.self), listURL: list.url)
                try Data(text.utf8).write(to: out.appendingPathComponent("\(id).txt"))
                catalog.append([id, list.url.absoluteString, list.name].joined(separator: "\t"))
                print("ok \(id)")
            } catch {
                print("skip \(list.name): \(error.localizedDescription)")
            }
        }
        try Data((catalog.joined(separator: "\n") + "\n").utf8).write(to: out.appendingPathComponent("catalog.tsv"))
    }

    /// A stable manifest ruleset id from a list's name.
    static func rulesetID(_ name: String) -> String {
        let folded = name.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: Locale(identifier: "en_US_POSIX"))
        var id = ""
        for scalar in folded.unicodeScalars {
            if CharacterSet.alphanumerics.contains(scalar), scalar.isASCII {
                id.unicodeScalars.append(scalar)
            } else if !id.isEmpty, !id.hasSuffix("-") {
                id.append("-")
            }
        }
        while id.hasSuffix("-") { id.removeLast() }
        return "list-" + id
    }
}
