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

struct RowView: View {
    let row: Dashboard.Row
    var body: some View {
        HStack {
            Text(row.label)
            Spacer()
            Text(row.value).foregroundStyle(row.value == Dashboard.notMeasured ? .secondary : .primary).monospacedDigit()
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
    }
}

/// Four columns of this width and three 10 pt gaps come to 286 pt, inside the 292 pt of a 320 pt window with 14 pt padding;
/// "not measured" at 11 pt is 72 pt on one line, so it wraps to two lines here.
let barColumnWidth: CGFloat = 64

struct SpaceGraph: View {
    let bars: [Dashboard.Bar]
    let chosen: Dashboard.Period

    var body: some View {
        let top = bars.compactMap { $0.bytes }.max() ?? 0
        HStack(alignment: .bottom, spacing: 10) {
            ForEach(bars, id: \.period) { bar in
                VStack(spacing: 3) {
                    ShortBar(chosen: bar.period == chosen, measured: bar.bytes != nil,
                             height: top > 0 ? max(22, 56 * CGFloat((bar.bytes ?? 0) / top)) : 8)
                    Text(bar.period.title).font(.system(size: 11)).lineLimit(1).foregroundStyle(.secondary)
                    Text(bar.bytes == nil ? Dashboard.notMeasured : Dashboard.bytes(bar.bytes)).font(.system(size: 11)).multilineTextAlignment(.center).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let share = bar.share, let ratio = bar.ratio {
                        CoverageTrack(share: share, chosen: bar.period == chosen)
                        Text(ratio).font(.system(size: 11)).lineLimit(1).foregroundStyle(.secondary)
                    }
                }
                .frame(width: barColumnWidth)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(bar.period.title), \(bar.bytes == nil ? Dashboard.notMeasured : Dashboard.bytes(bar.bytes))" + (bar.history.map { ", " + $0 } ?? ""))
            }
        }
        .frame(maxWidth: .infinity, minHeight: 124, alignment: .bottom)
        .padding(.top, 10)
    }
}

/// One bar of the graph. Every bar is a solid capsule at its GB height, so the height reads as the amount and nothing else.
/// A period that reaches back less than its length also has a coverage track under it, filled to the share of the period its history covers.
struct ShortBar: View {
    let chosen: Bool
    let measured: Bool
    let height: CGFloat

    var body: some View {
        Capsule().fill(chosen ? Color.accentColor : Color.secondary.opacity(0.4))
            .frame(width: 22, height: height)
            .opacity(measured ? 1 : 0.25)
            .accessibilityHidden(true)
    }
}

/// A thin track the width of the bar column: filled to `share`, open for the rest.
struct CoverageTrack: View {
    let share: Double
    let chosen: Bool

    var body: some View {
        ZStack(alignment: .leading) {
            Capsule().strokeBorder(Color.secondary, lineWidth: 1)
            Capsule().fill(chosen ? Color.accentColor : Color.secondary).frame(width: max(4, 44 * share))
        }
        .frame(width: 44, height: 6)
        .accessibilityHidden(true)
    }
}

/// Diagonal stripes, a mask for the hatched bar.
struct Hatch: View {
    var body: some View {
        Canvas { ctx, size in
            var path = Path()
            var x: CGFloat = -size.height
            while x < size.width {
                path.move(to: CGPoint(x: x, y: size.height))
                path.addLine(to: CGPoint(x: x + size.height, y: 0))
                x += 5
            }
            ctx.stroke(path, with: .foreground, lineWidth: 2)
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
                    ForEach(Dashboard.rightNow(snapshot.plan), id: \.self) { Text(["KB","MB","GB","TB","bytes"].reduce($0) { $0.replacingOccurrences(of: " \($1)", with: "\u{00A0}\($1)") }.replacingOccurrences(of: ", ", with: ",\u{00A0}")).font(.callout) }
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
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(Dashboard.periodNotes(snapshot), id: \.self) { Text($0).font(.subheadline).foregroundStyle(.primary) }
                }
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .topLeading)
                ForEach(Dashboard.saved(snapshot, model.period), id: \.label) { RowView(row: $0) }
            }
            Divider()
            ItemGroupsView(model: groups)
            Divider()
            SpaceSection(model: space)
            Divider()
            ScorecardSection(card: model.snapshot.map(ScorecardView.reading(of:)), period: model.period)
            Divider()
            HelpSection(help: model.snapshot?.help, period: model.period)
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

/// How much Swarm Janitor helped: the numbers to repeat, each opening the words that say how it is worked out.
struct HelpSection: View {
    let help: Help?
    let period: Dashboard.Period

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("How much it helped").font(.headline)
            if let help, let w = HelpView.window(help, for: period) {
                ForEach(HelpView.rows(w, explain: help.explain)) { row in
                    DisclosureGroup {
                        Text(row.how).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } label: {
                        HStack(alignment: .firstTextBaseline) {
                            Text(row.label).font(.callout)
                            Spacer()
                            Text(row.value).font(.callout).foregroundStyle(row.value == HelpView.notMeasured ? .secondary : .primary).multilineTextAlignment(.trailing)
                        }
                    }
                    .accessibilityElement(children: .contain)
                }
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
            Text("Scorecard").font(.headline)
            switch card {
            case .none: Text("Reading the scorecard…").font(.callout).foregroundStyle(.secondary)
            case .some(.engineOff): Text("No scorecard: Swarm Janitor is not running").font(.callout).foregroundStyle(.secondary)
            case .some(.unreadable): Text("The scorecard is in a form this app does not know").font(.callout).foregroundStyle(.secondary)
            case .some(.card(let c)):
                if let w = ScorecardView.window(c, for: period) {
                    ForEach(ScorecardView.rows(w.numbers)) { row in
                        HStack(alignment: .firstTextBaseline) {
                            Text(row.label).font(.callout)
                            Spacer()
                            Text(row.value).font(.callout).foregroundStyle(row.value == ScorecardView.notMeasured ? .secondary : .primary)
                        }
                        .accessibilityElement(children: .combine)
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
            Text(ScorecardView.hotCaption(window)).font(.callout)
            if let bars = ScorecardView.bars(window) {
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
                HStack {
                    Text(bars.isEmpty ? "No hot times" : ScorecardView.hotLegend).font(.system(size: 11)).foregroundStyle(.secondary)
                    Spacer()
                    Text("Start → now").font(.system(size: 11)).foregroundStyle(.secondary)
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
