import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct ScorecardTests {
    private func card() -> Scorecard {
        guard case .card(let c) = ScorecardView.read({ _ in ScorecardView.madeUp }) else { fatalError("made-up answer must read") }
        return c
    }

    @Test func readsTheContractsExampleAnswer() {
        #expect(card().windows.map(\.window) == ["6h", "1d", "1w", "1mo"])
    }

    @Test func theScorecardFollowsThePeriodPicked() {
        for period in Dashboard.Period.allCases {
            #expect(ScorecardView.window(card(), for: period)?.window == period.rawValue)
        }
    }

    @Test func showsEveryNumberWithItsUnit() {
        let rows = ScorecardView.rows(card().windows[0].numbers)
        #expect(rows.count == 11)
        let byLabel = Dictionary(uniqueKeysWithValues: rows.map { ($0.label, $0.value) })
        #expect(byLabel["Space saved"] == "52.4 MB")
        #expect(byLabel["Memory saved"] == "512 MB")
        #expect(byLabel["Its own CPU"] == "0.6 percent of one core")
        #expect(byLabel["Processes stopped"] == "2")
        #expect(byLabel["Times it stepped in"] == "5")
    }

    @Test func aNumberNotMeasuredSaysSoInsteadOfZero() {
        let rows = ScorecardView.rows(card().windows[0].numbers)
        let byLabel = Dictionary(uniqueKeysWithValues: rows.map { ($0.label, $0.value) })
        for label in ["Right", "Wrong", "Finished things missed", "Left alone, could not classify", "CPU saved"] {
            #expect(byLabel[label] == Format.notMeasured)
        }
        let week = ScorecardView.rows(card().windows[2].numbers)
        #expect(week.allSatisfy { $0.value == Format.notMeasured })
    }

    @Test func hotTimesAreBarsPlacedInTheWindow() {
        let w = card().windows[0]
        let bars = ScorecardView.bars(w)
        #expect(bars?.count == 1)
        #expect(bars?.first?.kind == "memory")
        #expect((bars?.first?.position ?? -1) > 0.8 && (bars?.first?.position ?? 2) < 1)
        #expect(ScorecardView.hotRow(w) == .init(label: "Times the Mac went hot", value: "1"))
    }

    @Test func memoryAndCpuBarsDifferByLetterNotOnlyColour() {
        #expect(ScorecardView.letter("memory") == "M")
        #expect(ScorecardView.letter("cpu") == "C")
        #expect(ScorecardView.bars(card().windows[0])?.first?.letter == "M")
        #expect(ScorecardView.hotLegend.contains("M") && ScorecardView.hotLegend.contains("C"))
    }

    @Test func hotTimesNotMeasuredGiveNoGraph() {
        let w = card().windows[2]
        #expect(ScorecardView.bars(w) == nil)
        #expect(ScorecardView.hotRow(w) == .init(label: "Times the Mac went hot", value: "Not measured yet"))
    }

    @Test func noEngineAndUnreadableAreNamed() {
        #expect(ScorecardView.read({ _ in nil }) == .engineOff)
        #expect(ScorecardView.read({ _ in Data("{}".utf8) }) == .unreadable)
    }
}
