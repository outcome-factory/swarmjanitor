import AppKit
import Charts
import SwiftUI
import SwarmJanitorCore

// The main window: what Swarm Janitor cleared, how much, when, what kind and who made it. It reads GET /v1/cleared on
// api.sock and nothing else; every split, total and drill-down is Distribution (SwarmJanitorCore/Distribution.swift).
// The per-agent view, the reasons view and the help panel are other files.

@MainActor
final class DistributionModel: ObservableObject {
    @Published var answer: ClearedAnswer?
    @Published var offline = false
    @Published var period: Period = .week { didSet { refresh() } }
    @Published var measure: Measure = .space
    @Published var split: Split = .app
    @Published var path = DrillPath()
    private var get: ApiTransport = { _ in nil }

    func configure(get: @escaping ApiTransport) { self.get = get; refresh() }

    func refresh() {
        let get = self.get, period = self.period
        Task.detached {
            let answer = Distribution.read(get, period: period)
            await MainActor.run { self.answer = answer; self.offline = answer == nil }
        }
    }

    var lines: [ClearedLine] { Distribution.within(answer?.items ?? [], period, now: Date()) }
    var cleared: [ClearedLine] { Distribution.narrowed(Distribution.only(lines, cleared: true), path) }
    var left: [ClearedLine] { Distribution.narrowed(Distribution.only(lines, cleared: false), path) }
    /// The split in use: the chosen one, or the first still open when the path already holds it.
    var activeSplit: Split { path.remaining.contains(split) ? split : (path.remaining.first ?? split) }

    func format(_ v: Double) -> String {
        Distribution.measureText(v, measure)
    }
}

