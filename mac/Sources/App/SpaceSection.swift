import SwiftUI
import SwarmJanitorCore

// The space view of the window: a picker for agent, session or kind, and one line per group. One read of
// GET /v1/space, again while the window is open.

@MainActor
final class SpaceModel: ObservableObject {
    @Published var by: SpaceBy = .agent { didSet { reading = nil; refresh() } }
    @Published var reading: SpaceView.Reading?
    private let get: ApiTransport

    init(get: @escaping ApiTransport) { self.get = get }

    func refresh() {
        let get = self.get, by = self.by
        Task.detached {
            let reading = SpaceView.read(by: by, get)
            await MainActor.run { if self.by == by { self.reading = reading } }
        }
    }
}

struct SpaceSection: View {
    @ObservedObject var model: SpaceModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Disk space").font(.subheadline.bold())
            Picker("Group by", selection: $model.by) {
                ForEach(SpaceBy.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            let shown = model.reading.map { SpaceView.windowLines($0) } ?? (rows: ["Reading space…"], more: 0)
            ForEach(Array(shown.rows.enumerated()), id: \.offset) { _, line in
                Text(line).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if shown.more > 0 {
                Button("and \(shown.more) more") { DashboardWindow.shared.show() }.buttonStyle(.link).font(.callout)
            }
        }
        .accessibilityElement(children: .contain)
    }
}
