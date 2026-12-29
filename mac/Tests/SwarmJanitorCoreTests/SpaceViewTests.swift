import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct SpaceViewTests {
    @Test func readsEachGroupingFromTheApiAndMatchesItsAnswer() {
        for by in SpaceBy.allCases {
            var asked: [String] = []
            let reading = SpaceView.read(by: by) { path in asked.append(path); return SpaceView.madeUp(by: by) }
            #expect(asked == ["/v1/space?by=\(by.rawValue)&limit=200"])
            guard case .groups(let got, let groups, let walkedAt) = reading else { Issue.record("no groups"); return }
            #expect(got == by)
            #expect(walkedAt == "2026-12-24T09:50:00.000Z")
            #expect(groups.map(\.key).count == 2)
            #expect(groups[0].bytes.clearable == 4_200_000_000)
        }
    }

    @Test func entriesShowTheWholeSizeAsAValueThenEachStateBiggestFirst() {
        let reading = SpaceView.read(by: .agent) { _ in SpaceView.madeUp(by: .agent) }
        #expect(SpaceView.entries(reading) == [
            .init(label: "desktop", value: "4.5 GB", detail: "4.2 GB clear now, 310 MB later, 0 B never, 0 B kept; 15 of 23 folders sized"),
            .init(label: "unknown", value: "90 MB", detail: "0 B clear now, 90 MB later, 0 B never, 0 B kept; 5 of 7 folders sized")])
        #expect(SpaceView.note(reading) == nil)
    }

    @Test func aNoteReplacesTheRowsWhenThereAreNone() {
        #expect(SpaceView.note(.engineOff) == Format.notMeasured)
        #expect(SpaceView.note(.unreadable) == Format.notMeasured)
        #expect(SpaceView.note(.groups(by: .agent, [], walkedAt: nil)) == "No folders found yet")
        #expect(SpaceView.entries(.engineOff).isEmpty)
    }

    @Test func aGroupWithUnsizedFoldersSaysSo() {
        let zero = SpaceCounts(clearable: 0, backstop: 0, never: 0, kept: 0)
        let group = SpaceGroup(key: "a", counts: SpaceCounts(clearable: 4, backstop: 0, never: 0, kept: 0),
                               bytes: SpaceCounts(clearable: 2000, backstop: 0, never: 0, kept: 0),
                               sized: SpaceCounts(clearable: 3, backstop: 0, never: 0, kept: 0))
        #expect(SpaceView.entry(group) == .init(label: "a", value: "2 KB", detail: "2 KB clear now, 0 B later, 0 B never, 0 B kept; 3 of 4 folders sized"))
        #expect(zero.kept == 0)
    }

    @Test func keptAndNeverSpaceCountsInTheTotalAndTheSort() {
        func g(_ key: String, kept: Double, clearable: Double) -> SpaceGroup {
            SpaceGroup(key: key, counts: SpaceCounts(clearable: 1, backstop: 0, never: 0, kept: 1),
                       bytes: SpaceCounts(clearable: clearable, backstop: 0, never: 5000, kept: kept),
                       sized: SpaceCounts(clearable: 1, backstop: 0, never: 0, kept: 1))
        }
        let big = g("big-kept", kept: 9_000_000, clearable: 0), small = g("small", kept: 0, clearable: 1000)
        #expect(SpaceView.total(big) == 9_005_000)
        #expect(SpaceView.entries(.groups(by: .agent, [small, big], walkedAt: nil)).map(\.label) == ["big-kept", "small"])
        #expect(SpaceView.entry(big) == .init(label: "big-kept", value: "9 MB", detail: "0 B clear now, 0 B later, 5 KB never, 9 MB kept; 2 of 2 folders sized"))
    }

    @Test func followsPagesAndStopsWhenNothingAnswers() {
        var calls = 0
        let page1 = Data(#"{"by":"kind","walkedAt":null,"items":[{"key":"a","counts":{"clearable":1,"backstop":0,"never":0,"kept":0},"bytes":{"clearable":1,"backstop":0,"never":0,"kept":0},"sized":{"clearable":1,"backstop":0,"never":0,"kept":0}}],"next":"c1"}"#.utf8)
        let reading = SpaceView.read(by: .kind) { path in
            calls += 1
            if calls == 1 { return page1 }
            #expect(path.hasSuffix("&after=c1"))
            return SpaceView.madeUp(by: .kind)
        }
        guard case .groups(_, let groups, _) = reading else { Issue.record("no groups"); return }
        #expect(groups.count == 3)
        #expect(SpaceView.read(by: .kind) { _ in nil } == .engineOff)
        #expect(SpaceView.read(by: .kind) { _ in Data("{}".utf8) } == .unreadable)
        #expect(SpaceView.read(by: .agent) { _ in SpaceView.madeUp(by: .kind) } == .unreadable)
    }

}
