//
//  SearchSettingsPane.swift
//  Safe Guard
//
//  Settings › Search: where Safari's address-bar searches go, and the bangs.
//

import SafeGuardCore
import SwiftUI

@MainActor
final class SearchSettingsModel: ObservableObject {
    @Published var settings: SearchPreferences.Settings {
        didSet { SearchPreferences.save(settings) }
    }

    init() {
        settings = SearchPreferences.load()
    }

    func isBuiltinOn(_ bang: SearchPreferences.Bang) -> Bool {
        !settings.disabledBuiltins.contains(bang.trigger)
    }

    func setBuiltin(_ bang: SearchPreferences.Bang, on: Bool) {
        settings.disabledBuiltins.removeAll { $0 == bang.trigger }
        if !on { settings.disabledBuiltins.append(bang.trigger) }
    }
}

struct SearchSettingsPane: View {
    @StateObject private var model = SearchSettingsModel()
    @State private var editing: SearchPreferences.Bang?
    @State private var trial = "!yt swift concurrency"

    var body: some View {
        SettingsPaneLayout {
            SettingsRow("Search Engine") {
                Toggle("Send address-bar searches to another engine", isOn: $model.settings.redirectEnabled)
                Picker(selection: $model.settings.engineID) {
                    ForEach(SearchPreferences.engines) { engine in
                        Text(engine.name).tag(engine.id)
                    }
                    Divider()
                    Text("Custom…").tag(SearchPreferences.customEngineID)
                } label: {
                    EmptyView()
                }
                .labelsHidden()
                .fixedSize()
                .disabled(!model.settings.redirectEnabled)
                if model.settings.redirectEnabled && model.settings.engineID == SearchPreferences.customEngineID {
                    TextField(text: $model.settings.customTemplate) { Text(verbatim: "https://example.com/search?q=%s") }
                        .frame(maxWidth: .infinity)
                    if !model.settings.customTemplate.isEmpty && !SearchPreferences.isValidTemplate(model.settings.customTemplate) {
                        Text("The address needs \(SearchPreferences.placeholder) where the query goes.")
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
                SettingsNote("Keep any engine in Safari › Settings › Search: Safe Guard sees its search and opens the one chosen here instead.")
            }

            SettingsDivider()

            SettingsRow("Bangs") {
                Toggle("Search a site directly with !shortcut", isOn: $model.settings.bangsEnabled)
                SettingsNote("Type the shortcut anywhere in the query: “!yt cats” or “cats !yt”. A shortcut alone opens the site.")
                bangList
                    .disabled(!model.settings.bangsEnabled)
                HStack(spacing: 6) {
                    Button("Add Bang…") {
                        editing = SearchPreferences.Bang(trigger: "", name: "", template: "https://")
                    }
                    Button("Turn All On") { model.settings.disabledBuiltins = [] }
                        .disabled(model.settings.disabledBuiltins.isEmpty)
                }
                .disabled(!model.settings.bangsEnabled)
            }

            SettingsDivider()

            SettingsRow("Try") {
                TextField("Query", text: $trial)
                    .frame(maxWidth: .infinity)
                Text(trialResult)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
        }
        .sheet(item: $editing) { bang in
            BangEditor(bang: bang, isNew: !model.settings.customBangs.contains { $0.id == bang.id }) { saved in
                if let index = model.settings.customBangs.firstIndex(where: { $0.id == saved.id }) {
                    model.settings.customBangs[index] = saved
                } else {
                    model.settings.customBangs.append(saved)
                }
            }
        }
    }

    private var trialResult: String {
        guard let url = SearchPreferences.resolve(trial, settings: model.settings) else {
            return String(localized: "Safari’s own engine searches this.")
        }
        return "→ " + (url.absoluteString.removingPercentEncoding ?? url.absoluteString)
    }

    private var bangList: some View {
        List {
            if !model.settings.customBangs.isEmpty {
                Section("Yours") {
                    ForEach(model.settings.customBangs) { bang in
                        BangRow(bang: bang, isOn: nil)
                            .contextMenu {
                                Button("Edit…") { editing = bang }
                                Button("Delete", role: .destructive) {
                                    model.settings.customBangs.removeAll { $0.id == bang.id }
                                }
                            }
                            .onTapGesture(count: 2) { editing = bang }
                    }
                }
            }
            Section("Built In") {
                ForEach(SearchPreferences.builtinBangs) { bang in
                    BangRow(bang: bang, isOn: Binding(get: { model.isBuiltinOn(bang) },
                                                     set: { model.setBuiltin(bang, on: $0) }))
                }
            }
        }
        .listStyle(.bordered(alternatesRowBackgrounds: true))
        .frame(height: 240)
    }
}

private struct BangRow: View {
    let bang: SearchPreferences.Bang
    let isOn: Binding<Bool>?

    var body: some View {
        HStack(spacing: 8) {
            if let isOn {
                Toggle("", isOn: isOn).labelsHidden().controlSize(.small)
            } else {
                Image(systemName: "person.fill").foregroundStyle(.secondary).frame(width: 20)
            }
            Text("!" + bang.normalizedTrigger)
                .font(.body.monospaced())
                .frame(width: 70, alignment: .leading)
            Text(bang.name)
                .frame(width: 130, alignment: .leading)
            Text(URL(string: bang.template.replacingOccurrences(of: "%s", with: ""))?.host ?? bang.template)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }
}

private struct BangEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var bang: SearchPreferences.Bang
    let isNew: Bool
    let onSave: (SearchPreferences.Bang) -> Void

    private var isValid: Bool {
        !bang.normalizedTrigger.isEmpty && !bang.normalizedTrigger.contains(" ")
            && SearchPreferences.isValidTemplate(bang.template)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(isNew ? "Add Bang" : "Edit Bang").font(.headline)
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
                GridRow {
                    Text("Shortcut:").gridColumnAlignment(.trailing)
                    TextField(text: $bang.trigger) { Text(verbatim: "so") }.frame(width: 120)
                }
                GridRow {
                    Text("Name:")
                    TextField(text: $bang.name) { Text(verbatim: "Stack Overflow") }
                }
                GridRow {
                    Text("Address:")
                    TextField(text: $bang.template) { Text(verbatim: "https://stackoverflow.com/search?q=%s") }
                }
            }
            SettingsNote(Text("Put \(SearchPreferences.placeholder) where the query goes. A shortcut of yours replaces a built-in one with the same name."))
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(isNew ? "Add" : "Save") {
                    var saved = bang
                    saved.trigger = bang.normalizedTrigger
                    saved.template = bang.template.trimmingCharacters(in: .whitespaces)
                    if saved.name.trimmingCharacters(in: .whitespaces).isEmpty { saved.name = saved.trigger }
                    onSave(saved)
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!isValid)
            }
        }
        .padding(20)
        .frame(width: 340)
    }
}
