import AppKit
import SwiftUI
import SwarmJanitorCore

// The menu bar window, look B ("right now first"): what Run now would do on top, then the counts, then the space saved
// over the period picked. A front end only: it reads GET /v1/state, /v1/counts, /v1/plan and /v1/scorecard on api.sock,
// and Run now sends POST /v1/run. Read again every few seconds while the window is open.

@MainActor
final class Model: ObservableObject {
    @Published var snapshot: Dashboard.Snapshot?
    @Published var runMessage: String?
    @Published var period: Dashboard.Period = .day
    private let get: ApiTransport
    private let post: ApiPoster

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) { self.get = get; self.post = post }

    func refresh() {
        let get = self.get
        Task.detached {
            let snapshot = Dashboard.readAll(get)
            await MainActor.run { self.snapshot = snapshot }
        }
    }

    func runNow() {
        let post = self.post
        Task.detached {
            let message = Dashboard.run(post)
            await MainActor.run { self.runMessage = message }
            await self.refresh()
        }
    }
}

/// The one row of every number in the window: the label on the leading side, the value on the trailing side with
/// digits of one width, so each column of values lines up. A value that is not known is in the secondary colour.
struct ValueRow: View {
    let label: String
    let value: String
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
            Spacer(minLength: 8)
            Text(value)
                .foregroundStyle(value == Format.notMeasured ? .secondary : .primary)
                .monospacedDigit()
                .multilineTextAlignment(.trailing)
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
    }
}

struct RowView: View {
    let row: Dashboard.Row
    var body: some View { ValueRow(label: row.label, value: row.value) }
}

/// Four columns of this width with no gap come to 292 pt, the width of a 320 pt window with 14 pt padding.
/// "Not measured yet" at 11 pt wraps to two lines here, so every column reserves two lines for its value and the
/// titles and the values of all four columns start on the same line.
let barColumnWidth: CGFloat = 73

struct SpaceGraph: View {
    let bars: [Dashboard.Bar]
    let chosen: Dashboard.Period

    var body: some View {
        let top = bars.compactMap { $0.bytes }.max() ?? 0
        let area: CGFloat = top > 0 ? 44 : 10
        let unknown = bars.filter { $0.bytes == nil }.map { $0.period.title }
        VStack(alignment: .leading, spacing: 4) {
        HStack(alignment: .top, spacing: 0) {
            ForEach(bars, id: \.period) { bar in
                VStack(spacing: 3) {
                    // The bar sits on one baseline; a period with no number draws no shape at all (no empty pill).
                    ZStack(alignment: .bottom) {
                        Color.clear
                        if let bytes = bar.bytes {
                            Capsule()
                                .fill(bar.period == chosen ? Color.accentColor : Color.secondary.opacity(0.4))
                                .frame(width: 22, height: top > 0 ? max(3, 44 * CGFloat(bytes / top)) : 3)
                        }
                    }
                    .frame(height: area)
                    Text(bar.period.title).font(.system(size: 11, weight: bar.period == chosen ? .semibold : .regular)).lineLimit(1)
                        .foregroundStyle(bar.period == chosen ? Color.primary : Color.secondary)
                    Text(bar.bytes == nil ? " " : Format.size(bar.bytes)).font(.system(size: 11)).lineLimit(1)
                        .foregroundStyle(.secondary).frame(height: 14, alignment: .top)
                }
                .frame(width: barColumnWidth)
                .accessibilityElement(children: .combine)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        if !unknown.isEmpty {
            Text("\(unknown.joined(separator: ", ")): \(Format.notMeasured)").font(.system(size: 11)).foregroundStyle(.secondary)
        }
        }
    }
}

struct DashboardView: View {
    @ObservedObject var model: Model
    @ObservedObject var groups: GroupsModel
    @ObservedObject var space: SpaceModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(model.snapshot.map { Dashboard.headline($0.reading) } ?? "Reading Swarm Janitor…").font(.headline)
            if let snapshot = model.snapshot, snapshot.reading == .engineOff || snapshot.reading == .unreadable {
                Text("The numbers appear when Swarm Janitor answers.").font(.callout).foregroundStyle(.secondary)
            } else if let snapshot = model.snapshot {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Right now").font(.subheadline).foregroundStyle(.secondary)
                    Text(Dashboard.rightNow(snapshot.plan)[0]).font(.callout)
                    ForEach(Dashboard.kindRows(snapshot.plan), id: \.label) { RowView(row: $0) }
                }
                HStack {
                    Button("Run now") { model.runNow() }.buttonStyle(.borderedProminent)
                    if let message = model.runMessage { Text(message).font(.subheadline).foregroundStyle(.secondary) }
                }
                Divider()
                ForEach(Dashboard.counts(snapshot), id: \.label) { RowView(row: $0) }
                Divider()
                Picker("Period", selection: $model.period) {
                    ForEach(Dashboard.Period.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                SpaceGraph(bars: Dashboard.graph(snapshot), chosen: model.period)
                ForEach(Dashboard.saved(snapshot, model.period), id: \.label) { RowView(row: $0) }
            }
            Divider()
            ItemGroupsView(model: groups)
            Divider()
            SpaceSection(model: space)
            Divider()
            ScorecardSection(card: model.snapshot.map(ScorecardView.reading(of:)), period: model.period)
            Divider()
            HelpSection(help: model.snapshot?.help, period: model.period, loaded: model.snapshot != nil)
            Divider()
            Button("Open the dashboard") { DashboardWindow.shared.show() }.buttonStyle(.link)
            Button("Quit Swarm Janitor") { NSApp.terminate(nil) }.buttonStyle(.link)
        }
        .padding(14)
        .frame(width: 320, alignment: .leading)
        .accessibilityElement(children: .contain)
        .onAppear { model.refresh(); groups.refresh(); space.refresh() }
    }
}

/// A number to repeat with the words that say how it is worked out under it. Its value sits in the same trailing column
/// as every other value of the window.
final class OpenFlag: ObservableObject { @Published var open = false }

struct HelpRowView: View {
    let row: HelpView.Row
    @StateObject private var flag = OpenFlag()
    var body: some View {
        let open = flag.open
        VStack(alignment: .leading, spacing: 4) {
            Button { flag.open.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 11)).foregroundStyle(.secondary).frame(width: 12)
                    ValueRow(label: row.label, value: row.value)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(open ? "expanded" : "collapsed")
            if open {
                Text(row.how).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).padding(.leading, 18)
            }
        }
    }
}

