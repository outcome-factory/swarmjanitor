import SwiftUI
import SwarmJanitorCore

// The three groups of folders (can be cleared now, waiting for the backstop, never cleared), each item with its reason.
// A front end only: the read is GET /v1/items on api.sock, made by ItemGroups.read.

@MainActor
final class GroupsModel: ObservableObject {
    @Published var groups: [ItemGroups.Group] = []
    private let get: ApiTransport

    init(get: @escaping ApiTransport) { self.get = get }

    func refresh() {
        let get = self.get
        Task.detached {
            let groups = ItemGroups.read(get)
            await MainActor.run { self.groups = groups }
        }
    }
}

struct ItemGroupsView: View {
    @ObservedObject var model: GroupsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(model.groups, id: \.name) { group in
                VStack(alignment: .leading, spacing: 2) {
                    Text(ItemGroups.heading(group)).font(.subheadline.bold())
                    let shown = ItemGroups.windowLines(group)
                    ForEach(shown.rows, id: \.self) { Text($0).font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    if shown.more > 0 {
                        Button("and \(shown.more) more") { DashboardWindow.shared.show() }.buttonStyle(.link).font(.subheadline)
                    }
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}