struct DistributionView: View {
    @ObservedObject var model: DistributionModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                controls
                if model.offline {
                    Text("Swarm Janitor is not running, or has no history yet.").foregroundStyle(.secondary)
                } else {
                    breadcrumb
                    if model.cleared.isEmpty && model.left.isEmpty {
                        emptyPeriod
                    } else {
                        if model.cleared.isEmpty {
                            Text("Nothing cleared in this period.").foregroundStyle(.secondary)
                        } else {
                            parts(model.cleared, title: "Cleared")
                            timeline
                            biggest
                        }
                        if !model.left.isEmpty { parts(model.left, title: "Left alone") }
                        reasons
                    }
                }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minWidth: 640, minHeight: 560)
        .accessibilityElement(children: .contain)
    }

    private var controls: some View {
        HStack {
            Picker("Period", selection: $model.period) {
                Text("Today").tag(Period.today); Text("7 days").tag(Period.week); Text("30 days").tag(Period.month); Text("All").tag(Period.all)
            }
            Picker("Measure", selection: $model.measure) {
                Text("Space").tag(Measure.space); Text("Memory").tag(Measure.memory); Text("Count").tag(Measure.count)
            }
            Picker("Split by", selection: $model.split) {
                ForEach(Split.allCases, id: \.self) { Text($0.rawValue.capitalized).tag($0) }
            }
            Spacer(minLength: 0)
        }
        .pickerStyle(.menu)
    }

    /// Dark enough on white (about 9:1) and light enough on dark; the system link colour is under 4.5:1 on white.
    private static let linkColour = Color(nsColor: NSColor(name: nil) { appearance in
        appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? NSColor(red: 0.55, green: 0.75, blue: 1, alpha: 1) : NSColor(red: 0, green: 0.25, blue: 0.75, alpha: 1)
    })

    /// Every crumb but the last is a link that goes back to it; the last says where you are. "All" is the same link at
    /// the top, where it changes nothing, so it never looks switched off. There is no separate Back.
    @ViewBuilder private var breadcrumb: some View {
        let steps = model.path.steps
        HStack(spacing: 6) {
            Button("All") { model.path = DrillPath() }
                .buttonStyle(.plain).foregroundStyle(Self.linkColour)
            ForEach(Array(steps.enumerated()), id: \.offset) { i, step in
                Text("›").foregroundStyle(.secondary)
                if i == steps.count - 1 {
                    Text("\(step.split.rawValue): \(step.key)").fontWeight(.semibold)
                } else {
                    Button("\(step.split.rawValue): \(step.key)") { var p = DrillPath(); p.steps = Array(steps.prefix(i + 1)); model.path = p }
                        .buttonStyle(.plain).foregroundStyle(Self.linkColour)
                }
            }
            Spacer(minLength: 0)
        }
    }

    /// One message for a period with nothing in it, instead of one per section; the controls above stay so the period can change.
    private var emptyPeriod: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Nothing cleared or left alone in this period").font(.headline)
            Text("Pick a longer period to see earlier work.").foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func parts(_ lines: [ClearedLine], title: String) -> some View {
        let split = model.activeSplit
        let list = Distribution.parts(lines, by: split, model.measure)
        return VStack(alignment: .leading, spacing: 6) {
            Text("\(title) by \(split.rawValue): \(model.format(Distribution.total(lines, model.measure)))").font(.headline)
            ForEach(list, id: \.key) { part in
                Button { model.path = model.path.opening(split, part.key) } label: {
                    HStack {
                        Text(part.key).frame(width: 150, alignment: .leading)
                        bar(part.share, colour(part.key))
                        Text(model.format(part.value)).monospacedDigit()
                        if model.measure != .count { Text(Distribution.itemCount(part.lines)).foregroundStyle(.secondary) }
                    }
                }
                .buttonStyle(.plain)
            }
        }
    }

    /// A share of the whole in the colour of its part. A zero share draws nothing, never a sliver.
    private func bar(_ share: Double, _ colour: Color) -> some View {
        ZStack(alignment: .leading) {
            Capsule().fill(Color.secondary.opacity(0.15))
            GeometryReader { g in Capsule().fill(colour).frame(width: share > 0 ? max(4, g.size.width * share) : 0) }
        }
        .frame(width: 220, height: 8)
    }

    private static let palette: [Color] = [.blue, .green, .orange, .purple, .pink, .teal, .indigo, .yellow, .mint, .brown]

    /// One colour per part, the same in Space, Memory and Count: the slot comes from the sorted keys of every cleared line.
    private func colour(_ key: String) -> Color {
        let all = Distribution.stableKeys(model.cleared + model.left, by: model.activeSplit)
        let slot = all.firstIndex(of: key) ?? 0
        return Self.palette[slot % Self.palette.count]
    }

    /// The same width for every value-axis label, so both charts have the same plot width.
    private func axisText(_ s: String) -> some View {
        Text(s).frame(width: 64, alignment: .trailing)
    }

    private var timeline: some View {
        let buckets = Distribution.timeline(model.cleared, by: model.activeSplit, model.measure, model.period)
        let disk = Distribution.diskLine(model.answer?.disk ?? [])
        let unit: Calendar.Component = model.period == .today ? .hour : .day
        let range = Distribution.chartRange(buckets, disk, unit: unit)
        // The legend follows the order of the rows above (largest first); the colours stay tied to the sorted keys.
        let present = Set(buckets.flatMap { $0.parts.map(\.key) })
        let keys = Distribution.parts(model.cleared, by: model.activeSplit, model.measure).map(\.key).filter { present.contains($0) }
        return VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text("When").font(.headline)
                if !buckets.isEmpty {
                    Chart {
                        ForEach(buckets, id: \.start) { b in
                            ForEach(b.parts, id: \.key) { p in
                                BarMark(x: .value("When", b.start, unit: unit), y: .value("Amount", p.value)).foregroundStyle(by: .value("Part", p.key))
                            }
                        }
                    }
                    .chartForegroundStyleScale(domain: keys, range: keys.map { colour($0) })
                    .chartLegend(position: .bottom, alignment: .leading)
                    .chartYAxis {
                        AxisMarks { v in
                            AxisGridLine()
                            AxisValueLabel { if let d = v.as(Double.self) { axisText(Distribution.axisLabel(d, model.measure)) } }
                        }
                    }
                    .chartXAxis {
                        AxisMarks(values: .stride(by: unit == .hour ? .hour : .day, count: unit == .hour ? 6 : 1)) { _ in
                            AxisValueLabel(format: unit == .hour ? .dateTime.hour() : .dateTime.month(.abbreviated).day(), centered: unit == .day)
                        }
                    }
                    .chartXScale(domain: range, range: .plotDimension(startPadding: 8, endPadding: 8))
                    .frame(height: 170)
                }
            }
            if !disk.isEmpty && !buckets.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Free disk").font(.headline)
                    if let domain = Distribution.diskDomain(disk) {
                        Chart(disk, id: \.at) {
                            LineMark(x: .value("When", $0.at), y: .value("Free", $0.freeBytes)).foregroundStyle(Color.secondary)
                            PointMark(x: .value("When", $0.at), y: .value("Free", $0.freeBytes)).symbolSize(14).foregroundStyle(Color.secondary)
                        }
                        .chartYScale(domain: domain)
                        .chartXAxis {
                            AxisMarks(values: .stride(by: unit == .hour ? .hour : .day, count: unit == .hour ? 6 : 1)) { _ in
                                AxisValueLabel(format: unit == .hour ? .dateTime.hour() : .dateTime.month(.abbreviated).day(), centered: unit == .day)
                            }
                        }
                        .chartYAxis {
                            AxisMarks(values: .automatic(desiredCount: 3)) { v in
                                AxisGridLine()
                                AxisValueLabel { if let d = v.as(Double.self) { axisText(Distribution.axisLabel(d, .space)) } }
                            }
                        }
                        .chartXScale(domain: range, range: .plotDimension(startPadding: 8, endPadding: 8))
                        .frame(height: 100)
                        if let ended = Distribution.diskEndsEarly(disk, rangeEnd: range.upperBound, unit: unit) {
                            Text("No free-disk reading after \(ended.formatted(date: .abbreviated, time: .shortened)).").font(.subheadline).foregroundStyle(.secondary)
                        }
                    } else if let last = disk.last {
                        // Too few readings to draw a trend: say the one number instead of a stub of a line.
                        Text("\(Distribution.axisLabel(last.freeBytes, .space)) free; a line appears after a few more readings.").foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    @ViewBuilder private var biggest: some View {
        let top = Distribution.biggest(model.cleared, model.measure)
        if !top.isEmpty {
        VStack(alignment: .leading, spacing: 4) {
            Text("Largest items").font(.headline)
            ForEach(Array(top.enumerated()), id: \.offset) { _, b in
                VStack(alignment: .leading) {
                    Text("\(b.line.what ?? Distribution.unknown): \(model.format(Distribution.value(b.line, model.measure)))")
                    Text("\(b.when.map { $0.formatted(date: .abbreviated, time: .shortened) } ?? Distribution.unknown) — \(b.line.reason ?? "no reason given")").font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
        }
    }

    private var reasons: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(model.left.prefix(20).enumerated()), id: \.offset) { _, line in
                Text("\(line.what ?? Distribution.unknown) — \(line.reason ?? "no reason given")").font(.subheadline).foregroundStyle(.secondary)
            }
        }
    }
}

@MainActor
final class DashboardWindow {
    static let shared = DashboardWindow()
    private let model = DistributionModel()
    private var window: NSWindow?

    func configure(get: @escaping ApiTransport) { model.configure(get: get) }

    func show() {
        if window == nil {
            let w = NSWindow(contentViewController: NSHostingController(rootView: DistributionView(model: model)))
            w.title = "Swarm Janitor"
            w.styleMask = [.titled, .closable, .resizable, .miniaturizable]
            window = w
        }
        model.refresh()
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }
}
