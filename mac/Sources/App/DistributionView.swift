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

    /// The color of a part, from its rank among the cleared parts of the split in use.
    func color(_ key: String) -> Color {
        let keys = Distribution.parts(cleared, by: activeSplit, measure).map(\.key)
        let slot = PartColors.slots(keys)[key] ?? PartColors.neutral
        return Color(nsColor: NSColor(name: nil) { a in
            let dark = a.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            return NSColor(hex: (dark ? PartColors.dark : PartColors.light)[slot])
        })
    }

    func format(_ v: Double) -> String {
        switch measure {
        case .space: return Distribution.fileSize(Int64(v))
        case .memory: return "\(Int(v.rounded())) MB"
        case .count: return "\(Int(v.rounded()))"
        }
    }
}

struct DistributionView: View {
    @ObservedObject var model: DistributionModel
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                controls
                if model.offline {
                    Text("Swarm Janitor is not running, or has no history yet.").foregroundStyle(.secondary)
                } else {
                    if !model.path.steps.isEmpty { breadcrumb }
                    parts(model.cleared, title: "Cleared")
                    timeline
                    biggest
                    parts(model.left, title: "Left alone")
                    reasons
                }
            }
            .padding(20)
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
        }
        .pickerStyle(.menu)
    }

    private var breadcrumb: some View {
        HStack {
            Button("All") { model.path = DrillPath() }.disabled(model.path.steps.isEmpty)
            ForEach(Array(model.path.steps.enumerated()), id: \.offset) { _, step in Text("› \(step.split.rawValue): \(step.key)") }
            Spacer()
            Button("Back") { model.path = model.path.back() }.disabled(model.path.steps.isEmpty)
        }
        .buttonStyle(.link)
    }

    private func parts(_ lines: [ClearedLine], title: String) -> some View {
        let split = model.activeSplit
        let list = Distribution.parts(lines, by: split, model.measure)
        return VStack(alignment: .leading, spacing: 6) {
            Text("\(title) by \(split.rawValue): \(model.format(Distribution.total(lines, model.measure)))").font(.headline)
            if list.isEmpty { Text("Nothing in this period.").foregroundStyle(.secondary) }
            ForEach(list, id: \.key) { part in
                Button { model.path = model.path.opening(split, part.key) } label: {
                    HStack {
                        RoundedRectangle(cornerRadius: 3).fill(model.color(part.key)).frame(width: 10, height: 10)
                        Text(part.key).frame(width: 140, alignment: .leading)
                        ZStack(alignment: .leading) {
                            Capsule().fill(Color.primary.opacity(0.08))
                            GeometryReader { g in Capsule().fill(model.color(part.key)).frame(width: max(6, g.size.width * part.share)) }
                        }
                        .frame(width: 220, height: 8)
                        .accessibilityElement().accessibilityLabel(part.key).accessibilityValue("\(Int((part.share * 100).rounded())) percent")
                        Text(model.format(part.value)).monospacedDigit()
                        Text(Distribution.itemCount(part.lines)).foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
            }
        }
    }

    private var timeline: some View {
        let buckets = Distribution.timeline(model.cleared, by: model.activeSplit, model.measure, model.period)
        let disk = Distribution.diskLine(model.answer?.disk ?? [])
        return VStack(alignment: .leading) {
            Text("When").font(.headline)
            if buckets.isEmpty { Text("Nothing in this period.").foregroundStyle(.secondary) }
            else {
            let keys = Distribution.parts(model.cleared, by: model.activeSplit, model.measure).map(\.key)
            let segments = Self.segments(buckets)
            let biggestSegment = segments.map(\.value).max() ?? 1
            let unit: Calendar.Component = model.period == .today ? .hour : .day
            Chart(segments, id: \.id) { seg in
                BarMark(x: .value("When", seg.start, unit: unit), yStart: .value("From", seg.from), yEnd: .value("To", seg.to), width: .ratio(0.7))
                    .foregroundStyle(by: .value("Part", seg.key))
                    .cornerRadius(2)
                    // Large segments carry their size, so the number is read in the bar and not only by color.
                    .annotation(position: .overlay) {
                        if seg.value >= biggestSegment * 0.45 { Text(model.format(seg.value)).font(.caption2.weight(.semibold)).foregroundStyle(scheme == .dark ? Color.black : Color.white) }
                    }
                    .accessibilityLabel(seg.key)
                    .accessibilityValue(model.format(seg.value))
            }
            .chartForegroundStyleScale(domain: keys, range: keys.map { model.color($0) })
            .chartLegend(position: .top, alignment: .leading)
            .chartYAxis {
                AxisMarks(position: .leading) { v in
                    AxisGridLine()
                    AxisValueLabel { if let d = v.as(Double.self) { Text(model.measure == .space ? Distribution.axisSize(d) : model.format(d)) } }
                }
            }
            .frame(height: 190)
            }
            if !disk.isEmpty {
                Text("Free disk").font(.subheadline).foregroundStyle(.secondary)
                Chart(disk, id: \.at) { LineMark(x: .value("When", $0.at), y: .value("Free", $0.freeBytes)) }.frame(height: 70)
            }
        }
    }

    struct Segment { var id: String; var start: Date; var key: String; var value: Double; var from: Double; var to: Double }

    /// Each part of a bucket as one stacked segment, with a thin gap under it that parts neighbouring slices.
    static func segments(_ buckets: [Bucket]) -> [Segment] {
        let gap = (buckets.map(\.total).max() ?? 0) * 0.004
        var out: [Segment] = []
        for b in buckets {
            var low = 0.0
            for p in b.parts {
                out.append(Segment(id: "\(b.start.timeIntervalSince1970)-\(p.key)", start: b.start, key: p.key, value: p.value, from: low + (low > 0 ? gap : 0), to: low + p.value))
                low += p.value
            }
        }
        return out
    }

    private var biggest: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Largest items").font(.headline)
            if Distribution.biggest(model.cleared, model.measure).isEmpty { Text("Nothing in this period.").foregroundStyle(.secondary) }
            ForEach(Array(Distribution.biggest(model.cleared, model.measure).enumerated()), id: \.offset) { _, b in
                VStack(alignment: .leading) {
                    Text("\(b.line.what ?? Distribution.unknown): \(model.format(Distribution.value(b.line, model.measure)))")
                    Text("\(b.when.map { $0.formatted(date: .abbreviated, time: .shortened) } ?? Distribution.unknown) — \(b.line.reason ?? "no reason given")").font(.subheadline).foregroundStyle(.secondary)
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

extension NSColor {
    convenience init(hex: String) {
        let v = UInt32(hex.dropFirst(), radix: 16) ?? 0
        self.init(srgbRed: CGFloat(v >> 16 & 255) / 255, green: CGFloat(v >> 8 & 255) / 255, blue: CGFloat(v & 255) / 255, alpha: 1)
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
