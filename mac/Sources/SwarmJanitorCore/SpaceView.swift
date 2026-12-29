import Foundation

// The space view of the menu bar window: disk space per agent, per session and per kind, read from GET /v1/space of
// Swarm Janitor's API (docs/api/openapi.json) and nothing else. Its own file: the other views do not share its code.

public struct SpaceCounts: Decodable, Equatable, Sendable {
    public var clearable: Double
    public var backstop: Double
    public var never: Double
    public var kept: Double
}

public struct SpaceGroup: Decodable, Equatable, Sendable {
    public var key: String
    public var counts: SpaceCounts
    public var bytes: SpaceCounts
    public var sized: SpaceCounts
}

public struct SpaceAnswer: Decodable, Equatable, Sendable {
    public var by: String
    public var walkedAt: String?
    public var items: [SpaceGroup]
    public var next: String?
}

public enum SpaceBy: String, CaseIterable, Sendable {
    case agent, session, kind

    public var title: String {
        switch self {
        case .agent: return "Per agent"
        case .session: return "Per session"
        case .kind: return "Per kind"
        }
    }
}

public enum SpaceView {
    public enum Reading: Equatable, Sendable {
        case groups(by: SpaceBy, [SpaceGroup], walkedAt: String?)
        case engineOff
        case unreadable
    }

    public static let pageLimit = 200
    public static let maxPages = 5

    public static func path(by: SpaceBy, after: String? = nil) -> String {
        var path = "/v1/space?by=\(by.rawValue)&limit=\(pageLimit)"
        if let after, let escaped = after.addingPercentEncoding(withAllowedCharacters: .alphanumerics) { path += "&after=\(escaped)" }
        return path
    }

    /// Reads every page of the answer (at most `maxPages`).
    public static func read(by: SpaceBy, _ get: ApiTransport) -> Reading {
        var groups: [SpaceGroup] = []
        var walkedAt: String?
        var after: String?
        for _ in 0..<maxPages {
            guard let data = get(path(by: by, after: after)) else { return .engineOff }
            guard let answer = try? JSONDecoder().decode(SpaceAnswer.self, from: data), answer.by == by.rawValue else { return .unreadable }
            groups += answer.items
            walkedAt = answer.walkedAt
            guard let next = answer.next else { break }
            after = next
        }
        return .groups(by: by, groups, walkedAt: walkedAt)
    }

    /// The whole size of a group: every state added up.
    public static func total(_ group: SpaceGroup) -> Double {
        group.bytes.clearable + group.bytes.backstop + group.bytes.never + group.bytes.kept
    }

    /// One group of the window: its name and whole size as a row (value on the right, like every other number of the
    /// window), and under it the split by state and how many folders were sized. A size is only what the engine's walk
    /// measured, so the detail says how many folders that was.
    public struct Entry: Equatable, Sendable, Identifiable {
        public var label: String
        public var value: String
        public var detail: String
        public var id: String { label }
    }

    public static func entry(_ group: SpaceGroup) -> Entry {
        let b = group.bytes, c = group.counts, s = group.sized
        let counted = Int(c.clearable + c.backstop + c.never + c.kept)
        let sized = Int(s.clearable + s.backstop + s.never + s.kept)
        return Entry(label: group.key, value: Format.size(total(group)),
                     detail: "\(Format.size(b.clearable)) clear now, \(Format.size(b.backstop)) later, "
                         + "\(Format.size(b.never)) never, \(Format.size(b.kept)) kept; \(sized) of \(counted) folders sized")
    }

    /// The groups, the biggest first; empty when there are none to show.
    public static func entries(_ reading: Reading) -> [Entry] {
        guard case .groups(_, let groups, _) = reading else { return [] }
        return groups.sorted { (total($0), $1.key) > (total($1), $0.key) }.map(entry)
    }

    /// The note shown instead of rows when there are no groups: the engine is off, unreadable or has found no folders.
    public static func note(_ reading: Reading?) -> String? {
        switch reading {
        case .none: return "Reading space…"
        case .some(.engineOff), .some(.unreadable): return Format.notMeasured
        case .some(.groups(_, let groups, _)): return groups.isEmpty ? "No folders found yet" : nil
        }
    }

    /// The same answer the contract gives for /v1/space, made up for tests and for a run with no engine.
    public static func madeUp(by: SpaceBy) -> Data {
        let key = ["agent": "desktop", "session": "s-1", "kind": "session-scratch"][by.rawValue] ?? "desktop"
        return Data("""
        {"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-2","by":"\(by.rawValue)",
        "walkedAt":"2026-12-24T09:50:00.000Z","items":[
        {"key":"\(key)","counts":{"clearable":12,"backstop":3,"never":1,"kept":7},"bytes":{"clearable":4200000000,"backstop":310000000,"never":0,"kept":0},"sized":{"clearable":12,"backstop":3,"never":0,"kept":0}},
        {"key":"unknown","counts":{"clearable":0,"backstop":5,"never":0,"kept":2},"bytes":{"clearable":0,"backstop":90000000,"never":0,"kept":0},"sized":{"clearable":0,"backstop":5,"never":0,"kept":0}}],
        "next":null,"total":2}
        """.utf8)
    }
}
