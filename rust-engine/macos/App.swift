import SwiftUI
import AppKit

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// One BierWave at a time: two copies would fight over the radio's serial port, the TCI port and the menu bar.
    /// The newest launch wins (so Xcode's Run always gets the fresh build); older copies are asked to quit, which
    /// stops their engines the normal way (the radio is left receiving).
    func applicationWillFinishLaunching(_ notification: Notification) {
        guard ProcessInfo.processInfo.environment["TRUSDX_SNAPSHOT_DIR"] == nil, let id = Bundle.main.bundleIdentifier else { return }
        let me = NSRunningApplication.current.processIdentifier
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: id).filter { $0.processIdentifier != me && !$0.isTerminated }
        guard !others.isEmpty else { return }
        for app in others { app.terminate() }
        let deadline = Date().addingTimeInterval(12)   // an engine stopping mid-transmission takes up to ~10 s
        while others.contains(where: { !$0.isTerminated }) && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
    }
    func applicationDidFinishLaunching(_ notification: Notification) {
        AppDelegate.endOrphanedEngines()
        if let dir = ProcessInfo.processInfo.environment["TRUSDX_SNAPSHOT_DIR"] { Snapshot.run(URL(fileURLWithPath: dir)) }
    }
    /// An engine whose app was killed (for example by Xcode's Stop) is adopted by launchd (parent 1) and could keep the
    /// TCI port and the radio. End only those orphans, under this and the app's earlier names; never a running app's own.
    static func endOrphanedEngines() {
        for name in ["bierwave-engine", "beerwave-engine", "airwave-engine"] {
            let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/pkill"); p.arguments = ["-P", "1", "-x", name]
            p.standardOutput = Pipe(); p.standardError = Pipe()
            try? p.run(); p.waitUntilExit()
        }
    }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let engine = Engine.shared
        guard engine.running else { return .terminateNow }
        var answered = false
        engine.stop { if !answered { answered = true; NSApp.reply(toApplicationShouldTerminate: true) } }
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) {
            guard !answered else { return }
            answered = true
            NSApp.reply(toApplicationShouldTerminate: false)
            let alert = NSAlert()
            alert.messageText = "The engine has not stopped"
            alert.informativeText = "Check the radio is receiving and switch it off if necessary, then quit again."
            alert.runModal()
        }
        return .terminateLater
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}

@main
struct TruSDXApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    let engine = Engine.shared
    var body: some Scene {
        Window("BierWave", id: "main") {
            ContentView(e: engine).frame(minWidth: 1280, minHeight: 800)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1500, height: 920)
        MenuBarExtra {
            MenuContent(engine: engine)
        } label: {
            HStack(spacing: 4) { Image(systemName: "waveform"); Text(engine.menuTitle) }
        }
    }
}

struct MenuContent: View {
    var engine: Engine
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        Text(engine.exitNote)
        if let hz = engine.status?.radioDialHz { Text("Dial \(hz) Hz") }
        Divider()
        Button("Show BierWave") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        if engine.running { Button("Stop engine") { engine.stop() } } else { Button("Start engine") { engine.start() } }
        Button("HALT TX") { engine.halt() }.disabled(!engine.running)
        Divider()
        Button("Quit BierWave") { NSApp.terminate(nil) }
    }
}

// MARK: - CI snapshot mode (TRUSDX_SNAPSHOT_DIR): runs the simulated radio and saves each tab as PNG.
// CI also runs a TCI client and a labelled demo WSJT-X UDP feed (macos/ci/), so panels have data.

enum Snapshot {
    static func run(_ dir: URL) {
        let engine = Engine.shared
        engine.snapshot = true
        engine.resetLogbookForSnapshot()
        engine.simulate = true; engine.txEnabled = false; engine.captureEnabled = false
        engine.listenPort = 50071; engine.wsjtxEnabled = true; engine.wsjtxPort = 2237; engine.dialHz = 14_074_000
        engine.myCall = ""; engine.myGrid = ""; engine.pskEnabled = false; engine.solarEnabled = true; engine.lookupEnabled = false; engine.notifyCalls = false
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var steps: [(Double, () -> Void)] = [(1, {
            // Anchored under the menu bar; on a small CI display the bottom extends off screen, which the captures still include.
            if let w = NSApp.windows.filter({ $0.isVisible && $0.frame.width > 400 }).first {
                let top = w.screen?.visibleFrame.maxY ?? 768
                w.setFrame(NSRect(x: 0, y: top - 920, width: 1500, height: 920), display: true)
            }
            engine.start()
        })]
        for tab in Tab.allCases {
            steps.append((tab == .operate ? 75 : 2, {
                engine.tab = tab
                if engine.selected == nil { engine.selected = engine.decodes.last(where: { $0.isCQ })?.id }
            }))
            steps.append((1.5, { capture(dir, "rx-\(tab.rawValue)") }))
        }
        steps.append((0.5, { engine.stop { engine.txEnabled = true; engine.txMode = .segments; engine.start() } }))
        steps.append((25, { engine.tab = .operate }))
        steps.append((2, { capture(dir, "tx-Operate") }))
        steps.append((0.5, { engine.stop { NSApp.terminate(nil) } }))
        var delay = 0.0
        for (wait, action) in steps { delay += wait; DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: action) }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay + 15) { exit(2) }   // never hang CI
    }
    static func capture(_ dir: URL, _ name: String) {
        guard let window = NSApp.windows.filter({ $0.isVisible && $0.frame.width > 400 })
                .max(by: { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }),
              let view = window.contentView?.superview ?? window.contentView,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { print("SNAPSHOT no window for \(name)"); return }
        // The window server's capture draws everything; the in-app render is the fallback.
        let shot = Process()
        shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        shot.arguments = ["-x", "-o", "-l\(window.windowNumber)", dir.appendingPathComponent(name + "-window.png").path]
        if (try? shot.run()) != nil { shot.waitUntilExit() }
        view.cacheDisplay(in: view.bounds, to: rep)
        if let png = rep.representation(using: .png, properties: [:]) {
            try? png.write(to: dir.appendingPathComponent(name + ".png"))
            print("SNAPSHOT \(name).png \(rep.pixelsWide)x\(rep.pixelsHigh)")
        }
    }
}
