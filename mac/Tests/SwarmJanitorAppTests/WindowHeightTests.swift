import AppKit
import SwiftUI
import Testing
import SwarmJanitorCore
@testable import swarmjanitor_app

// The menu bar window must stay shorter than the screen however much the engine reports, so Run now, Open the
// dashboard and Quit stay in reach. It is drawn at its real width with the largest answers.

@MainActor
@Suite struct WindowHeightTests {
    nonisolated static let kinds = (1...20).map { #"{"kind":"k\#($0)","label":"Kind number \#($0) of things that can be cleared","things":\#($0 * 3),"bytes":\#($0 * 100_000_000),"sized":\#($0 * 3)}"# }
    nonisolated static let plan = Data(#"{"things":630,"bytes":21000000000,"sized":630,"kinds":[\#(kinds.joined(separator: ","))]}"#.utf8)

    static func spaceGroups(_ n: Int) -> [SpaceGroup] {
        let items = (1...n).map { #"{"key":"session-number-\#($0)-with-a-long-name","counts":{"clearable":12,"backstop":3,"never":1,"kept":7},"bytes":{"clearable":\#($0 * 1000000),"backstop":310000000,"never":0,"kept":0},"sized":{"clearable":12,"backstop":3,"never":0,"kept":0}}"# }
        let answer = Data(#"{"by":"session","walkedAt":null,"items":[\#(items.joined(separator: ","))],"next":null}"#.utf8)
        return try! JSONDecoder().decode(SpaceAnswer.self, from: answer).items
    }

    static func folderGroup(_ g: (name: String, title: String)) -> ItemGroups.Group {
        let items = (1...20).map { #"{"path":"/tmp/example-build-\#($0)","agent":"desktop","session":"s-1","kind":"session-scratch","reason":"the judge lets it go now because the session ended and nothing reads it"}"# }
        let answer = Data(#"{"group":"\#(g.name)","omitted":0,"items":[\#(items.joined(separator: ","))],"total":400}"#.utf8)
        let decoded = try! JSONDecoder().decode(ItemsAnswer.self, from: answer)
        return ItemGroups.Group(name: g.name, title: g.title, total: decoded.total, items: decoded.items, read: true)
    }

    @Test func theWindowStaysUnder700PointsWithTheLargestAnswers() {
        let get: ApiTransport = { path in
            switch path {
            case Dashboard.planPath: return Self.plan
            case Dashboard.countsPath: return Dashboard.madeUpCounts
            case ScorecardView.path: return ScorecardView.madeUp
            default: return Dashboard.madeUpState
            }
        }
        let model = Model(get: get, post: { _ in nil })
        model.snapshot = Dashboard.readAll(get)
        let groups = GroupsModel(get: get)
        groups.groups = ItemGroups.groups.prefix(3).map(Self.folderGroup)
        let space = SpaceModel(get: get)
        space.reading = .groups(by: .session, Self.spaceGroups(300), walkedAt: nil)

        let host = NSHostingView(rootView: DashboardView(model: model, groups: groups, space: space))
        host.frame = NSRect(x: 0, y: 0, width: 320, height: 10)
        host.layoutSubtreeIfNeeded()
        #expect(host.fittingSize.width <= 320)
        #expect(host.fittingSize.height < 700)
    }
}
