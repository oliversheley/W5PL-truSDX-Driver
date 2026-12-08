import AppKit
import Foundation

final class Controller: NSObject, NSApplicationDelegate {
    private var window: NSWindow!
    private var item: NSStatusItem?
    private let mode = NSButton(checkboxWithTitle: "Simulated radio (no hardware)", target: nil, action: nil)
    private let port = NSTextField(string: "")
    private let dial = NSTextField(string: "7038600")
    private let rate = NSTextField(string: "7812")
    private let strict = NSButton(checkboxWithTitle: "Strict US framing", target: nil, action: nil)
    private let status = NSTextField(wrappingLabelWithString: "Engine stopped")
    private let metrics = NSTextField(wrappingLabelWithString: "No live data")
    private let start = NSButton(title: "Start RX engine", target: nil, action: nil)
    private let stop = NSButton(title: "Stop", target: nil, action: nil)
    private let log = NSTextView()
    private var process: Process?
    private var pipe: Pipe?
    private var pending = Data()
    private var lastUpdate: TimeInterval?
    private var timer: Timer?
    private var stopping = false
    // While the engine runs: no idle system sleep (an overnight WSPR session must not stop when the Mac idles) and
    // no App Nap/timer coalescing that would delay the engine's 20 ms TCI frame timing.
    private var activity: NSObjectProtocol?

