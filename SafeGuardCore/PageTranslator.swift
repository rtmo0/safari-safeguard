//
//  PageTranslator.swift
//  SafeGuardCore
//
//  Translates short texts from web pages (video captions) with Apple's
//  Translation framework, on this Mac. Only language pairs already
//  downloaded are used; nothing goes to a server.
//

import Foundation
import NaturalLanguage
import Translation

public actor PageTranslator {
    public static let shared = PageTranslator()

    public struct Result: Sendable {
        public var texts: [String]
        public var source: String
        public var target: String
        /// The text is already in the target language.
        public var same: Bool
        public var error: String?
        /// The pair can be downloaded in System Settings; it is not yet.
        public var needsDownload = false
    }

    private var sessions: [String: TranslationSession] = [:]
    private var availability: [String: LanguageAvailability.Status] = [:]

    public func translate(_ texts: [String], context: String, target: String?) async -> Result {
        let targetLanguage = Locale.Language(identifier: target?.isEmpty == false ? target! : Self.preferredLanguage)
        let targetCode = targetLanguage.languageCode?.identifier ?? targetLanguage.minimalIdentifier
        let recognizer = NLLanguageRecognizer()
        recognizer.processString(context + "\n" + texts.joined(separator: "\n"))
        guard let detected = recognizer.dominantLanguage, detected != .undetermined else {
            return Result(texts: [], source: "", target: targetCode, same: false, error: "Could not tell the language.")
        }
        let source = Locale.Language(identifier: detected.rawValue)
        let sourceCode = source.languageCode?.identifier ?? detected.rawValue
        if sourceCode == targetCode {
            return Result(texts: texts, source: sourceCode, target: targetCode, same: true)
        }
        let key = "\(sourceCode)>\(targetCode)"
        let status: LanguageAvailability.Status
        if let known = availability[key], known == .installed {
            status = known
        } else {
            status = await LanguageAvailability().status(from: source, to: targetLanguage)
            availability[key] = status
        }
        guard status == .installed else {
            let names = "\(Self.name(sourceCode)) → \(Self.name(targetCode))"
            let message = status == .supported
                ? "Download \(names) in System Settings › General › Language & Region › Translation Languages."
                : "Translation \(names) is not available."
            var result = Result(texts: [], source: sourceCode, target: targetCode, same: false, error: message)
            result.needsDownload = status == .supported
            return result
        }
        let session = sessions[key] ?? TranslationSession(installedSource: source, target: targetLanguage)
        sessions[key] = session
        do {
            let requests = texts.enumerated().map { TranslationSession.Request(sourceText: $0.element, clientIdentifier: String($0.offset)) }
            let responses = try await session.translations(from: requests)
            var output = texts
            for response in responses {
                if let index = response.clientIdentifier.flatMap(Int.init), output.indices.contains(index) {
                    output[index] = response.targetText
                }
            }
            return Result(texts: output, source: sourceCode, target: targetCode, same: false)
        } catch {
            sessions[key] = nil
            return Result(texts: [], source: sourceCode, target: targetCode, same: false, error: error.localizedDescription)
        }
    }

    private static var preferredLanguage: String {
        Locale.preferredLanguages.first ?? "en"
    }

    private static func name(_ code: String) -> String {
        Locale.current.localizedString(forLanguageCode: code) ?? code
    }
}
