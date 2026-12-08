import AppKit
import Foundation

// Native receive-only supervisor; actual audio/CAT remains the Python driver's responsibility.
final class Controller: NSObject, NSApplicationDelegate {
    private var window: NSWindow!
    private let location = NSTextField(labelWithString: "No repository selected")
    private let state = NSTextField(labelWithString: "Stopped")
    private let logView = NSTextView()
    private let choose = NSButton(title: "Choose repository…", target: nil, action: nil)
    private let start = NSButton(title: "Start receiving", target: nil, action: nil)
    private let stop = NSButton(title: "Stop", target: nil, action: nil)
    private var repo: URL?
    private var child: Process?
    private var pipe: Pipe?
    private var stopping = false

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
        for view in [title, detail, location, buttons, state, settings, scroll] {
            root.addArrangedSubview(view)
        }
        scroll.translatesAutoresizingMaskIntoConstraints = false
        settings.translatesAutoresizingMaskIntoConstraints = false
        location.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            scroll.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40),
            scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 200),
            settings.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40),
            location.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -40)
        ])
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 720, height: 540),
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
        refresh()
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
                          "--receive-only", "--cat-tcp", "4542", "-v"]
        proc.currentDirectoryURL = repo
        var environment = ProcessInfo.processInfo.environment
        environment["PYTHONUNBUFFERED"] = "1"
        proc.environment = environment
        proc.standardOutput = output
        proc.standardError = output
        output.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            let text = String(decoding: data, as: UTF8.self)
            DispatchQueue.main.async { [weak self] in self?.append(text) }
        }
        proc.terminationHandler = { [weak self] finished in
            let code = finished.terminationStatus
            DispatchQueue.main.async { [weak self] in
                guard let self = self, self.child === finished else { return }
                self.pipe?.fileHandleForReading.readabilityHandler = nil
                self.child = nil
                self.pipe = nil
                self.stopping = false
                self.state.stringValue = "Driver exited (status \(code))"
                self.refresh()
            }
        }
        do {
            try proc.run()
            child = proc
            pipe = output
            state.stringValue = "Driver process running — confirm radio RX in log"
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
