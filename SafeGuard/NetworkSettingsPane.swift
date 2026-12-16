//
//  NetworkSettingsPane.swift
//  Safe Guard
//
//  Settings › Network: encrypted DNS for the whole Mac (DNS over HTTPS), set up
//  through Network Extension's DNS settings. macOS keeps the configuration; the
//  person turns it on in System Settings › Network › Filters.
//
//  It needs the Network Extension capability ("DNS Settings") on the app's ID
//  and in its provisioning profile. Without it macOS refuses the configuration,
//  and the pane says so.
//

import NetworkExtension
import SwiftUI

struct EncryptedDNSProvider: Identifiable {
    let id: String
    let name: String
    let detail: LocalizedStringKey
    let url: String
    let servers: [String]

    static let all: [EncryptedDNSProvider] = [
        .init(id: "adguard", name: "AdGuard DNS", detail: "Blocks ads and trackers for every app.",
              url: "https://dns.adguard-dns.com/dns-query", servers: ["94.140.14.14", "94.140.15.15", "2a10:50c0::ad1:ff", "2a10:50c0::ad2:ff"]),
        .init(id: "mullvad", name: "Mullvad DNS", detail: "Blocks ads and trackers; no logs.",
              url: "https://adblock.dns.mullvad.net/dns-query", servers: ["194.242.2.3", "2a07:e340::3"]),
        .init(id: "quad9", name: "Quad9", detail: "Blocks malicious domains; no logs.",
              url: "https://dns.quad9.net/dns-query", servers: ["9.9.9.9", "149.112.112.112", "2620:fe::fe", "2620:fe::9"]),
        .init(id: "cloudflare-security", name: "Cloudflare for Families", detail: "Blocks malware.",
              url: "https://security.cloudflare-dns.com/dns-query", servers: ["1.1.1.2", "1.0.0.2", "2606:4700:4700::1112", "2606:4700:4700::1002"]),
        .init(id: "cloudflare", name: "Cloudflare", detail: "Fast, blocks nothing.",
              url: "https://cloudflare-dns.com/dns-query", servers: ["1.1.1.1", "1.0.0.1", "2606:4700:4700::1111", "2606:4700:4700::1001"]),
    ]
}

@MainActor
final class EncryptedDNSController: ObservableObject {
    static let shared = EncryptedDNSController()

    @Published var providerID = UserDefaults.standard.string(forKey: "network.dns.provider") ?? "adguard" {
        didSet { UserDefaults.standard.set(providerID, forKey: "network.dns.provider") }
    }
    @Published var customURL = UserDefaults.standard.string(forKey: "network.dns.customURL") ?? "" {
        didSet { UserDefaults.standard.set(customURL, forKey: "network.dns.customURL") }
    }

    @Published private(set) var installed = false
    @Published private(set) var enabled = false
    @Published private(set) var installedURL: String?
    @Published private(set) var error: String?
    @Published private(set) var busy = false

    private var observer: NSObjectProtocol?

    func refresh() async {
        let manager = NEDNSSettingsManager.shared()
        do {
            try await manager.loadFromPreferences()
            let settings = manager.dnsSettings as? NEDNSOverHTTPSSettings
            installed = settings != nil
            installedURL = settings?.serverURL?.absoluteString
            enabled = manager.isEnabled
            error = nil
        } catch {
            installed = false
            enabled = false
            self.error = Self.describe(error)
        }
        if observer == nil {
            observer = NotificationCenter.default.addObserver(forName: .NEDNSSettingsConfigurationDidChange, object: nil, queue: .main) { _ in
                Task { @MainActor in await EncryptedDNSController.shared.refresh() }
            }
        }
    }