/// How much Swarm Janitor helped: the numbers to repeat, each opening the words that say how it is worked out.
struct HelpSection: View {
    let help: Help?
    let period: Dashboard.Period
    /// True once a refresh has answered, so a part with no answer reads "Not measured yet" and not "Reading…" for ever.
    let loaded: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("How much it helped · \(period.title)").font(.headline)
            if let help, let w = HelpView.window(help, for: period) {
                ForEach(HelpView.rows(w, explain: help.explain)) { HelpRowView(row: $0) }
            } else if loaded {
                Text(Format.notMeasured).font(.callout).foregroundStyle(.secondary)
            } else {
                Text("Reading how much it helped…").font(.callout).foregroundStyle(.secondary)
            }
        }
    }
}

struct ScorecardSection: View {
    let card: ScorecardView.Reading?
    let period: Dashboard.Period

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Scorecard · \(period.title)").font(.headline)
            switch card {
            case .none: Text("Reading the scorecard…").font(.callout).foregroundStyle(.secondary)
            case .some(.engineOff): Text(Format.notMeasured).font(.callout).foregroundStyle(.secondary)
            case .some(.unreadable): Text("The scorecard is in a form this app does not know").font(.callout).foregroundStyle(.secondary)
            case .some(.card(let c)):
                if let w = ScorecardView.window(c, for: period) {
                    ForEach(ScorecardView.rows(w.numbers)) { row in
                        ValueRow(label: row.label, value: row.value)
                    }
                    HotGraph(window: w)
                }
            }
        }
    }
}

/// The hot times as a graph: time runs left to right across the period, one bar for each spell, memory and CPU apart.
struct HotGraph: View {
    let window: Scorecard.Window

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            let hot = ScorecardView.hotRow(window)
            ValueRow(label: hot.label, value: hot.value)
            if let bars = ScorecardView.bars(window) {
                if bars.isEmpty {
                    Text("No hot times").font(.system(size: 11)).foregroundStyle(.secondary)
                } else {
                Canvas { ctx, size in
                    ctx.fill(Path(CGRect(x: 0, y: size.height - 1, width: size.width, height: 1)), with: .color(.secondary))
                    for bar in bars {
                        let top: CGFloat = 14, full = size.height - top
                        let h = bar.kind == "memory" ? full : full * 0.6
                        let x = min(bar.position * size.width, size.width - 3)
                        ctx.fill(Path(CGRect(x: x, y: size.height - 1 - h, width: 3, height: h)), with: .color(bar.kind == "memory" ? .orange : .blue))
                        let tx = min(max(x + 1.5, 5), size.width - 5)
                        ctx.draw(Text(bar.letter).font(.system(size: 11, weight: .bold)).foregroundStyle(bar.kind == "memory" ? Color.orange : Color.blue), at: CGPoint(x: tx, y: size.height - 1 - h - 7))
                    }
                }
                .frame(height: 48)
                .accessibilityLabel(bars.isEmpty ? "No hot times in this period" : "Hot times: \(bars.map { "\($0.kind) \($0.seconds) seconds" }.joined(separator: ", "))")
                HStack(alignment: .firstTextBaseline) {
                    Text(ScorecardView.hotLegend).font(.system(size: 11)).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Text("Start → now").font(.system(size: 11)).foregroundStyle(.secondary).fixedSize()
                }
                }
            }
        }
    }
}

@MainActor
final class MenuBar: NSObject, NSPopoverDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let popover = NSPopover()
    private let model: Model
    private let groups: GroupsModel
    private let space: SpaceModel
    private var timer: Timer?

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) {
        model = Model(get: get, post: post)
        groups = GroupsModel(get: get)
        space = SpaceModel(get: get)
        super.init()
        popover.behavior = .transient
        popover.delegate = self
        popover.contentViewController = NSHostingController(rootView: DashboardView(model: model, groups: groups, space: space))
        if let button = item.button {
            button.image = NSImage(systemSymbolName: "wind", accessibilityDescription: "Swarm Janitor")
            button.target = self
            button.action = #selector(toggle)
        }
    }

    @objc private func toggle() {
        guard let button = item.button else { return }
        if popover.isShown { popover.performClose(nil); return }
        model.refresh()
        groups.refresh()
        space.refresh()
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [model, groups, space] _ in Task { @MainActor in model.refresh(); groups.refresh(); space.refresh() } }
    }

    func popoverDidClose(_ notification: Notification) {
        timer?.invalidate()
        timer = nil
    }
}
