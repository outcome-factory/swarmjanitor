import Foundation
import Testing
@testable import SwarmJanitorCore

// One wording, one unit format and one time zone for every value of the menu bar window (OSS-10041).
@Suite struct FormatTests {
    func snapshot() -> Dashboard.Snapshot {
        Dashboard.readAll { Dashboard.madeUp($0) }
    }

    @Test func zeroIsZeroBytesInEveryPlaceNeverZeroMegabytes() {
        #expect(Format.size(0) == "0 B")
        #expect(Format.megabytes(0) == "0 B")
        #expect(Format.size(999) == "999 B")
        #expect(Format.size(1_500_000) == "1.5 MB")
        #expect(Format.size(4_200_000_000) == "4.2 GB")
        #expect(Format.size(4_000_000_000) == "4 GB")
        #expect(Format.size(999_960) == "1 MB")
        #expect(Format.size(nil) == Format.notMeasured)
    }

    @Test func theSameFigureReadsTheSameInTheTopBlockAndTheScorecard() {
        let s = snapshot()
        let top = Dictionary(uniqueKeysWithValues: Dashboard.saved(s, .day).map { ($0.label, $0.value) })
        let card = Dictionary(uniqueKeysWithValues: ScorecardView.rows(ScorecardView.window(s.scorecard!, for: .day)!.numbers).map { ($0.label, $0.value) })
        for label in ["Space saved", "Memory saved", "CPU saved", "Times it stepped in"] {
            #expect(top[label] != nil && top[label] == card[label], "\(label)")
        }
        #expect(top["Memory saved"] == "512 MB")
    }

    @Test func oneWordingForANumberThatIsNotKnownInEveryPart() {
        let s = Dashboard.readAll { _ in nil }
        var values = Dashboard.counts(s).map(\.value) + Dashboard.saved(s, .week).map(\.value)
        values += ScorecardView.rows(.init()).map(\.value)
        values.append(ScorecardView.hotRow(.init(window: "1w", from: "", to: "", numbers: .init(), hot: nil)).value)
        values.append(contentsOf: Dashboard.lines(.state(try! JSONDecoder().decode(EngineState.self, from: Data(#"{"apiVersion":"1","cursor":"1","verdict":"cool","engine":{},"disk":{"low":false},"memory":{},"cpu":{}}"#.utf8)))))
        #expect(values.allSatisfy { $0.hasSuffix(Format.notMeasured) })
        let help = try! JSONDecoder().decode(Help.self, from: HelpView.madeUp)
        #expect(HelpView.rows(help.windows[2], explain: help.explain).allSatisfy { $0.value == Format.notMeasured })
        #expect(ItemGroups.heading(.init(name: "never", title: "Never cleared", total: 0, items: [], read: false)).hasSuffix(Format.notMeasured))
        #expect(SpaceView.note(.engineOff) == Format.notMeasured)
    }

    @Test func everyPeriodShowsTheSameRows() {
        let s = snapshot()
        let labels = Dashboard.saved(s, .day).map(\.label)
        for p in Dashboard.Period.allCases { #expect(Dashboard.saved(s, p).map(\.label) == labels) }
        #expect(Dashboard.saved(s, .sixHours)[0] == .init(label: "Cleared", value: Format.notMeasured))
    }

    @Test func theTwoBlocksOfOnePeriodAgree() {
        let s = snapshot()
        for p in [Dashboard.Period.sixHours, .day] {
            let top = Dictionary(uniqueKeysWithValues: Dashboard.saved(s, p).map { ($0.label, $0.value) })
            let w = HelpView.window(s.help!, for: p)!
            let help = Dictionary(uniqueKeysWithValues: HelpView.rows(w, explain: s.help!.explain).map { ($0.label, $0.value) })
            #expect(help["Space saved"]!.hasPrefix(top["Space saved"]!), "\(p)")
            #expect(help["Memory saved"] == top["Memory saved"], "\(p)")
        }
    }

    @Test func bothCpuRowsUseOneWording() {
        let n = Scorecard.Numbers(cpuFreed: 0, ownCpuPct: 0)
        let rows = Dictionary(uniqueKeysWithValues: ScorecardView.rows(n).map { ($0.label, $0.value) })
        #expect(rows["CPU saved"] == "0 percent of one core" && rows["Its own CPU"] == "0 percent of one core")
    }

    @Test func theHotCountIsARowLikeTheOthers() {
        let w = ScorecardView.window(snapshot().scorecard!, for: .day)!
        #expect(ScorecardView.hotRow(w) == .init(label: "Times the Mac went hot", value: "1"))
        let zero = Scorecard.Window(window: "1d", from: "", to: "", numbers: { var n = Scorecard.Numbers(); n.hotTimes = 0; return n }(), hot: [])
        #expect(ScorecardView.hotRow(zero).value == "0")
    }

    @Test func aTimeIsInTheZoneOfTheMacNotUtc() {
        let ny = TimeZone(identifier: "America/New_York")!, tokyo = TimeZone(identifier: "Asia/Tokyo")!
        let us = Locale(identifier: "en_US")
        let a = Format.when("2026-12-25T02:00:00.000Z", zone: ny, locale: us)
        let b = Format.when("2026-12-25T02:00:00.000Z", zone: tokyo, locale: us)
        #expect(a.contains("Dec 24, 2026") && a.contains("9:00") && a.contains("PM"))
        #expect(b.contains("Dec 25, 2026") && b.contains("11:00") && b.contains("AM"))
        #expect(!a.contains("UTC") && !a.contains("T02"))
        #expect(Format.when("not a time") == "not a time")
    }

    @Test func theDiskFullTimeInTheHelpRowIsLocal() {
        let help = try! JSONDecoder().decode(Help.self, from: HelpView.madeUp)
        let row = HelpView.rows(help.windows[0], explain: help.explain).first { $0.label == "Disk would have been full" }!
        #expect(row.value == "About " + Format.when("2026-12-25T02:00:00.000Z"))
        #expect(!row.value.contains("UTC"))
    }
}

@Suite struct KindRowsTests {
    @Test func eachKindIsARowWithItsCountAndSizeOnTheRight() {
        let plan = try! JSONDecoder().decode(Plan.self, from: Data(#"{"things":5,"bytes":0,"sized":0,"kinds":[{"kind":"temp","label":"Temporary files","things":3,"bytes":0,"sized":0},{"kind":"caches","label":"Caches","things":2,"bytes":0,"sized":2}]}"#.utf8))
        #expect(Dashboard.kindRows(plan) == [.init(label: "Temporary files", value: "3 things · Not measured yet"), .init(label: "Caches", value: "2 things · 0 B")])
        #expect(Dashboard.kindRows(nil).isEmpty)
    }
}