    /// Saves the chosen server as the Mac's encrypted DNS. macOS then lists it
    /// in System Settings › Network › Filters, where it is turned on.
    func install() async {
        busy = true
        defer { busy = false }
        let manager = NEDNSSettingsManager.shared()
        do {
            try await manager.loadFromPreferences()
            let settings: NEDNSOverHTTPSSettings
            if providerID == "custom" {
                guard let url = URL(string: customURL.trimmingCharacters(in: .whitespaces)), url.scheme == "https", url.host != nil else {
                    error = String(localized: "Enter a DNS-over-HTTPS address that starts with https://.")
                    return
                }
                settings = NEDNSOverHTTPSSettings(servers: [])
                settings.serverURL = url
            } else {
                guard let provider = EncryptedDNSProvider.all.first(where: { $0.id == providerID }) else { return }
                settings = NEDNSOverHTTPSSettings(servers: provider.servers)
                settings.serverURL = URL(string: provider.url)
            }
            manager.dnsSettings = settings
            manager.localizedDescription = "Safe Guard"
            try await manager.saveToPreferences()
            error = nil
        } catch {
            self.error = Self.describe(error)
        }
        await refresh()
    }

    func remove() async {
        busy = true
        defer { busy = false }
        let manager = NEDNSSettingsManager.shared()
        do {
            try await manager.loadFromPreferences()
            try await manager.removeFromPreferences()
            error = nil
        } catch {
            self.error = Self.describe(error)
        }
        await refresh()
    }

    private static func describe(_ error: Error) -> String {
        // Without the capability macOS answers that the configuration is
        // invalid or not permitted.
        if let dnsError = error as? NEDNSSettingsManagerError,
           dnsError == .configurationDisabled || dnsError == .configurationCannotBeRemoved {
            return error.localizedDescription
        }
        let domain = (error as NSError).domain
        if error is NEDNSSettingsManagerError || domain.hasPrefix("NE") || domain.contains("NetworkExtension") {
            return String(localized: "macOS did not allow the DNS configuration. This build of Safe Guard lacks the Network Extension (DNS Settings) capability.")
        }
        return error.localizedDescription
    }
}

struct NetworkSettingsPane: View {
    @ObservedObject private var dns = EncryptedDNSController.shared

    var body: some View {
        SettingsPaneLayout {
            SettingsRow("Encrypted DNS") {
                Picker("Server", selection: $dns.providerID) {
                    ForEach(EncryptedDNSProvider.all) { provider in
                        Text(provider.name).tag(provider.id)
                    }
                    Text("Other…").tag("custom")
                }
                .labelsHidden()
                .fixedSize()
                if dns.providerID == "custom" {
                    TextField("https://example.com/dns-query", text: $dns.customURL)
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: 280)
                } else if let provider = EncryptedDNSProvider.all.first(where: { $0.id == dns.providerID }) {
                    SettingsNote(provider.detail)
                }
                HStack(spacing: 8) {
                    Button(dns.installed ? "Use This Server" : "Set Up") {
                        Task { await dns.install() }
                    }
                    if dns.installed {
                        Button("Remove") { Task { await dns.remove() } }
                    }
                    if dns.busy { ProgressView().controlSize(.small) }
                }
                .disabled(dns.busy)
                SettingsNote("Every app's name lookups go encrypted to this server, so the network and your provider cannot see or change them.")
            }

            SettingsRow("Status") {
                if dns.installed {
                    Label(dns.enabled ? "On" : "Set up, turned off", systemImage: dns.enabled ? "checkmark.shield.fill" : "shield.slash")
                        .foregroundStyle(dns.enabled ? .green : .secondary)
                    if let url = dns.installedURL {
                        Text(url).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if !dns.enabled {
                        Button("Open Network Settings…") {
                            if let url = URL(string: "x-apple.systempreferences:com.apple.Network-Settings.extension") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                        SettingsNote("Turn on Safe Guard under Filters & Proxies (DNS).")
                    }
                } else {
                    Text("Not set up").foregroundStyle(.secondary)
                }
                if let error = dns.error {
                    Text(error).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .task { await dns.refresh() }
    }
}
