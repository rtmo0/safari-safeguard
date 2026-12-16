import SwiftUI

/// The two buttons without a toolbar wrapper, so macOS can place them in a
/// shared glass group apart from search (#771). A builder rather than a View
/// type: wrapped in its own view, AppKit read the first button's name for
/// every button in the toolbar group.
@ViewBuilder
func UndoRedoButtons(
    canUndo: Bool,
    canRedo: Bool,
    undo: @escaping () -> Void,
    redo: @escaping () -> Void
) -> some View {
    Button(action: undo) {
        Label("Undo", systemImage: "arrow.uturn.backward")
    }
    .labelStyle(.iconOnly)
    .help("Undo")
    .disabled(!canUndo)
    Button(action: redo) {
        Label("Redo", systemImage: "arrow.uturn.forward")
    }
    .labelStyle(.iconOnly)
    .help("Redo")
    .disabled(!canRedo)
}

/// Undo, Redo and Search for the site pages opened from Settings (Site
/// Overrides, Regex Redirects), placed the same way on each page (#1096).
struct SitePageToolbar<Trailing: View>: ViewModifier {
    let canUndo: Bool
    let canRedo: Bool
    let undo: () -> Void
    let redo: () -> Void
    @Binding var searchText: String
    private let hasTrailing: Bool
    @ViewBuilder let trailing: () -> Trailing
    @State private var showSearch = false

    init(
        canUndo: Bool,
        canRedo: Bool,
        undo: @escaping () -> Void,
        redo: @escaping () -> Void,
        searchText: Binding<String>,
        @ViewBuilder trailing: @escaping () -> Trailing
    ) {
        self.canUndo = canUndo
        self.canRedo = canRedo
        self.undo = undo
        self.redo = redo
        self._searchText = searchText
        self.hasTrailing = Trailing.self != EmptyView.self
        self.trailing = trailing
    }

    @ViewBuilder
    func body(content: Content) -> some View {
        if #available(macOS 26.0, *) {
            content
                .toolbar {
                    ToolbarItemGroup(placement: .automatic) {
                        UndoRedoButtons(canUndo: canUndo, canRedo: canRedo, undo: undo, redo: redo)
                    }
                    if hasTrailing {
                        ToolbarSpacer(.fixed, placement: .automatic)
                        ToolbarItem(placement: .automatic) {
                            trailing()
                        }
                    }
                }
                .toolbarSearch(text: $searchText, focusRequest: $showSearch, prompt: "Search")
        } else {
            content
                .modifier(MacPushedActionsToolbar {
                    UndoRedoButtons(canUndo: canUndo, canRedo: canRedo, undo: undo, redo: redo)
                    trailing()
                })
                .toolbarSearch(text: $searchText, focusRequest: $showSearch, prompt: "Search")
        }
    }
}

extension SitePageToolbar where Trailing == EmptyView {
    init(
        canUndo: Bool,
        canRedo: Bool,
        undo: @escaping () -> Void,
        redo: @escaping () -> Void,
        searchText: Binding<String>
    ) {
        self.init(
            canUndo: canUndo,
            canRedo: canRedo,
            undo: undo,
            redo: redo,
            searchText: searchText
        ) {
            EmptyView()
        }
    }
}