    private func beginReceiveActivity() {
        guard activity == nil else { return }
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .latencyCritical, .idleSystemSleepDisabled],
            reason: "Receiving with the (tr)uSDX engine")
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
        let title = NSTextField(labelWithString: "truSDX Rust Receiver")
        title.font = .systemFont(ofSize: 24, weight: .semibold)
        let warning = NSTextField(wrappingLabelWithString: "Experimental receive-only TCI lab. No Python, PortAudio or BlackHole. Hardware and WSJT-X interoperability not qualified. Disable radio and app TX; use a safe bench setup.")
        warning.maximumNumberOfLines = 0
        warning.textColor = .secondaryLabelColor
        mode.state = .on
        strict.state = .on
        mode.target = self; mode.action = #selector(refresh)
        port.placeholderString = "/dev/cu.usbserial…"
        dial.placeholderString = "Manually selected dial Hz"
        rate.placeholderString = "RX sample rate"
        for field in [port,dial,rate] { field.font = .monospacedSystemFont(ofSize: 13, weight: .regular) }
        let fields = NSGridView(views: [
            [NSTextField(labelWithString:"Serial device"),port],
            [NSTextField(labelWithString:"Dial metadata (Hz)"),dial],
            [NSTextField(labelWithString:"RX rate (Hz)"),rate]
        ])
        fields.columnSpacing = 12; fields.rowSpacing = 8
        port.widthAnchor.constraint(greaterThanOrEqualToConstant: 300).isActive = true
        start.target = self; start.action = #selector(startEngine)
        stop.target = self; stop.action = #selector(stopEngine)
        start.bezelStyle = .rounded; stop.bezelStyle = .rounded
        metrics.font = .monospacedDigitSystemFont(ofSize: 13, weight: .medium)
        let buttons = NSStackView(views: [start, stop]); buttons.spacing = 10
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        log.isEditable = false; log.isRichText = false
        log.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
        log.isVerticallyResizable = true; log.isHorizontallyResizable = false
        log.autoresizingMask = [.width]
        log.textContainer?.widthTracksTextView = true
        scroll.documentView = log
        for v in [title,warning,mode,fields,strict,buttons,status,metrics,scroll] { root.addArrangedSubview(v) }
        for v in [warning,status,metrics,scroll] {
            v.translatesAutoresizingMaskIntoConstraints = false
            v.widthAnchor.constraint(equalTo: root.widthAnchor, constant:-40).isActive = true
        }
        scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 200).isActive = true
        window = NSWindow(contentRect: NSRect(x:0,y:0,width:760,height:650),
                          styleMask:[.titled,.closable,.miniaturizable,.resizable], backing:.buffered,defer:false)
        window.title = "truSDX Rust Receiver — Development"
        window.minSize = NSSize(width:600,height:580)
        window.contentView = root; window.center(); window.makeKeyAndOrderFront(nil)
        let menu = NSMenu()
        let show = NSMenuItem(title:"Show Receiver",action:#selector(showWindow),keyEquivalent:""); show.target=self
        let halt = NSMenuItem(title:"Stop engine",action:#selector(stopEngine),keyEquivalent:""); halt.target=self
        menu.addItem(show); menu.addItem(halt)
        item = NSStatusBar.system.statusItem(withLength:NSStatusItem.variableLength)
        item?.button?.title = "truSDX · Off"; item?.menu = menu
        timer = Timer.scheduledTimer(withTimeInterval:1,repeats:true) { [weak self] _ in
            guard let self=self, self.process != nil, !self.stopping else {return}
            if self.lastUpdate.map({ProcessInfo.processInfo.systemUptime-$0>4}) ?? true {
                self.metrics.stringValue = "Awaiting live engine status"
                self.item?.button?.title = "truSDX · ?"
            }
        }
        NSApp.activate(ignoringOtherApps:true); refresh()
    }
    @objc private func showWindow() { window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps:true) }
    @objc private func refresh() {
        let idle = process == nil
        start.isEnabled=idle; stop.isEnabled = !idle && !stopping
        mode.isEnabled=idle; port.isEnabled=idle && mode.state != .on
        dial.isEnabled=idle; rate.isEnabled=idle; strict.isEnabled=idle
    }
    private func append(_ line:String) {
        log.string = String((log.string+line).suffix(120_000))
        log.scrollRangeToVisible(NSRange(location:log.string.utf16.count,length:0))
    }
    private func consume(_ data:Data) {
        pending.append(data)
        while let end=pending.firstIndex(of:10) {
            let line=String(decoding:pending.prefix(upTo:end),as:UTF8.self)
            pending.removeSubrange(...end)
            if line.hasPrefix("RX connected=") {
                lastUpdate=ProcessInfo.processInfo.systemUptime
                metrics.stringValue=line
                let live=line.contains("fresh=true")
                item?.button?.title=live ? "truSDX · RX" : "truSDX · ?"
            } else { append(line+"\n") }
        }
        if pending.count>65536 { append(String(decoding:pending,as:UTF8.self)); pending.removeAll() }
    }
    @objc private func startEngine() {
        guard process == nil else {return}
        guard let hz=UInt64(dial.stringValue), (100000...60000000).contains(hz),
              let sampleRate=UInt32(rate.stringValue),(7000...9000).contains(sampleRate) else {
            status.stringValue="Invalid frequency or sample rate"; return
        }
        let simulate=mode.state == .on
        if !simulate && port.stringValue.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty {
            status.stringValue="Enter the verified physical serial device path"; return
        }
        let executable=Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/trusdx-engine")
        guard FileManager.default.isExecutableFile(atPath:executable.path) else { status.stringValue="Bundled Rust engine missing"; return }
        let p=Process(); let output=Pipe()
        p.executableURL=executable
        var args=["--dial-hz",String(hz),"--rx-rate",String(sampleRate)]
        if simulate {args.append("--simulate")} else {args += ["--port",port.stringValue]}
        if strict.state != .on {args.append("--legacy")}
        p.arguments=args
        p.standardOutput=output; p.standardError=output
        pending.removeAll(); lastUpdate=nil
        output.fileHandleForReading.readabilityHandler = { [weak self,weak p] handle in
            let data=handle.availableData
            if data.isEmpty {handle.readabilityHandler=nil;return}
            DispatchQueue.main.async { [weak self,weak p] in
                guard let self=self, let p=p, self.process === p else{return}
                self.consume(data)
            }
        }
        p.terminationHandler = { [weak self] finished in
            DispatchQueue.main.async {
                guard let self=self,self.process === finished else{return}
                self.pipe?.fileHandleForReading.readabilityHandler=nil
                self.process=nil;self.pipe=nil;self.stopping=false
                self.endReceiveActivity()
                self.status.stringValue="Engine exited (\(finished.terminationStatus))"
                self.metrics.stringValue="No live data";self.item?.button?.title="truSDX · Off"
                self.refresh()
            }
        }
        do {
            try p.run(); process=p;pipe=output
            beginReceiveActivity()
            status.stringValue=simulate ? "Simulation — TCI localhost:50001" : "Physical receive experiment — TCI localhost:50001"
            item?.button?.title="truSDX · Starting"
            append("\n--- Starting engine ---\n")
        } catch {
            output.fileHandleForReading.readabilityHandler=nil
            status.stringValue="Launch failed: \(error.localizedDescription)"
        }
        refresh()
    }
    @objc private func stopEngine() {
        guard let p=process,!stopping else{return}
        stopping=true;status.stringValue="Stopping engine — verify physical radio state"
        if p.isRunning {p.interrupt()}
        refresh()
    }
    func applicationShouldTerminate(_ sender:NSApplication)->NSApplication.TerminateReply {
        guard process != nil else{return .terminateNow}
        stopEngine()
        let alert=NSAlert()
        alert.messageText="Engine is stopping"
        alert.informativeText="Quit again once the engine has exited. Check the physical radio if it is unresponsive."
        alert.runModal()
        return .terminateCancel
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender:NSApplication)->Bool { true }
    func applicationShouldHandleReopen(_ sender:NSApplication,hasVisibleWindows flag:Bool)->Bool {
        if !flag {showWindow()};return true
    }
}
let app=NSApplication.shared
let controller=Controller()
app.delegate=controller
app.run()
