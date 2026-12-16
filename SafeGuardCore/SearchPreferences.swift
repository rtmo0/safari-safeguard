//
//  SearchPreferences.swift
//  SafeGuardCore
//
//  Searches typed in Safari's address bar: sent to a search engine of the
//  user's choice, or, with a "bang" such as `!yt cats` or `cats !w`, straight
//  to a site's own search. Safari always searches one of its built-in
//  engines first; the extension sees that URL (RegexRedirectPreference's
//  address-bar patterns) and replaces it before the page loads.
//

import Foundation

public enum SearchPreferences {
    public struct Engine: Identifiable, Hashable, Sendable {
        public let id: String
        public let name: String
        /// `%s` stands for the query.
        public let template: String
    }

    /// Engines a search can go to instead of Safari's.
    public static let engines: [Engine] = [
        Engine(id: "google", name: "Google", template: "https://www.google.com/search?q=%s"),
        Engine(id: "duckduckgo", name: "DuckDuckGo", template: "https://duckduckgo.com/?q=%s"),
        Engine(id: "bing", name: "Bing", template: "https://www.bing.com/search?q=%s"),
        Engine(id: "yandex", name: "Яндекс", template: "https://yandex.ru/search/?text=%s"),
        Engine(id: "kagi", name: "Kagi", template: "https://kagi.com/search?q=%s"),
        Engine(id: "brave", name: "Brave Search", template: "https://search.brave.com/search?q=%s"),
        Engine(id: "startpage", name: "Startpage", template: "https://www.startpage.com/do/search?query=%s"),
        Engine(id: "ecosia", name: "Ecosia", template: "https://www.ecosia.org/search?q=%s"),
        Engine(id: "perplexity", name: "Perplexity", template: "https://www.perplexity.ai/search?q=%s"),
        Engine(id: "chatgpt", name: "ChatGPT", template: "https://chatgpt.com/?q=%s&hints=search"),
    ]

    public static let customEngineID = "custom"
    /// What stands for the query in a template.
    public static let placeholder = "%s"

    public struct Bang: Codable, Identifiable, Hashable, Sendable {
        public var id: UUID
        /// Without the `!`, lowercase.
        public var trigger: String
        public var name: String
        public var template: String

        public init(id: UUID = UUID(), trigger: String, name: String, template: String) {
            self.id = id
            self.trigger = trigger
            self.name = name
            self.template = template
        }

