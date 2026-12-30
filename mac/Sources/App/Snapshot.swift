import AppKit
import SwiftUI
import SwarmJanitorCore

// --snapshot <folder>: each window is drawn from its own view into a bitmap and written as a PNG. No window is ordered
// onto a display, the app is never activated (accessory policy) and no menu bar item is made. It reads the same
// api.sock as the app, or the made-up answers with SWARMJANITOR_MADE_UP=1.

@MainActor
enum Snapshot {
    /// How long the views are given to read their answers before they are drawn.
    static let settle: TimeInterval = 2

    static func run(folder: String) -> Int32 {
        let env = ProcessInfo.processInfo.environment
        let settings = env["SWARMJANITOR_DIR"] ?? (NSHomeDirectory() + "/.swarmjanitor")
        let socket = settings + "/" + Dashboard.socketName
        let get: ApiTransport
        let post: ApiPoster
        if env["SWARMJANITOR_MADE_UP"] == "1" {
            get = { path in
                if path == ScorecardView.path { return ScorecardView.madeUp }
                if let group = ItemGroups.madeUp.keys.first(where: { path == ItemGroups.path($0) }) { return ItemGroups.madeUp[group] }
                if path.hasPrefix(Distribution.clearedPath) { return Distribution.madeUpCleared }
                if let by = SpaceBy.allCases.first(where: { path.hasPrefix("/v1/space?by=\($0.rawValue)&") }) { return SpaceView.madeUp(by: by) }
                return Dashboard.madeUp(path)
            }
            post = { path in path == Dashboard.runPath ? (202, Dashboard.madeUpRun) : nil }
        } else {
            get = { path in UnixSocket.get(socket: socket, path) }
            post = { path in UnixSocket.post(socket: socket, path) }
        }

        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)

        let model = Model(get: get, post: post)
        let groups = GroupsModel(get: get)
        let space = SpaceModel(get: get)
        let distribution = DistributionModel()
        distribution.configure(get: get)
        model.refresh()
        groups.refresh()
        space.refresh()
        RunLoop.main.run(until: Date().addingTimeInterval(settle))

        do { try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true) } catch { return 1 }
        let menu = NSHostingView(rootView: DashboardView(model: model, groups: groups, space: space))
        let dashboard = NSHostingView(rootView: DistributionView(model: distribution))
        let pictures: [(String, NSView, NSSize)] = [
            (AppFlags.snapshotFiles[0], menu, NSSize(width: 320, height: max(menu.fittingSize.height, 200))),
            (AppFlags.snapshotFiles[1], dashboard, NSSize(width: 900, height: 700)),
        ]
        for (name, view, size) in pictures {
            guard let data = png(of: view, size: size) else { return 1 }
            do { try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name)) } catch { return 1 }
        }
        return 0
    }

    /// The view drawn in a window that is never shown, so it has no screen and takes no focus.
    static func png(of view: NSView, size: NSSize) -> Data? {
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = view
        view.frame = NSRect(origin: .zero, size: size)
        view.layoutSubtreeIfNeeded()
        guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: rep)
        return rep.representation(using: .png, properties: [:])
    }
}
