import Foundation

// How much Swarm Janitor helped, read from GET /v1/help (docs/api/openapi.json) and nothing else. Each number comes with
// the words that say how it is worked out. A number the log does not hold is null in the answer: it is shown as
// "Not measured yet", never as a zero.

public struct Help: Decodable, Equatable, Sendable {
    public struct Space: Decodable, Equatable, Sendable {
        public var bytes: Double?
        public var perDayBytes: Double?
    }
    public struct DiskFull: Decodable, Equatable, Sendable {
        public var at: String?
        public var kind: String?
    }
    public struct Memory: Decodable, Equatable, Sendable { public var mb: Double? }
    public struct Hot: Decodable, Equatable, Sendable {
        public var seconds: Int?
        public var hours: Double?
    }
    public struct Share: Decodable, Equatable, Sendable {
        public var name: String
        public var bytes: Double
        public var share: Double
    }
    public struct Makers: Decodable, Equatable, Sendable {
        public var companies: [Share]?
        public var sources: [Share]?
    }
    public struct Window: Decodable, Equatable, Sendable {
        public var window: String
        public var from: String
        public var to: String
        public var covered: Bool
        public var space: Space?
        public var diskFull: DiskFull?
        public var memory: Memory?
        public var hot: Hot?
        public var makers: Makers?
    }
    public struct Explain: Decodable, Equatable, Sendable {
        public var space: String
        public var diskFull: String
        public var memory: String
        public var hotTime: String
        public var makerShare: String
    }

    public var apiVersion: String
    public var cursor: String
    public var windows: [Window]
    public var explain: Explain
}

public enum HelpView {
    public static let path = "/v1/help"

    /// The window that matches the period picked in the window: both use the same names ("6h", "1d", "1w", "1mo").
    public static func window(_ help: Help, for period: Dashboard.Period) -> Help.Window? {
        help.windows.first { $0.window == period.rawValue }
    }

    public struct Row: Equatable, Sendable, Identifiable {
        public var label: String
        public var value: String
        /// How the number is worked out: what opens under it.
        public var how: String
        public var id: String { label }
    }

    static func hours(_ seconds: Int) -> String {
        if seconds < 120 { return "\(seconds) seconds" }
        if seconds < 7200 { return "\(seconds / 60) minutes" }
        return "\(Format.decimal(Double(seconds) / 3600)) hours"
    }

    static func shares(_ list: [Help.Share]?) -> String {
        guard let list, !list.isEmpty else { return Format.notMeasured }
        return list.prefix(3).map { "\($0.name) \(Format.decimal($0.share)) percent" }.joined(separator: ", ")
    }

    /// The five numbers of the window, each with its explanation, in the owner's order.
    public static func rows(_ w: Help.Window, explain: Help.Explain) -> [Row] {
        let space = w.space?.bytes.map { total in
            Format.size(total) + (w.space?.perDayBytes.map { ", \(Format.size($0)) a day" } ?? "")
        }
        let full: String? = w.diskFull.flatMap { f in
            guard let at = f.at else { return nil }
            return (f.kind == "projected" ? "About " : "") + Format.when(at)
        }
        return [
            Row(label: "Space saved", value: space ?? Format.notMeasured, how: explain.space),
            Row(label: "Disk would have been full", value: full ?? Format.notMeasured, how: explain.diskFull),
            Row(label: "Memory saved", value: w.memory?.mb.map { Format.megabytes($0) } ?? Format.notMeasured, how: explain.memory),
            Row(label: "Time the Mac was hot", value: w.hot?.seconds.map(hours) ?? Format.notMeasured, how: explain.hotTime),
            Row(label: "Made by company", value: shares(w.makers?.companies), how: explain.makerShare),
            Row(label: "Made by source", value: shares(w.makers?.sources), how: explain.makerShare),
        ]
    }

    /// The same answer the contract gives for /v1/help, made up for tests and for a run with no engine.
    public static let madeUp = Data("""
    {"apiVersion":"1.5.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-7","windows":[
    {"window":"6h","from":"2026-12-24T04:00:00.000Z","to":"2026-12-24T10:00:00.000Z","covered":true,"space":{"bytes":52428800,"perDayBytes":209715200},"diskFull":{"at":"2026-12-25T02:00:00.000Z","kind":"projected"},"memory":{"mb":512},"hot":{"seconds":300,"hours":0.08},"makers":{"companies":[{"name":"Alpha Co","bytes":39321600,"share":75},{"name":"unknown","bytes":13107200,"share":25}],"sources":[{"name":"host/team/repo","bytes":52428800,"share":100}]}},
    {"window":"1d","from":"2026-12-23T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","covered":true,"space":{"bytes":104857600,"perDayBytes":104857600},"diskFull":{"at":"2026-12-25T02:00:00.000Z","kind":"projected"},"memory":{"mb":512},"hot":{"seconds":300,"hours":0.08},"makers":{"companies":[{"name":"Alpha Co","bytes":78643200,"share":75},{"name":"unknown","bytes":26214400,"share":25}],"sources":[{"name":"host/team/repo","bytes":104857600,"share":100}]}},
    {"window":"1w","from":"2026-12-17T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","covered":false,"space":null,"diskFull":null,"memory":null,"hot":null,"makers":null},
    {"window":"1mo","from":"2026-11-24T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","covered":false,"space":null,"diskFull":null,"memory":null,"hot":null,"makers":null}],
    "explain":{"space":"how space is worked out","diskFull":"how the date is worked out","memory":"how memory is worked out","hotTime":"how hot time is worked out","makerShare":"how the share is worked out"}}
    """.utf8)
}