        public var normalizedTrigger: String {
            trigger.trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "!")).lowercased()
        }
    }

    public static let builtinBangs: [Bang] = [
        ("g", "Google", "https://www.google.com/search?q=%s"),
        ("gi", "Google Images", "https://www.google.com/search?tbm=isch&q=%s"),
        ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q=%s"),
        ("b", "Bing", "https://www.bing.com/search?q=%s"),
        ("ya", "Яндекс", "https://yandex.ru/search/?text=%s"),
        ("k", "Kagi", "https://kagi.com/search?q=%s"),
        ("br", "Brave Search", "https://search.brave.com/search?q=%s"),
        ("sp", "Startpage", "https://www.startpage.com/do/search?query=%s"),
        ("yt", "YouTube", "https://www.youtube.com/results?search_query=%s"),
        ("w", "Wikipedia", "https://en.wikipedia.org/wiki/Special:Search?search=%s"),
        ("wru", "Википедия", "https://ru.wikipedia.org/wiki/Special:Search?search=%s"),
        ("gpt", "ChatGPT", "https://chatgpt.com/?q=%s"),
        ("cl", "Claude", "https://claude.ai/new?q=%s"),
        ("p", "Perplexity", "https://www.perplexity.ai/search?q=%s"),
        ("gh", "GitHub", "https://github.com/search?q=%s&type=repositories"),
        ("so", "Stack Overflow", "https://stackoverflow.com/search?q=%s"),
        ("mdn", "MDN", "https://developer.mozilla.org/search?q=%s"),
        ("ad", "Apple Developer", "https://developer.apple.com/search/?q=%s"),
        ("npm", "npm", "https://www.npmjs.com/search?q=%s"),
        ("r", "Reddit", "https://www.reddit.com/search/?q=%s"),
        ("x", "X", "https://x.com/search?q=%s"),
        ("hn", "Hacker News", "https://hn.algolia.com/?q=%s"),
        ("gm", "Google Maps", "https://www.google.com/maps/search/%s"),
        ("am", "Apple Maps", "https://maps.apple.com/?q=%s"),
        ("ym", "Яндекс Карты", "https://yandex.ru/maps/?text=%s"),
        ("tr", "Google Translate", "https://translate.google.com/?sl=auto&tl=ru&op=translate&text=%s"),
        ("music", "Apple Music", "https://music.apple.com/search?term=%s"),
        ("amz", "Amazon", "https://www.amazon.com/s?k=%s"),
        ("oz", "Ozon", "https://www.ozon.ru/search/?text=%s"),
        ("wb", "Wildberries", "https://www.wildberries.ru/catalog/0/search.aspx?search=%s"),
        ("ymk", "Яндекс Маркет", "https://market.yandex.ru/search?text=%s"),
        ("imdb", "IMDb", "https://www.imdb.com/find/?q=%s"),
        ("kp", "Кинопоиск", "https://www.kinopoisk.ru/index.php?kp_query=%s"),
        ("hh", "hh.ru", "https://hh.ru/search/vacancy?text=%s"),
        ("scholar", "Google Scholar", "https://scholar.google.com/scholar?q=%s"),
        ("arxiv", "arXiv", "https://arxiv.org/search/?query=%s&searchtype=all"),
    ].map { Bang(trigger: $0.0, name: $0.1, template: $0.2) }

    public struct Settings: Codable, Equatable, Sendable {
        /// Send every address-bar search to `engineID` instead of Safari's engine.
        public var redirectEnabled = false
        public var engineID = "duckduckgo"
        public var customTemplate = ""
        public var bangsEnabled = true
        /// Triggers of built-in bangs the user turned off.
        public var disabledBuiltins: [String] = []
        public var customBangs: [Bang] = []

        public init() {}

        public var engineTemplate: String? {
            guard redirectEnabled else { return nil }
            if engineID == SearchPreferences.customEngineID {
                return SearchPreferences.isValidTemplate(customTemplate) ? customTemplate.trimmingCharacters(in: .whitespaces) : nil
            }
            return SearchPreferences.engines.first { $0.id == engineID }?.template
        }

        /// Every active bang by trigger: the user's own win over built-in ones with the same trigger.
        public var activeBangs: [String: String] {
            guard bangsEnabled else { return [:] }
            var bangs: [String: String] = [:]
            for bang in SearchPreferences.builtinBangs where !disabledBuiltins.contains(bang.trigger) {
                bangs[bang.trigger] = bang.template
            }
            for bang in customBangs where !bang.normalizedTrigger.isEmpty && SearchPreferences.isValidTemplate(bang.template) {
                bangs[bang.normalizedTrigger] = bang.template.trimmingCharacters(in: .whitespaces)
            }
            return bangs
        }
    }

    public static func isValidTemplate(_ template: String) -> Bool {
        let trimmed = template.trimmingCharacters(in: .whitespaces)
        guard trimmed.contains("%s"), let url = URL(string: trimmed.replacingOccurrences(of: "%s", with: "q")) else { return false }
        return url.scheme == "https" || url.scheme == "http"
    }

    // MARK: Storage

    private static let storageKey = "safeguard.search.settings.v1"

    public static func load(groupIdentifier: String = GroupIdentifier.shared.value) -> Settings {
        guard let data = UserDefaults(suiteName: groupIdentifier)?.data(forKey: storageKey),
              let settings = try? JSONDecoder().decode(Settings.self, from: data) else { return Settings() }
        return settings
    }

    public static func save(_ settings: Settings, groupIdentifier: String = GroupIdentifier.shared.value) {
        guard let data = try? JSONEncoder().encode(settings) else { return }
        UserDefaults(suiteName: groupIdentifier)?.set(data, forKey: storageKey)
    }

    // MARK: For the extension

    /// What `background.js` needs: the address-bar URLs to look at, where a plain search goes, and the bangs.
    public static func extensionPayload(paused: Bool = false, groupIdentifier: String = GroupIdentifier.shared.value) -> [String: Any] {
        let settings = load(groupIdentifier: groupIdentifier)
        let template = settings.engineTemplate
        let bangs = settings.activeBangs
        return [
            "enabled": !paused && (template != nil || !bangs.isEmpty),
            "sources": RegexRedirectPreference.SafariSearchEngine.allCases.map(\.addressBarPattern),
            "engine": template ?? "",
            "bangs": bangs,
        ]
    }

    // MARK: Resolving (mirrors background.js)

    /// Where a query goes: a bang's site, the chosen engine, or nil to leave Safari's search alone.
    public static func resolve(_ query: String, settings: Settings) -> URL? {
        let words = query.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
        let bangs = settings.activeBangs
        if let index = words.firstIndex(where: { $0.count > 1 && $0.hasPrefix("!") && bangs[String($0.dropFirst()).lowercased()] != nil }) {
            let template = bangs[String(words[index].dropFirst()).lowercased()]!
            var rest = words
            rest.remove(at: index)
            return fill(template, with: rest.joined(separator: " "))
        }
        return settings.engineTemplate.flatMap { fill($0, with: query) }
    }

    static func fill(_ template: String, with query: String) -> URL? {
        if query.trimmingCharacters(in: .whitespaces).isEmpty {
            // A bang alone opens the site.
            guard let url = URL(string: template.replacingOccurrences(of: "%s", with: "")),
                  let scheme = url.scheme, let host = url.host else { return nil }
            return URL(string: "\(scheme)://\(host)/")
        }
        // As encodeURIComponent: ASCII letters and digits and -_.!~*'() stay, everything else is encoded.
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.!~*'()")
        let encoded = query.addingPercentEncoding(withAllowedCharacters: allowed) ?? query
        return URL(string: template.replacingOccurrences(of: "%s", with: encoded))
    }
}
