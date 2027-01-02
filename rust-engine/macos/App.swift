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
        engine.simulate = true; engine.useKiwi = false; engine.txEnabled = false; engine.captureEnabled = false
        engine.listenPort = 50071; engine.wsjtxEnabled = true; engine.wsjtxPort = 2237; engine.dialHz = 14_074_000
        engine.myCall = ""; engine.myGrid = ""; engine.pskEnabled = false; engine.solarEnabled = true; engine.lookupEnabled = false; engine.notifyCalls = false
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        setvbuf(stdout, nil, _IOLBF, 0)
        /// Steps that wait, for up to 20 s, until something is so: the key is the step's place in the list.
        var hold: [Int: () -> Bool] = [:]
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
            steps.append((tab == .cw ? 6 : 1.5, { capture(dir, "rx-\(tab.rawValue)".replacingOccurrences(of: " ", with: "-")) }))
            if tab == .cw {     // and the practice room with a made-up contact under way
                steps.append((0.2, { engine.myCall = "N0XYZ"; let c = engine.cw; c.use(.practice); c.pKind = "qso"; c.pWpm = 25; c.pSnr = 10; c.pQrm = 2; c.pHide = false; c.startPractice() }))
                steps.append((16, { let c = engine.cw; if let s = c.suggestions.first { c.accept(s) }; c.myName = "SAM"; c.insert(c.macros[2]) }))
                steps.append((1, { capture(dir, "cw-practice") }))
                steps.append((0.2, { engine.cw.wpm = 20 }))
                steps.append((0.5, { engine.cw.send() }))      // once the preview has been checked again at the new speed
                steps.append((5, { capture(dir, "cw-practice-sending"); check("practice sends", engine.cw.busy && engine.cw.lines.contains { $0.mine })
                    let after = engine.cw.lines.drop { !$0.mine }.dropFirst(); check("your own sending reads back on one line", after.count == 1 && after.first!.chars.count > 2) }))
                steps.append((0.5, { engine.cw.abort() }))
                steps.append((1.5, { check("abort stops it", !engine.cw.busy && engine.cw.lines.last(where: { $0.mine })?.note == "stopped" && !engine.cw.draft.isEmpty); checks(engine); engine.cw.use(.radio); engine.myCall = "" }))
            }
        }
        steps.append((0.5, { engine.txMode = .segments; engine.turnOnTransmit() }))
        steps.append((25, { engine.tab = .operate }))
        steps.append((2, { capture(dir, "tx-Operate") }))
        // CW on the simulated radio, once its firmware check is over: off until enabled, sends, returns to receive.
        steps.append((1, { engine.myCall = "N0XYZ"; engine.tune(7_030_000); engine.tab = .cw; check("CW transmit starts off", !engine.cw.armed) }))
        hold[steps.count] = { engine.cw.armProblem == nil }
        steps.append((45, { engine.cw.zeroBeat = false; engine.cw.draft = "CQ CQ DE N0XYZ N0XYZ K"; engine.cw.arm() }))
        hold[steps.count] = { engine.cw.sendProblem == nil }
        steps.append((1, { check("CW transmit enabled: \(engine.cw.sendProblem ?? "ready")", engine.cw.armed); engine.cw.send() }))
        hold[steps.count] = { engine.cw.onAir }
        steps.append((5, { capture(dir, "tx-CW"); check("transmit was turned on", engine.policy != "receive_only"); check("the simulated radio is sending", engine.cw.onAir) }))
        hold[steps.count] = { engine.cw.tx?.state == "done" && !engine.transmitting }
        steps.append((14, { check("back to receive: \(engine.cw.tx?.state ?? "?")", engine.cw.tx?.state == "done" && !engine.transmitting && engine.cw.lines.last?.text == "CQ CQ DE N0XYZ N0XYZ K") }))
        steps.append((0.2, { if let w = NSApp.windows.filter({ $0.isVisible && $0.frame.width > 400 }).first { w.setContentSize(NSSize(width: 1280, height: 800)) } }))
        steps.append((1.5, { capture(dir, "cw-smallest-window") }))
        steps.append((0.5, { engine.tab = .logbook }))
        steps.append((1, { check("leaving the tab turns CW transmit off", !engine.cw.armed) }))
        steps.append((0.5, { engine.stop { NSApp.terminate(nil) } }))
        // One after another: timers all set at the start may run late, and then together.
        func run(_ i: Int) {
            guard i < steps.count else { return }
            func go(_ tries: Int) {
                if let ready = hold[i], !ready(), tries > 0 { DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { go(tries - 1) }; return }
                steps[i].1(); run(i + 1)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + steps[i].0) { go(100) }
        }
        run(0)
        DispatchQueue.main.asyncAfter(deadline: .now() + steps.reduce(0) { $0 + $1.0 } + 100) { exit(2) }   // never hang CI
    }
    static func check(_ what: String, _ ok: Bool) { print("SNAPSHOT CHECK \(ok ? "ok" : "FAILED"): \(what)") }
    /// Text logic that only exists in Swift.
    static func checks(_ e: Engine) {
        for (w, yes) in [("N0XYZ", true), ("3A2BCD", true), ("VP2E/K0ABC", true), ("W1AW/4", true), ("E71A", true), ("5NN", false), ("599", false), ("73", false), ("CQ", false), ("UR", false)] { check("callsign \(w)", CwDesk.isCall(w) == yes) }
        let c = e.cw; c.newContact(); c.draft = ""; c.insert(CwMacro(name: "", text: "{HISCALL} de {MYCALL}")); check("an unknown name stays visible", c.draft == "{HISCALL} DE N0XYZ")
        c.take(call: "K0ABC"); c.qth = "TOWN"; c.name = "BOB"; var q = c.loggedEntry; q.freqHz = 7_030_600
        let a = e.adif(only: [q]); for t in ["<CALL:5>K0ABC", "<QTH:4>TOWN", "<NAME:3>BOB", "<MODE:2>CW", "<BAND:3>40M", "<FREQ:8>7.030600", "<RST_SENT:3>599", "<STATION_CALLSIGN:5>N0XYZ"] { check("ADIF \(t)", a.contains(t)) }
        let back = Adif.records(Data(a.utf8)).compactMap { Adif.qso($0, myCall: "", myGrid: "") }; check("ADIF reads back", back.count == 1 && back[0].call == "K0ABC" && back[0].qth == "TOWN")
        check("practice is never logged", { let n = e.qsos.count; c.saveLog(); return e.qsos.count == n }()); c.newContact(); c.draft = ""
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
