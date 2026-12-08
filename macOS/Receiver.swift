import AppKit
import Foundation

// Native receive-only supervisor; actual audio/CAT remains the Python driver's responsibility.
final class Controller: NSObject, NSApplicationDelegate {
    private var window: NSWindow!
    private let location = NSTextField(labelWithString: "No repository selected")
    private let state = NSTextField(labelWithString: "Stopped")
    private let logView = NSTextView()
    private let metrics = NSTextField(wrappingLabelWithString: "Waiting for diagnostics")
    private var pending = Data()
    private var lastStatus: Date?
    private var statusTimer: Timer?
    private var menuItem: NSStatusItem?
    private let choose = NSButton(title: "Choose repository…", target: nil, action: nil)
    private let start = NSButton(title: "Start receiving", target: nil, action: nil)
    private let stop = NSButton(title: "Stop", target: nil, action: nil)
    private var repo: URL?
    private var child: Process?
    private var pipe: Pipe?
    private var stopping = false
    // While the driver runs: no idle system sleep (an overnight WSPR session must not stop when the Mac idles) and
    // no App Nap/timer coalescing that would delay the driver's 1-20 ms audio and CAT timing.
    private var activity: NSObjectProtocol?

    private func beginReceiveActivity() {
        guard activity == nil else { return }
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .latencyCritical, .idleSystemSleepDisabled],
            reason: "Receiving with the (tr)uSDX driver")
    }

    private func endReceiveActivity() {
        if let a = activity { ProcessInfo.processInfo.endActivity(a); activity = nil }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        let root = NSStackView()
        root.orientation = .vertical
        root.alignment = .leading
        root.spacing = 12
        root.edgeInsets = NSEdgeInsets(top: 20, left: 20, bottom: 20, right: 20)
        let title = NSTextField(labelWithString: "truSDX Receiver")
        title.font = .systemFont(ofSize: 24, weight: .semibold)
        let detail = NSTextField(wrappingLabelWithString: "Receive-only development controller · BlackHole 2ch + Python driver")
        detail.textColor = .secondaryLabelColor
        let settings = NSTextField(wrappingLabelWithString: "WSJT-X: DL2MAN (tr)uSDX, TCP 127.0.0.1:4542, USB, CAT, BlackHole 2ch. Disable all transmit functions in WSJT-X. The software guard is not a hardware interlock.")
        settings.maximumNumberOfLines = 0
        location.lineBreakMode = .byTruncatingMiddle
        metrics.font = .monospacedDigitSystemFont(ofSize: 13, weight: .medium)
        metrics.maximumNumberOfLines = 0
        let statusMenu = NSMenu()
        let showItem = NSMenuItem(title: "Show Receiver", action: #selector(showWindow), keyEquivalent: "")
        showItem.target = self
        statusMenu.addItem(showItem)
        let stopItem = NSMenuItem(title: "Stop receiving", action: #selector(stopDriver), keyEquivalent: "")
        stopItem.target = self
        statusMenu.addItem(stopItem)
        menuItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        menuItem?.button?.title = "truSDX · Off"
        menuItem?.menu = statusMenu
        choose.target = self; choose.action = #selector(chooseRepo)
        start.target = self; start.action = #selector(startDriver)
        stop.target = self; stop.action = #selector(stopDriver)
        start.bezelStyle = .rounded; stop.bezelStyle = .rounded
        let buttons = NSStackView(views: [choose, start, stop])
        buttons.spacing = 8
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        logView.isEditable = false
        logView.isRichText = false
        logView.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
        logView.isVerticallyResizable = true
        logView.isHorizontallyResizable = false
        logView.autoresizingMask = [.width]
        logView.textContainer?.widthTracksTextView = true
        scroll.documentView = logView
        for view in [title, detail, location, buttons, state, metrics, settings, scroll] {
            root.addArrangedSubview(view)
        }
        scroll.translatesAutoresizingMaskIntoConstraints = false
        settings.translatesAutoresizingMaskIntoConstraints = false
        location.translatesAutoresizingMaskIntoConstraints = false
        metrics.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            scroll.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40),
            scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 200),
            settings.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40),
            location.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40),
            metrics.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40)
        ])
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 610),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable],
                          backing: .buffered, defer: false)
        window.title = "truSDX Receiver — Development"
        window.minSize = NSSize(width: 600, height: 480)
        window.contentView = root
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        let candidate = Bundle.main.bundleURL.deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        if let saved = UserDefaults.standard.string(forKey: "repo"),
           validRepo(URL(fileURLWithPath: saved)) {
            setRepo(URL(fileURLWithPath: saved))
        } else if validRepo(candidate) {
            setRepo(candidate)
        }
        statusTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            guard let self = self, self.child != nil, !self.stopping else { return }
            if self.lastStatus.map({ Date().timeIntervalSince($0) > 4 }) ?? true {
                self.metrics.stringValue = "No recent radio status — reconnecting or waiting"
                self.menuItem?.button?.title = "truSDX · ?"
            }
        }
        refresh()
    }

    @objc private func showWindow() {
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func consume(_ data: Data) {
        pending.append(data)
        while let end = pending.firstIndex(of: 10) {
            let line = String(decoding: pending.prefix(upTo: end), as: UTF8.self)
            pending.removeSubrange(...end)
            if line.hasPrefix("TRUSDX_STATUS "),
               let json = String(line.dropFirst("TRUSDX_STATUS ".count)).data(using: .utf8),
               let obj = (try? JSONSerialization.jsonObject(with: json)) as? [String: Any],
               let radioState = obj["state"] as? String {
                lastStatus = Date()
                let freq = (obj["frequency_hz_cached"] as? NSNumber).map {
                    String(format: "%.6f MHz (cached)", $0.doubleValue / 1e6)
                } ?? "frequency unavailable"
                let q = (obj["rx_queue_chunks"] as? NSNumber)?.stringValue ?? "?"
                let u = (obj["rx_underruns"] as? NSNumber)?.stringValue ?? "?"
                let generation = (obj["connection_generation"] as? NSNumber)?.stringValue ?? "?"
                metrics.stringValue = "\(radioState) · \(freq)\nRX queue \(q) · underruns \(u) · connection \(generation)\nSWR / RF power / voltage / firmware: not available"
                menuItem?.button?.title = radioState == "RX_STREAMING" ? "truSDX · RX" : "truSDX · ?"
            } else {
                append(line + "\n")
            }
        }
        if pending.count > 65536 {
            append(String(decoding: pending, as: UTF8.self))
            pending.removeAll()
        }
    }

    private func validRepo(_ url: URL) -> Bool {
        FileManager.default.fileExists(atPath: url.appendingPathComponent("trusdx-txrx.py").path)
            && FileManager.default.fileExists(atPath: url.appendingPathComponent("macOS/trusdx.sh").path)
    }

    private func setRepo(_ url: URL) {
        repo = url
        location.stringValue = url.path
        UserDefaults.standard.set(url.path, forKey: "repo")
        refresh()
    }

    @objc private func chooseRepo() {
        guard child == nil else { return }
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url {
            guard validRepo(url) else {
                append("Not a driver repository. Select the folder containing trusdx-txrx.py.\n")
                return
            }
            setRepo(url)
        }
    }

    private func refresh() {
        choose.isEnabled = child == nil
        start.isEnabled = child == nil && repo != nil
        stop.isEnabled = child != nil && !stopping
    }

    private func append(_ text: String) {
        // Keep the display bounded even during a lengthy verbose receive session.
        let combined = logView.string + text
        logView.string = String(combined.suffix(120_000))
        logView.scrollRangeToVisible(NSRange(location: logView.string.utf16.count, length: 0))
    }

    @objc private func startDriver() {
        guard child == nil, let repo = repo, validRepo(repo) else { return }
        let proc = Process()
        let output = Pipe()
        proc.executableURL = URL(fileURLWithPath: "/bin/zsh")
        proc.arguments = [repo.appendingPathComponent("macOS/trusdx.sh").path,
                          "--receive-only", "--cat-tcp", "4542", "--json-status", "-v"]
        proc.currentDirectoryURL = repo
        var environment = ProcessInfo.processInfo.environment
        environment["PYTHONUNBUFFERED"] = "1"
        proc.environment = environment
        proc.standardOutput = output
        proc.standardError = output
        output.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            DispatchQueue.main.async { [weak self] in self?.consume(data) }
        }
        proc.terminationHandler = { [weak self] finished in
            let code = finished.terminationStatus
            DispatchQueue.main.async { [weak self] in
                guard let self = self, self.child === finished else { return }
                self.pipe?.fileHandleForReading.readabilityHandler = nil
                self.child = nil
                self.pipe = nil
                self.endReceiveActivity()
                self.stopping = false
                self.state.stringValue = "Driver exited (status \(code))"
                self.metrics.stringValue = "Driver stopped — no live metrics"
                self.menuItem?.button?.title = "truSDX · Off"
                self.pending.removeAll()
                self.lastStatus = nil
                self.refresh()
            }
        }
        do {
            try proc.run()
            child = proc
            pipe = output
            beginReceiveActivity()
            state.stringValue = "Driver process running — confirm radio RX in log"
            pending.removeAll()
            lastStatus = nil
            menuItem?.button?.title = "truSDX · Starting"
            append("\n--- Starting receive-only driver ---\n")
        } catch {
            output.fileHandleForReading.readabilityHandler = nil
            append("Launch failed: \(error.localizedDescription)\n")
            state.stringValue = "Launch failed"
        }
        refresh()
    }

    @objc private func stopDriver() {
        guard let proc = child, !stopping else { return }
        stopping = true
        state.stringValue = "Stopping — verify radio is receiving"
        if proc.isRunning { proc.interrupt() }
        refresh()
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard child != nil else { return .terminateNow }
        stopDriver()
        let alert = NSAlert()
        alert.messageText = "Driver is stopping"
        alert.informativeText = "Wait for the driver to exit before quitting. If it is stuck, check the physical radio and turn it off if necessary. The app will not forcibly kill the driver."
        alert.runModal()
        return .terminateCancel
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        return true
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { window?.makeKeyAndOrderFront(nil) }
        return true
    }
}

let app = NSApplication.shared
let controller = Controller()
app.delegate = controller
app.run()
