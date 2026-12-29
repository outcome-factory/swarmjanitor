import Foundation

// One way to write each kind of value in the menu bar window, so the same number reads the same wherever it shows:
// a size always in decimal B, KB, MB, GB or TB (zero is "0 B" in every place), a missing number always the same words,
// and a time always in the zone of the Mac.

public enum Format {
    /// The one wording of a number that is not known. A missing number is never shown as a zero.
    public static let notMeasured = "Not measured yet"

    public static func count(_ n: Int?) -> String { n.map(String.init) ?? notMeasured }

    /// At most one decimal, none when it is whole: 512, 104.9.
    public static func decimal(_ v: Double) -> String {
        let r = (v * 10).rounded() / 10
        return r == r.rounded() ? String(Int(r)) : String(format: "%.1f", r)
    }

    /// Decimal units: 0 is "0 B", 4200000000 is "4.2 GB". nil reads notMeasured.
    public static func size(_ bytes: Double?) -> String {
        guard let bytes else { return notMeasured }
        let units = ["B", "KB", "MB", "GB", "TB"]
        var value = max(0, bytes), unit = 0
        while value >= 1000 && unit < units.count - 1 { value /= 1000; unit += 1 }
        if unit == 0 { return "\(Int(value)) B" }
        // 999.95 KB rounds to 1000: carry it to the next unit.
        if (value * 10).rounded() / 10 >= 1000 && unit < units.count - 1 { value /= 1000; unit += 1 }
        return "\(decimal(value)) \(units[unit])"
    }

    public static func megabytes(_ mb: Double?) -> String { size(mb.map { $0 * 1_000_000 }) }

    public static func percent(_ pct: Double?) -> String { pct.map { "\(decimal($0)) percent" } ?? notMeasured }

    /// CPU time given back, as a share of one core.
    public static func cores(_ pct: Double?) -> String { pct.map { "\(decimal($0)) percent of one core" } ?? notMeasured }

    /// A time from the engine (an ISO 8601 text in UTC) in the zone of the Mac, with the zone named: "Dec 25, 2026 at 2:00 AM EST".
    public static func when(_ iso: String, zone: TimeZone = .current, locale: Locale = .current) -> String {
        let withFraction = ISO8601DateFormatter()
        withFraction.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter()
        guard let date = withFraction.date(from: iso) ?? plain.date(from: iso) else { return iso }
        let f = DateFormatter()
        f.locale = locale
        f.timeZone = zone
        f.setLocalizedDateFormatFromTemplate("yMMMdjmmz")
        return f.string(from: date)
    }
}
