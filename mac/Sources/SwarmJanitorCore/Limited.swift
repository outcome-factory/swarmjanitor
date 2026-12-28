import Foundation

// One limit for every list in the small window: the first rows, and a count of what is left for the dashboard.
// Used by the folder lists, Right now and Disk space, so the window stays shorter than the screen.

public enum Limited {
    /// The most rows the small window shows for one list; the dashboard shows them all.
    public static let windowRows = 5

    /// The first `cap` lines, and how many are left out. `total` is the size of the whole list when the lines
    /// are only its first page.
    public static func rows(_ lines: [String], cap: Int = windowRows, total: Int? = nil) -> (rows: [String], more: Int) {
        let shown = min(cap, lines.count)
        return (Array(lines.prefix(cap)), max(total ?? lines.count, lines.count) - shown)
    }
}
