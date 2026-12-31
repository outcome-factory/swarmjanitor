import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct DashboardTests {
    func snapshot(scorecard: Data? = ScorecardView.madeUp, plan: Data? = Dashboard.madeUpPlan, counts: Data? = Dashboard.madeUpCounts) -> Dashboard.Snapshot {
        Dashboard.readAll { path in
            switch path {
            case Dashboard.countsPath: return counts
            case Dashboard.planPath: return plan
            case Dashboard.scorecardPath: return scorecard
            default: return Dashboard.madeUpState
            }
        }
    }

    @Test func oneRefreshAsksForTheScorecardOnce() {
        var asked: [String] = []
        let s = Dashboard.readAll { path in
            asked.append(path)
            return path == Dashboard.scorecardPath ? ScorecardView.madeUp : Dashboard.madeUpState
        }
        #expect(asked.filter { $0 == "/v1/scorecard" }.count == 1)
        #expect(ScorecardView.reading(of: s) == .card(s.scorecard!))
        #expect(ScorecardView.reading(of: Dashboard.readAll { _ in nil }) == .engineOff)
        #expect(ScorecardView.reading(of: snapshot(scorecard: Data("x".utf8))) == .unreadable)
    }

    @Test func eachRoutesMadeUpAnswerDecodes() throws {
        let counts = try JSONDecoder().decode(WindowCounts.self, from: Dashboard.madeUpCounts)
        #expect(counts.agents.running == 3 && counts.agents.stopped == 2)
        #expect(counts.periods.map(\.period) == ["hour", "6h", "day", "week", "month"])
        let plan = try JSONDecoder().decode(Plan.self, from: Dashboard.madeUpPlan)
        #expect(plan.things == 15 && plan.kinds.count == 2)
        let card = try JSONDecoder().decode(Scorecard.self, from: ScorecardView.madeUp)
        #expect(card.windows.map(\.window) == ["6h", "1d", "1w", "1mo"])
        let run = try JSONDecoder().decode(RunAnswer.self, from: Dashboard.madeUpRun)
        #expect(run.result == "started" && run.started)
    }

    @Test func theWindowShowsEveryNumberTheOwnerAskedFor() {
        let s = snapshot()
        #expect(Dashboard.counts(s) == [.init(label: "Agents running", value: "3"), .init(label: "Stopped, not cleared", value: "2"),
                                        .init(label: "Can be deleted now", value: "15")])
        let day = Dashboard.saved(s, .day)
        #expect(day.map(\.label) == ["Cleared", "Space saved", "RAM saved", "CPU saved", "Times it stepped in"])
        #expect(day[0].value == "31" && day[1].value == "104.9 MB" && day[2].value == "512.0 MB" && day[4].value == "6")
        #expect(Dashboard.rightNow(s.plan)[0] == "Run now would delete 15 things, freeing 4.2 GB")
        #expect(Dashboard.graph(s).map(\.bytes) == [52428800, 104857600, 104857600, 209715200])
    }

    @Test func aPeriodThatReachesBackLessThanItsLengthSaysSoInItsRowAndItsBar() {
        let s = snapshot()
        // The made-up week reaches back 1 day, the month 10 days; the day, 6 hours and their bars are whole.
        #expect(Dashboard.periodNote(s, .week) == "Week: 1 day of history")
        #expect(Dashboard.periodNote(s, .month) == "Month: 10 days of history")
        #expect(Dashboard.periodNote(s, .day) == nil && Dashboard.periodNote(s, .sixHours) == nil)
        #expect(Dashboard.periodNotes(s) == ["Week: 1 day of history", "Month: 10 days of history"])
        #expect(Dashboard.graph(s).map(\.history) == [nil, nil, "1 day of history", "10 days of history"])
        // The coverage track under a short bar is filled to the share covered (1 of 7 days, 10 of 30 days); the words under it
        // are the bar's history, the same words as the note beside the period.
        #expect(Dashboard.periodNotes(s) == zip(["Week", "Month"], Dashboard.graph(s).suffix(2).map { $0.history ?? "" }).map { "\($0): \($1)" })
        #expect(Dashboard.graph(s).map { $0.share.map { ($0 * 100).rounded() } } == [nil, nil, 14, 33])
        // Every picker choice has a Cleared value, the 6 hours and the month too.
        #expect(Dashboard.saved(s, .sixHours)[0].value == "9")
        #expect(Dashboard.saved(s, .month)[0].value == "212")
        #expect(Dashboard.saved(s, .sixHours)[4].value == "5" && Dashboard.saved(s, .month)[4].value == "40")
        let hours = Data(#"{"apiVersion":"1.5.0","cursor":"c","windows":[{"window":"1w","from":"a","to":"b","coveredHours":5,"numbers":{}}]}"#.utf8)
        #expect(Dashboard.history(snapshot(scorecard: hours), .week) == "5 hours of history")
        // An engine that does not say how far back it reaches claims nothing.
        #expect(Dashboard.history(snapshot(scorecard: nil, counts: nil), .week) == nil)
    }

    @Test func theBarHeightFollowsTheAmountByOneFixedRule() {
        // The same amount is the same height whatever the other bars hold; no amount is lower than a smaller one.
        #expect(Dashboard.barHeight(104_857_600) == Dashboard.graph(snapshot()).map { Dashboard.barHeight($0.bytes) }[1])
        let heights = [0, 1e6, 5e7, 1e8, 1e9, 3.1e9, 1e10, 5e10].map { Dashboard.barHeight($0) }
        #expect(heights == heights.sorted() && heights.first == 0 && heights.last == 1)
        #expect(Dashboard.barHeight(nil) == 0)
        #expect(Dashboard.barHeight(104_857_600) > Dashboard.barHeight(52_428_800))
    }

    @Test func theScorecardBelowTheGraphFollowsThePickedPeriod() throws {
        let card = try JSONDecoder().decode(Scorecard.self, from: ScorecardView.madeUp)
        let freed = Dashboard.Period.allCases.map { ScorecardView.window(card, for: $0)?.numbers.diskFreedBytes }
        #expect(freed == [52428800, 104857600, 104857600, 209715200])
    }

    @Test func aKindWithNothingSizedReadsNotMeasuredNeverZeroBytes() {
        let plan = Data(#"{"things":5,"bytes":0,"sized":0,"kinds":[{"kind":"temp","label":"Temporary files","things":3,"bytes":0,"sized":0},{"kind":"caches","label":"Caches","things":2,"bytes":4000000000,"sized":1}]}"#.utf8)
        let lines = Dashboard.rightNow(snapshot(plan: plan).plan)
        #expect(lines[1] == "Temporary files: 3, not measured")
        #expect(lines[2] == "Caches: 2, 4.0 GB (1 of 2 sized)")
    }

    @Test func aNullValueReadsNotMeasuredNeverZero() {
        let s = snapshot()
        #expect(Dashboard.saved(s, .day)[3].value == "not measured")   // cpuFreed is null in the contract's example
        #expect(Dashboard.saved(snapshot(counts: Data(#"{"agents":{},"periods":[]}"#.utf8)), .month)[0].value == "not measured")
        let none = snapshot(scorecard: nil, plan: nil, counts: nil)
        #expect(Dashboard.counts(none).map(\.value) == ["not measured", "not measured", "not measured"])
        #expect(Dashboard.saved(none, .week).allSatisfy { $0.value == "not measured" })
        #expect(Dashboard.rightNow(none.plan) == ["Run now would do: not measured"])
        #expect(Dashboard.graph(none).allSatisfy { $0.bytes == nil })
        let nulls = Data(#"{"things":null,"bytes":null,"kinds":[]}"#.utf8)
        #expect(Dashboard.rightNow(snapshot(plan: nulls).plan)[0] == "Run now would delete not measured things, freeing not measured")
    }

    @Test func runNowWordsEachAnswerOfTheEngine() {
        func answer(_ result: String, _ status: Int) -> String {
            Dashboard.run { _ in (status, Data(#"{"result":"\#(result)","started":false,"waits":false}"#.utf8)) }
        }
        #expect(Dashboard.run { _ in (202, Dashboard.madeUpRun) } == "A pass started now")
        #expect(answer("waits", 202) == "Waiting for the Mac to cool, then a pass starts")
        #expect(answer("running", 409) == "A pass is already running")
        #expect(Dashboard.run { _ in (501, Data(#"{"error":{"code":"no-run"}}"#.utf8)) } == "This engine cannot start a pass")
        #expect(Dashboard.run { _ in nil } == "Swarm Janitor is not running")
    }

    @Test func withNoEngineTheReadingIsOffAndNothingIsInvented() {
        let off = Dashboard.readAll { _ in nil }
        #expect(off.reading == .engineOff && off.counts == nil && off.plan == nil && off.scorecard == nil)
    }

    @Test func aStatusLineParsesForGetAndPost() {
        let r = Data("HTTP/1.0 409 Conflict\r\n\r\n{}".utf8)
        #expect(UnixSocket.parse(r)?.status == 409)
        #expect(UnixSocket.body(of: r) == nil)
    }

    @Test func theWindowReadsMadeUpAnswersWithNoEngine() {
        let reading = Dashboard.read { $0 == "/v1/state" ? Dashboard.madeUpState : nil }
        guard case .state(let s) = reading else { Issue.record("not a state"); return }
        #expect(s.verdict == "cool" && s.disk.low == false)
        #expect(Dashboard.headline(reading) == "Your Mac is cool")
        #expect(Dashboard.lines(reading) == ["31 percent of the disk is free", "Memory pressure: normal", "CPU at 12 percent"])
    }

    @Test func noAnswerAndAnOddAnswerAreNamed() {
        #expect(Dashboard.read { _ in nil } == .engineOff)
        #expect(Dashboard.read { _ in Data("{}".utf8) } == .unreadable)
        #expect(Dashboard.lines(.engineOff).isEmpty)
    }

    @Test func onlyAnOkAnswerHasABody() {
        #expect(UnixSocket.body(of: Data("HTTP/1.0 200 OK\r\n\r\n{\"a\":1}".utf8)) == Data("{\"a\":1}".utf8))
        #expect(UnixSocket.body(of: Data("HTTP/1.0 400 Bad\r\n\r\n{}".utf8)) == nil)
    }
}
