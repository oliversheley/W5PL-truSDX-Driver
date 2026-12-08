import SwiftUI
import AppKit
import UniformTypeIdentifiers

// MARK: - Engine status (TRUSDX_STATUS {json}, once a second with --app)

struct EngineStatus: Decodable, Equatable {
    var uptimeS: Double
    var simulated: Bool
    var tciPort: Int
    var startDialHz: UInt64
    var connected: Bool
    var fresh: Bool
    var streaming: Bool
    var radioDialHz: UInt64?
    var observedHz: Double?
    var inputSamples: UInt64
    var idleSamples: UInt64
    var malformed: UInt64
    var queue: UInt64
    var dropped: UInt64
    var missing: UInt64
    var prefillSilence: UInt64
    var resampleClips: UInt64
    var rateTrimPpm: Int
    var txPolicy: String
    var maxTxS: Int
    var txState: String
    var txKeyed: Bool
    var txFault: String?
    var txRefused: String?
    var txCount: UInt64
    var txUnderrunBytes: UInt64
    var txDroppedBytes: UInt64
    var client: Bool
}

enum Page: String, CaseIterable, Identifiable {
    case overview = "Overview", receiver = "Receiver", transmit = "Transmit", tci = "TCI",
         capture = "Capture & Replay", diagnostics = "Diagnostics", logs = "Logs"
    var id: Page { self }
    var icon: String {
        switch self {
        case .overview: return "gauge.with.dots.needle.33percent"
        case .receiver: return "antenna.radiowaves.left.and.right"
        case .transmit: return "dot.radiowaves.up.forward"
        case .tci: return "point.3.connected.trianglepath.dotted"
        case .capture: return "record.circle"
        case .diagnostics: return "stethoscope"
        case .logs: return "list.bullet.rectangle"
        }
    }
}

enum Phase { case stopped, starting, running, stopping }
enum TxMode: String { case segments, anyFrequency }

struct LogLine: Identifiable {
    enum Kind { case info, warning, error, app }
    let id: Int
    let text: String
    let kind: Kind
}

// MARK: - Engine controller (owns the bundled trusdx-engine process)

final class Engine: ObservableObject {
    static let shared = Engine()

    // Persisted settings
    @Published var simulate: Bool { didSet { save() } }
    @Published var port: String { didSet { save() } }
    @Published var dialHz: Int { didSet { save() } }
    @Published var rxRate: Int { didSet { save() } }
    @Published var strict: Bool { didSet { save() } }
    @Published var listenPort: Int { didSet { save() } }
    @Published var txEnabled: Bool { didSet { save() } }
    @Published var txMode: TxMode { didSet { save() } }
    @Published var maxTx: Int { didSet { save() } }

    // Session state
    @Published var page: Page = .receiver
    @Published var phase: Phase = .stopped
    @Published var status: EngineStatus?
    @Published var stale = false
    @Published var exitNote = "Engine stopped"
    @Published var log: [LogLine] = []
    @Published var ports: [String] = []
    @Published var captureURL: URL?
    @Published var captureEnabled = false
    @Published var waterfall: CGImage?
    @Published var spectrum: [UInt8] = []
    @Published var replayRunning = false
    var rawStatus = ""

    private var process: Process?
    private var pending = Data()
    private var lastStatus: TimeInterval?
    private var activity: NSObjectProtocol?
    private var rows: [[UInt8]] = []
    private var lineID = 0
    private var exitWaiters: [() -> Void] = []
    private var timer: Timer?
    var snapshot = false
    private let defaults = UserDefaults.standard
    static let bins = 512
    static let rowsShown = 240
    static let spanHz = 3906.25

    private init() {
        let d = UserDefaults.standard
        simulate = d.object(forKey: "simulate") as? Bool ?? true
        port = d.string(forKey: "port") ?? ""
        dialHz = d.object(forKey: "dialHz") as? Int ?? 7_038_600
        rxRate = d.object(forKey: "rxRate") as? Int ?? 7812
        strict = d.object(forKey: "strict") as? Bool ?? true
        listenPort = d.object(forKey: "listenPort") as? Int ?? 50001
        txEnabled = d.object(forKey: "txEnabled") as? Bool ?? false
        txMode = TxMode(rawValue: d.string(forKey: "txMode") ?? "") ?? .segments
        maxTx = d.object(forKey: "maxTx") as? Int ?? 150
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.tick() }
    }

    private func save() {
        guard !snapshot else { return }
        defaults.set(simulate, forKey: "simulate"); defaults.set(port, forKey: "port")
        defaults.set(dialHz, forKey: "dialHz"); defaults.set(rxRate, forKey: "rxRate")
        defaults.set(strict, forKey: "strict"); defaults.set(listenPort, forKey: "listenPort")
        defaults.set(txEnabled, forKey: "txEnabled"); defaults.set(txMode.rawValue, forKey: "txMode")
        defaults.set(maxTx, forKey: "maxTx")
    }

    var running: Bool { process != nil }
    var endpoint: String { "ws://127.0.0.1:\(status?.tciPort ?? listenPort)" }
    var displayDialHz: Int { Int(status?.radioDialHz ?? UInt64(max(dialHz, 0))) }
    var txState: String { status?.txState ?? "Disconnected" }
    var lockedOut: Bool { txState == "LockedOut" || status?.txFault != nil }
    var transmitting: Bool { status?.txKeyed == true || txState == "Transmitting" || txState == "TxUncertain" }
    var receiving: Bool { phase == .running && status?.fresh == true && !stale }
    /// The transmit policy of the running engine, or the one the settings would start.
    var policy: String {
        if let s = status, phase == .running { return s.txPolicy }
        return !txEnabled ? "receive_only" : (txMode == .anyFrequency ? "any_frequency" : "extra")
    }

    var menuTitle: String {
        switch phase {
        case .stopped: return "truSDX · Off"
        case .starting: return "truSDX · …"
        case .stopping: return "truSDX · Stopping"
        case .running:
            if transmitting { return "truSDX · TX" }
            if lockedOut { return "truSDX · LOCK" }
            return receiving ? "truSDX · RX" : "truSDX · ?"
        }
    }

    var validationError: String? {
        if !(100_000...60_000_000).contains(dialHz) { return "Dial frequency must be 100 kHz to 60 MHz" }
        if !(7000...9000).contains(rxRate) { return "RX sample rate must be 7000 to 9000 Hz" }
        if !(1...65535).contains(listenPort) { return "TCI port must be 1 to 65535" }
        if !simulate && port.isEmpty { return "Choose the radio's serial device" }
        if txEnabled && !(1...300).contains(maxTx) { return "Maximum transmission must be 1 to 300 s" }
        if captureEnabled && simulate { return "Capture records a physical radio; switch to Physical" }
        if captureEnabled && captureURL == nil { return "Choose where to save the capture" }
        return nil
    }

    var engineURL: URL { Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/trusdx-engine") }

    func arguments() -> [String] {
        var a = ["--app", "--listen", String(listenPort), "--dial-hz", String(dialHz), "--rx-rate", String(rxRate)]
        if simulate { a.append("--simulate") } else { a += ["--port", port] }
        if !strict { a.append("--legacy") }
        if captureEnabled, !simulate, let url = captureURL { a += ["--capture", url.path] }
        if txEnabled {
            a.append("--tx")
            a += txMode == .anyFrequency ? ["--allow-any-frequency"] : ["--license", "extra"]
            a += ["--max-tx-seconds", String(maxTx)]
        }
        return a
    }

    // MARK: process lifecycle

    func start() {
        guard process == nil else { return }
        if let problem = validationError { exitNote = problem; note(problem, .warning); return }
        guard FileManager.default.isExecutableFile(atPath: engineURL.path) else {
            exitNote = "Bundled engine missing"; note("Bundled engine missing at \(engineURL.path)", .error); return
        }
        let p = Process(); let out = Pipe()
        p.executableURL = engineURL
        p.arguments = arguments()
        p.standardOutput = out; p.standardError = out
        pending.removeAll(); lastStatus = nil; status = nil; stale = false; rawStatus = ""
        rows.removeAll(); waterfall = nil; spectrum = []
        out.fileHandleForReading.readabilityHandler = { [weak self, weak p] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            DispatchQueue.main.async { guard let self = self, let p = p, self.process === p else { return }; self.consume(data) }
        }
        p.terminationHandler = { [weak self] finished in
            DispatchQueue.main.async {
                guard let self = self, self.process === finished else { return }
                if !self.pending.isEmpty { self.consume(Data([10])) }
                self.process = nil; self.phase = .stopped; self.status = nil; self.stale = false
                self.endActivity()
                self.exitNote = "Engine exited (\(finished.terminationStatus))"
                self.note("--- Engine exited (\(finished.terminationStatus)) ---", .app)
                if self.captureEnabled { self.captureURL = nil; self.captureEnabled = false }   // a capture file is never reused
                let waiters = self.exitWaiters; self.exitWaiters = []
                waiters.forEach { $0() }
            }
        }
        do {
            note("--- Starting engine: trusdx-engine \(p.arguments!.joined(separator: " ")) ---", .app)
            try p.run()
            process = p; phase = .starting; exitNote = "Starting"
            beginActivity()
        } catch {
            out.fileHandleForReading.readabilityHandler = nil
            exitNote = "Launch failed: \(error.localizedDescription)"; note(exitNote, .error)
        }
    }

    func stop(then done: (() -> Void)? = nil) {
        guard let p = process else { done?(); return }
        if let done = done { exitWaiters.append(done) }
        guard phase != .stopping else { return }
        phase = .stopping; exitNote = "Stopping: the engine returns the radio to receive and stops its stream"
        if p.isRunning { p.interrupt() }
    }

    func restart() { stop { [weak self] in self?.start() } }

    // While the engine runs: no idle system sleep (an overnight WSPR session must not stop when the Mac idles)
    // and no App Nap / timer coalescing that would delay the engine's 20 ms TCI frames.
    private func beginActivity() {
        guard activity == nil else { return }
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .latencyCritical, .idleSystemSleepDisabled], reason: "Running the (tr)uSDX engine")
    }
    private func endActivity() { if let a = activity { ProcessInfo.processInfo.endActivity(a); activity = nil } }

    private func tick() {
        guard phase == .running || phase == .starting else { stale = false; return }
        stale = lastStatus.map { ProcessInfo.processInfo.systemUptime - $0 > 4 } ?? false
    }

    // MARK: engine output

    private func consume(_ data: Data) {
        pending.append(data)
        while let end = pending.firstIndex(of: 10) {
            let line = String(decoding: pending[pending.startIndex..<end], as: UTF8.self)
            pending.removeSubrange(pending.startIndex...end)
            handle(line)
        }
        if pending.count > 65536 { note(String(decoding: pending, as: UTF8.self), .info); pending.removeAll() }
    }

    private func handle(_ line: String) {
        if line.hasPrefix("TRUSDX_SPECTRUM ") {
            if let bins = Engine.decodeHex(line.dropFirst(16)), bins.count == Engine.bins { addSpectrum(bins) }
        } else if line.hasPrefix("TRUSDX_STATUS ") {
            let json = String(line.dropFirst(14))
            let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
            if let s = try? decoder.decode(EngineStatus.self, from: Data(json.utf8)) {
                status = s; rawStatus = json; lastStatus = ProcessInfo.processInfo.systemUptime; stale = false
                if phase == .starting { phase = .running; exitNote = s.simulated ? "Running · simulated radio" : "Running · physical radio" }
            } else { note(line, .warning) }
        } else {
            let lower = line.lowercased()
            let kind: LogLine.Kind = lower.contains("warning") || lower.contains("failed") || lower.contains("error") ? .error
                : (lower.contains("refused") || lower.contains("notice") ? .warning : .info)
            note(line, kind)
        }
    }

    func note(_ text: String, _ kind: LogLine.Kind) {
        lineID += 1
        log.append(LogLine(id: lineID, text: text, kind: kind))
        if log.count > 3000 { log.removeFirst(log.count - 3000) }
    }

    static func decodeHex(_ s: Substring) -> [UInt8]? {
        let u = Array(s.utf8)
        guard u.count % 2 == 0 else { return nil }
        func v(_ c: UInt8) -> UInt8? {
            switch c { case 48...57: return c - 48; case 97...102: return c - 87; case 65...70: return c - 55; default: return nil }
        }
        var out = [UInt8](); out.reserveCapacity(u.count / 2)
        var i = 0
        while i < u.count { guard let h = v(u[i]), let l = v(u[i + 1]) else { return nil }; out.append(h << 4 | l); i += 2 }
        return out
    }

    // MARK: waterfall

    private static let palette: [(UInt8, UInt8, UInt8)] = (0..<256).map { i in
        // black -> navy -> blue -> cyan -> yellow -> red -> white
        let stops: [(Double, Double, Double)] = [(0, 0, 0.02), (0.02, 0.05, 0.35), (0.05, 0.35, 0.95), (0.1, 0.85, 0.95),
                                                 (0.95, 0.9, 0.2), (1.0, 0.35, 0.1), (1, 1, 1)]
        let t = Double(i) / 255 * Double(stops.count - 1)
        let k = min(Int(t), stops.count - 2); let f = t - Double(k)
        let a = stops[k], b = stops[k + 1]
        func c(_ x: Double, _ y: Double) -> UInt8 { UInt8(max(0, min(255, (x + (y - x) * f) * 255))) }
        return (c(a.0, b.0), c(a.1, b.1), c(a.2, b.2))
    }

    private func addSpectrum(_ bins: [UInt8]) {
        spectrum = bins
        rows.insert(bins, at: 0)
        if rows.count > Engine.rowsShown { rows.removeLast(rows.count - Engine.rowsShown) }
        // Auto level: noise floor (median of the newest line) sits just above black; 60 dB of range.
        let floor = Int(bins.sorted()[bins.count / 2]) - 8
        let range = 120.0
        let w = Engine.bins, h = Engine.rowsShown
        var px = [UInt8](repeating: 0, count: w * h * 4)
        for (y, row) in rows.enumerated() {
            for x in 0..<w {
                let t = max(0, min(1, Double(Int(row[x]) - floor) / range))
                let (r, g, b) = Engine.palette[Int(t * 255)]
                let o = (y * w + x) * 4
                px[o] = r; px[o + 1] = g; px[o + 2] = b; px[o + 3] = 255
            }
        }
        for y in rows.count..<h { for x in 0..<w { px[(y * w + x) * 4 + 3] = 255 } }
        guard let provider = CGDataProvider(data: Data(px) as CFData) else { return }
        waterfall = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }

    // MARK: serial devices and replay

    func refreshPorts() {
        let url = engineURL
        DispatchQueue.global(qos: .userInitiated).async {
            let p = Process(); let out = Pipe()
            p.executableURL = url; p.arguments = ["--list"]; p.standardOutput = out; p.standardError = Pipe()
            var found: [String] = []
            if (try? p.run()) != nil {
                let data = out.fileHandleForReading.readDataToEndOfFile(); p.waitUntilExit()
                found = String(decoding: data, as: UTF8.self).split(separator: "\n")
                    .compactMap { $0.split(separator: " ").first.map(String.init) }
                    .filter { $0.hasPrefix("/dev/cu.") }
            }
            DispatchQueue.main.async { [weak self] in self?.ports = found }
        }
    }

    func replay(capture: URL, wav: URL) {
        guard !replayRunning else { return }
        let p = Process(); let out = Pipe()
        p.executableURL = engineURL
        p.arguments = ["--replay", capture.path, wav.path, String(rxRate)] + (strict ? [] : ["--legacy"])
        p.standardOutput = out; p.standardError = out
        replayRunning = true
        note("--- Replay: \(capture.lastPathComponent) → \(wav.lastPathComponent) ---", .app)
        p.terminationHandler = { [weak self] finished in
            let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            DispatchQueue.main.async {
                guard let self = self else { return }
                for l in text.split(separator: "\n") { self.note(String(l), .info) }
                self.note(finished.terminationStatus == 0 ? "Replay finished: \(wav.path)" : "Replay failed (\(finished.terminationStatus))",
                          finished.terminationStatus == 0 ? .app : .error)
                self.replayRunning = false
            }
        }
        do { try p.run() } catch { replayRunning = false; note("Replay failed: \(error.localizedDescription)", .error) }
    }
}

// MARK: - Shared pieces

extension Color {
    static let ok = Color.green, caution = Color.orange, danger = Color.red, idle = Color.secondary
}

struct Badge: View {
    let title: String, value: String, color: Color
    var body: some View {
        HStack(spacing: 8) {
            Circle().fill(color).frame(width: 9, height: 9)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.caption).foregroundStyle(.secondary)
                Text(value).font(.callout.weight(.medium)).lineLimit(1)
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 8).fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.primary.opacity(0.08)))
    }
}

struct Card<Content: View>: View {
    let title: String
    @ViewBuilder var content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.headline)
            content
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.primary.opacity(0.08)))
    }
}

struct Banner: View {
    @ObservedObject var engine: Engine
    var body: some View {
        let (icon, text, color) = content
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon).font(.title3).foregroundStyle(color)
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10).fill(color.opacity(0.13)))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(color.opacity(0.45)))
    }
    var content: (String, String, Color) {
        if engine.phase == .running {
            if engine.txState == "TxUncertain" {
                return ("exclamationmark.octagon.fill", "Transmit state uncertain. Check the radio now and switch it off if it is still transmitting.", .danger)
            }
            if engine.transmitting { return ("dot.radiowaves.up.forward", "TRANSMITTING at \(engine.displayDialHz) Hz.", .danger) }
            if engine.lockedOut {
                return ("lock.fill", "Transmit locked out after a safety trip (\(engine.status?.txFault ?? "fault")). Restart the engine to clear it, and check the radio is receiving.", .danger)
            }
            if engine.stale { return ("questionmark.circle.fill", "No status from the engine for over 4 seconds. Check the radio.", .caution) }
        }
        switch engine.policy {
        case "any_frequency":
            return ("exclamationmark.triangle.fill", "Transmit is enabled on ANY frequency: no band or segment checks. You, as control operator, are responsible for every emission. Time limit \(engine.maxTx) s.", .danger)
        case "receive_only":
            return ("info.circle.fill", "Receive only: transmit is off. \(engine.simulate ? "Simulated radio." : "Physical radio: opening the port resets it.") Experimental software; it is not a hardware interlock.", .accentColor)
        default:
            return ("checkmark.shield.fill", "Transmit is enabled inside Amateur Extra data segments only, \(engine.maxTx) s limit. A safety trip locks transmit until restart. Software is not a hardware interlock.", .caution)
        }
    }
}

struct LiveBadges: View {
    @ObservedObject var engine: Engine
    var body: some View {
        let s = engine.status
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 8)], alignment: .leading, spacing: 8) {
            Badge(title: "Engine", value: engineText, color: engineColor)
            Badge(title: "Radio", value: s == nil ? "—" : (s!.connected ? (s!.fresh ? "Receiving" : "No audio") : "Disconnected"),
                  color: s == nil ? .idle : (s!.connected && s!.fresh ? .ok : .caution))
            Badge(title: "TCI client", value: s?.client == true ? (s!.streaming ? "Streaming" : "Connected") : "None",
                  color: s?.client == true ? .ok : .idle)
            Badge(title: "Transmit", value: txText, color: txColor)
            Badge(title: "Dial", value: s?.radioDialHz.map { "\($0) Hz" } ?? (s == nil ? "—" : "Unknown"), color: s?.radioDialHz == nil ? .idle : .ok)
            Badge(title: "Radio clock", value: s?.observedHz.map { String(format: "%.1f Hz", $0) } ?? "Measuring…", color: s?.observedHz == nil ? .idle : .ok)
        }
    }
    var engineText: String {
        switch engine.phase { case .stopped: return "Stopped"; case .starting: return "Starting"; case .stopping: return "Stopping"
        case .running: return engine.stale ? "No status" : (engine.status?.simulated == true ? "Simulated" : "Running") }
    }
    var engineColor: Color {
        switch engine.phase { case .stopped: return .idle; case .starting, .stopping: return .caution; case .running: return engine.stale ? .caution : .ok }
    }
    var txText: String {
        if engine.phase != .running { return engine.txEnabled ? (engine.txMode == .anyFrequency ? "Any frequency" : "Extra segments") : "Off" }
        if engine.transmitting { return "TRANSMITTING" }
        if engine.lockedOut { return "Locked out" }
        switch engine.policy { case "receive_only": return "Off"; case "any_frequency": return "Armed · any freq"; default: return "Armed · segments" }
    }
    var txColor: Color {
        if engine.transmitting || engine.lockedOut { return .danger }
        return engine.policy == "receive_only" ? .idle : .caution
    }
}

struct StartStop: View {
    @ObservedObject var engine: Engine
    var body: some View {
        HStack(spacing: 10) {
            Button { engine.start() } label: { Label("Start", systemImage: "play.fill").frame(minWidth: 70) }
                .keyboardShortcut("r", modifiers: .command)
                .disabled(engine.running)
                .buttonStyle(.borderedProminent)
            Button { engine.stop() } label: { Label("Stop", systemImage: "stop.fill").frame(minWidth: 70) }
                .keyboardShortcut(".", modifiers: .command)
                .disabled(!engine.running || engine.phase == .stopping)
            Text(engine.exitNote).font(.callout).foregroundStyle(.secondary).lineLimit(2)
        }
    }
}

struct EndpointRow: View {
    @ObservedObject var engine: Engine
    var body: some View {
        HStack {
            Text(engine.endpoint).font(.system(.body, design: .monospaced)).textSelection(.enabled)
            Button {
                NSPasteboard.general.clearContents(); NSPasteboard.general.setString(engine.endpoint, forType: .string)
            } label: { Image(systemName: "doc.on.doc") }
            .help("Copy the TCI endpoint")
        }
    }
}

// MARK: - Waterfall

struct WaterfallView: View {
    @ObservedObject var engine: Engine
    var height: CGFloat = 220
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text("RX (\(engine.displayDialHz) Hz)").font(.headline)
                Spacer()
                Text("USB audio 0–3.9 kHz · RBW 7.6 Hz").font(.caption).foregroundStyle(.secondary)
            }
            SpectrumTrace(bins: engine.spectrum)
                .frame(height: 54)
                .background(Color.black.opacity(0.88))
                .clipShape(RoundedRectangle(cornerRadius: 6))
            ZStack {
                Rectangle().fill(Color.black)
                if let img = engine.waterfall {
                    Image(decorative: img, scale: 1).resizable().interpolation(.medium)
                } else {
                    Text(engine.running ? "Waiting for receive audio…" : "Start the engine to see the band")
                        .foregroundStyle(.white.opacity(0.6))
                }
                FrequencyGrid().allowsHitTesting(false)
            }
            .frame(minHeight: height)
            .clipShape(RoundedRectangle(cornerRadius: 6))
            FrequencyAxis(dial: engine.displayDialHz)
        }
    }
}

struct SpectrumTrace: View {
    let bins: [UInt8]
    var body: some View {
        GeometryReader { g in
            if bins.count > 1 {
                let lo = Double(bins.sorted()[bins.count / 2]) - 12, range = 120.0
                Path { p in
                    for (i, v) in bins.enumerated() {
                        let x = g.size.width * Double(i) / Double(bins.count - 1)
                        let y = g.size.height * (1 - max(0, min(1, (Double(v) - lo) / range)))
                        if i == 0 { p.move(to: CGPoint(x: x, y: y)) } else { p.addLine(to: CGPoint(x: x, y: y)) }
                    }
                }
                .stroke(Color(red: 0.4, green: 0.9, blue: 1.0), lineWidth: 1)
            }
        }
    }
}

struct FrequencyGrid: View {
    var body: some View {
        GeometryReader { g in
            Path { p in
                for f in stride(from: 500.0, to: Engine.spanHz, by: 500) {
                    let x = g.size.width * f / Engine.spanHz
                    p.move(to: CGPoint(x: x, y: 0)); p.addLine(to: CGPoint(x: x, y: g.size.height))
                }
            }
            .stroke(Color.white.opacity(0.12), style: StrokeStyle(lineWidth: 1, dash: [2, 4]))
        }
    }
}

struct FrequencyAxis: View {
    let dial: Int
    var body: some View {
        GeometryReader { g in
            ForEach(Array(stride(from: 0, through: 3500, by: 500)), id: \.self) { f in
                Text(f == 0 ? "+0" : String(format: "+%.1fk", Double(f) / 1000))
                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    .position(x: max(14, g.size.width * Double(f) / Engine.spanHz), y: 7)
            }
        }
        .frame(height: 14)
        .help("Offset above the dial (\(dial) Hz). FT8 normally sits between +200 and +3000 Hz.")
    }
}

// MARK: - Log

struct LogView: View {
    @ObservedObject var engine: Engine
    var compact = false
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Log").font(.headline)
                Spacer()
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(engine.log.map(\.text).joined(separator: "\n"), forType: .string)
                }
                Button("Clear") { engine.log.removeAll() }
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 2) {
                        ForEach(compact ? Array(engine.log.suffix(200)) : engine.log) { line in
                            Text(line.text)
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(color(line.kind))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .id(line.id)
                        }
                    }
                    .padding(8)
                    .textSelection(.enabled)
                }
                .background(Color(nsColor: .textBackgroundColor))
                .clipShape(RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.1)))
                .onChange(of: engine.log.last?.id) { id in if let id = id { proxy.scrollTo(id, anchor: .bottom) } }
            }
        }
    }
    func color(_ k: LogLine.Kind) -> Color {
        switch k { case .info: return .primary; case .warning: return .orange; case .error: return .red; case .app: return .accentColor }
    }
}

// MARK: - Pages

struct OverviewPage: View {
    @ObservedObject var engine: Engine
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Banner(engine: engine)
                StartStop(engine: engine)
                LiveBadges(engine: engine)
                Card(title: "Band") { WaterfallView(engine: engine, height: 260) }
                HStack(alignment: .top, spacing: 14) {
                    Card(title: "TCI endpoint") {
                        EndpointRow(engine: engine)
                        Text("Point WSJT-X (rig “TCI Client”) or another TCI program here.").font(.caption).foregroundStyle(.secondary)
                    }
                    Card(title: "Audio path") {
                        let s = engine.status
                        Text("Queue \(s.map { String(format: "%.0f ms", Double($0.queue) / 48) } ?? "—") · drift trim \(s.map { "\($0.rateTrimPpm) ppm" } ?? "—")")
                            .font(.callout.monospacedDigit())
                        Text("Dropped \(s?.dropped ?? 0) · gaps \(s?.missing ?? 0) · malformed \(s?.malformed ?? 0)")
                            .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
            }
            .padding(20)
        }
    }
}

struct ReceiverPage: View {
    @ObservedObject var engine: Engine
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Banner(engine: engine)
                HStack(alignment: .top, spacing: 14) {
                    Card(title: "Receiver") { ReceiverControls(engine: engine) }
                        .frame(minWidth: 380, maxWidth: 470)
                    Card(title: "Live status") {
                        LiveBadges(engine: engine)
                        Divider()
                        Text("TCI endpoint").font(.caption).foregroundStyle(.secondary)
                        EndpointRow(engine: engine)
                    }
                }
                Card(title: "Waterfall") { WaterfallView(engine: engine) }
                LogView(engine: engine, compact: true).frame(height: 170)
            }
            .padding(20)
        }
    }
}

struct ReceiverControls: View {
    @ObservedObject var engine: Engine
    var body: some View {
        let locked = engine.running
        VStack(alignment: .leading, spacing: 10) {
            Picker("Connection", selection: $engine.simulate) {
                Text("Simulated").tag(true); Text("Physical").tag(false)
            }
            .pickerStyle(.segmented)
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 9) {
                GridRow {
                    Text("Serial device")
                    HStack {
                        Picker("", selection: $engine.port) {
                            Text("Choose…").tag("")
                            ForEach(portChoices, id: \.self) { Text($0).tag($0) }
                        }
                        .labelsHidden()
                        Button { engine.refreshPorts() } label: { Image(systemName: "arrow.clockwise") }.help("Rescan serial devices")
                    }
                    .disabled(engine.simulate)
                }
                GridRow {
                    Text("Dial frequency")
                    HStack {
                        TextField("", value: $engine.dialHz, format: .number.grouping(.never)).frame(width: 110)
                            .font(.body.monospacedDigit())
                        Stepper("", value: $engine.dialHz, in: 100_000...60_000_000, step: 100).labelsHidden()
                        Text("Hz").foregroundStyle(.secondary)
                    }
                }
                GridRow {
                    Text("RX sample rate")
                    HStack {
                        TextField("", value: $engine.rxRate, format: .number.grouping(.never)).frame(width: 70)
                        Text("Hz").foregroundStyle(.secondary)
                    }
                }
                GridRow {
                    Text("Framing")
                    Toggle("Strict US framing", isOn: $engine.strict)
                }
            }
            .disabled(locked)
            if !engine.simulate {
                Text("Opening the port resets the radio (DTR is wired to its reset). Prefer the cu.wchusbserial device if two appear for one CH340.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let problem = engine.validationError, !locked {
                Label(problem, systemImage: "exclamationmark.circle").font(.caption).foregroundStyle(.orange)
            }
            StartStop(engine: engine)
        }
        .onAppear { if engine.ports.isEmpty { engine.refreshPorts() } }
    }
    var portChoices: [String] {
        var p = engine.ports
        if !engine.port.isEmpty && !p.contains(engine.port) { p.insert(engine.port, at: 0) }
        return p
    }
}

struct TransmitPage: View {
    @ObservedObject var engine: Engine
    @State private var confirmAny = false
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Banner(engine: engine)
                Card(title: "Transmit") {
                    Toggle("Enable transmit (WSJT-X keys the radio through TCI)", isOn: $engine.txEnabled)
                    Picker("Licence", selection: .constant("extra")) { Text("Amateur Extra (US)").tag("extra") }
                        .frame(maxWidth: 320)
                    Picker("Allowed frequencies", selection: modeBinding) {
                        Text("Data segments for my licence").tag(TxMode.segments)
                        Text("Any frequency — I am responsible").tag(TxMode.anyFrequency)
                    }
                    .pickerStyle(.radioGroup)
                    Text(engine.txMode == .segments
                         ? "Keys only inside: 160 m 1.800–2.000 · 80 m 3.500–3.600 · 40 m 7.000–7.125 · 30 m 10.100–10.150 · 20 m 14.000–14.150 · 17 m 18.068–18.110 · 15 m 21.000–21.200 · 12 m 24.890–24.930 · 10 m 28.000–28.300 MHz. 60 m is excluded. The dial is re-read from the radio before every transmission."
                         : "No band or segment check. Intended for emergencies and deliberate operation outside the data segments; every emission is the control operator's responsibility. The time limit and safety lockout still apply.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Stepper("Maximum single transmission: \(engine.maxTx) s", value: $engine.maxTx, in: 1...300)
                    Text("FT8 transmits for ~13 s, WSPR for ~111 s. Hitting the limit, losing the TCI client, or a transport error un-keys the radio and locks transmit until the engine restarts.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                .disabled(engine.running)
                if engine.running {
                    Label("Stop the engine to change transmit settings.", systemImage: "info.circle").font(.callout).foregroundStyle(.secondary)
                }
                Card(title: "Live transmit state") {
                    let s = engine.status
                    Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
                        row("State", s?.txState ?? "—")
                        row("Keyed", s.map { $0.txKeyed ? "YES" : "no" } ?? "—")
                        row("Policy", s?.txPolicy ?? "—")
                        row("Transmissions", s.map { "\($0.txCount)" } ?? "—")
                        row("Last refusal", s?.txRefused ?? "none")
                        row("Safety trip", s?.txFault ?? "none")
                        row("Underrun / dropped", s.map { "\($0.txUnderrunBytes) / \($0.txDroppedBytes) bytes" } ?? "—")
                    }
                    if engine.lockedOut && engine.running {
                        Button { engine.restart() } label: { Label("Restart engine to clear the lockout", systemImage: "arrow.counterclockwise") }
                            .buttonStyle(.borderedProminent).tint(.red)
                    }
                }
                StartStop(engine: engine)
            }
            .padding(20)
        }
        .alert("Transmit on any frequency?", isPresented: $confirmAny) {
            Button("Allow any frequency", role: .destructive) { engine.txMode = .anyFrequency }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The engine will key the radio wherever it is tuned, with no band, segment or mode check. You accept responsibility, as control operator, for every emission.")
        }
    }
    var modeBinding: Binding<TxMode> {
        Binding(get: { engine.txMode }, set: { new in
            if new == .anyFrequency && engine.txMode != .anyFrequency { confirmAny = true } else { engine.txMode = new }
        })
    }
    @ViewBuilder func row(_ k: String, _ v: String) -> some View {
        GridRow { Text(k).foregroundStyle(.secondary); Text(v).font(.callout.monospacedDigit()).textSelection(.enabled) }
    }
}

struct TCIPage: View {
    @ObservedObject var engine: Engine
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Card(title: "Local TCI server") {
                    EndpointRow(engine: engine)
                    HStack {
                        Text("Port")
                        TextField("", value: $engine.listenPort, format: .number.grouping(.never)).frame(width: 80)
                    }
                    .disabled(engine.running)
                    Text("Listens on 127.0.0.1 only; browser connections are refused. One client at a time.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Card(title: "Client") {
                    let s = engine.status
                    Text(s?.client == true ? "Connected\(s!.streaming ? " · receiving audio" : "")" : "No client connected")
                    Text("RX audio: 48 kHz float32 mono frames of 960 samples (20 ms). Transmit audio is accepted only when transmit is enabled.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Card(title: "WSJT-X") {
                    Text("Settings → Radio: Rig “TCI Client”, Network Server \(engine.endpoint.replacingOccurrences(of: "ws://", with: "")). Use TCI audio for input and output. Frequency changes in WSJT-X tune the radio; the engine reports the dial only once the radio confirms it.")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(20)
        }
    }
}

struct CapturePage: View {
    @ObservedObject var engine: Engine
    @State private var replaySource: URL?
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Card(title: "Capture raw RX stream") {
                    Toggle("Record the radio's raw serial stream on the next start", isOn: $engine.captureEnabled)
                        .disabled(engine.running || engine.simulate)
                    HStack {
                        Button("Capture to…") { chooseCapture() }.disabled(engine.running || engine.simulate)
                        Text(engine.captureURL?.path ?? "No file chosen").font(.callout.monospaced()).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.middle)
                    }
                    Text(engine.simulate ? "Captures record a physical radio; switch the Receiver to Physical."
                         : "Writes a new file (never overwrites), size-capped. Attach it to bug reports, or replay it below.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Card(title: "Replay") {
                    HStack {
                        Button("Open…") { openReplay() }.disabled(engine.replayRunning)
                        Text(replaySource?.lastPathComponent ?? "Choose a capture to decode into a WAV file")
                            .font(.callout).foregroundStyle(.secondary)
                        if engine.replayRunning { ProgressView().controlSize(.small) }
                    }
                    Text("Decodes with the Receiver's framing and RX sample rate (\(engine.rxRate) Hz). Results appear in the log.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                LogView(engine: engine, compact: true).frame(height: 220)
            }
            .padding(20)
        }
    }
    func chooseCapture() {
        let panel = NSSavePanel()
        panel.title = "Capture raw RX stream"
        panel.nameFieldStringValue = "trusdx-\(Int(Date().timeIntervalSince1970)).bin"
        panel.allowedContentTypes = [.data]
        if panel.runModal() == .OK, let url = panel.url {
            if FileManager.default.fileExists(atPath: url.path) {
                engine.note("Capture file already exists and will not be overwritten: \(url.path)", .warning); return
            }
            engine.captureURL = url; engine.captureEnabled = true
        }
    }
    func openReplay() {
        let open = NSOpenPanel()
        open.title = "Open a raw capture"; open.allowsMultipleSelection = false; open.canChooseDirectories = false
        guard open.runModal() == .OK, let src = open.url else { return }
        replaySource = src
        let save = NSSavePanel()
        save.title = "Save decoded audio"; save.allowedContentTypes = [.wav]
        save.nameFieldStringValue = src.deletingPathExtension().lastPathComponent + ".wav"
        guard save.runModal() == .OK, let wav = save.url else { return }
        if FileManager.default.fileExists(atPath: wav.path) { try? FileManager.default.removeItem(at: wav) }   // user confirmed replace
        engine.replay(capture: src, wav: wav)
    }
}

struct DiagnosticsPage: View {
    @ObservedObject var engine: Engine
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Card(title: "Engine counters") {
                    if let s = engine.status {
                        Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 5) {
                            pair("Uptime", String(format: "%.0f s", s.uptimeS), "Connected", s.connected ? "yes" : "no")
                            pair("Fresh audio", s.fresh ? "yes" : "no", "Streaming", s.streaming ? "yes" : "no")
                            pair("Radio dial", s.radioDialHz.map { "\($0) Hz" } ?? "unknown", "Start dial", "\(s.startDialHz) Hz")
                            pair("Observed radio rate", s.observedHz.map { String(format: "%.2f Hz", $0) } ?? "measuring", "Drift trim", "\(s.rateTrimPpm) ppm")
                            pair("Input samples", "\(s.inputSamples)", "Idle samples", "\(s.idleSamples)")
                            pair("Queue", "\(s.queue) (\(s.queue / 48) ms)", "Prefill silence", "\(s.prefillSilence)")
                            pair("Dropped", "\(s.dropped)", "Gaps (missing)", "\(s.missing)")
                            pair("Malformed", "\(s.malformed)", "Resample clips", "\(s.resampleClips)")
                            pair("TX state", s.txState, "TX policy", s.txPolicy)
                            pair("TX underrun", "\(s.txUnderrunBytes) B", "TX dropped", "\(s.txDroppedBytes) B")
                        }
                    } else {
                        Text(engine.running ? "Waiting for status…" : "Engine stopped.").foregroundStyle(.secondary)
                    }
                    HStack {
                        Button("Copy status JSON") {
                            NSPasteboard.general.clearContents(); NSPasteboard.general.setString(engine.rawStatus, forType: .string)
                        }
                        .disabled(engine.rawStatus.isEmpty)
                        Button("Copy engine command") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString((["trusdx-engine"] + engine.arguments()).joined(separator: " "), forType: .string)
                        }
                    }
                }
                Card(title: "Serial devices") {
                    if engine.ports.isEmpty { Text("No /dev/cu.* devices found").foregroundStyle(.secondary) }
                    ForEach(engine.ports, id: \.self) { Text($0).font(.callout.monospaced()) }
                    Button("Rescan") { engine.refreshPorts() }
                }
                Card(title: "This Mac") {
                    Text("macOS \(ProcessInfo.processInfo.operatingSystemVersionString)")
                    Text("While the engine runs the app holds a keep-awake assertion (no idle sleep, no App Nap).")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(20)
        }
    }
    @ViewBuilder func pair(_ a: String, _ av: String, _ b: String, _ bv: String) -> some View {
        GridRow {
            Text(a).foregroundStyle(.secondary); Text(av).font(.callout.monospacedDigit())
            Text(b).foregroundStyle(.secondary); Text(bv).font(.callout.monospacedDigit())
        }
    }
}

struct LogsPage: View {
    @ObservedObject var engine: Engine
    var body: some View { LogView(engine: engine).padding(20) }
}

// MARK: - Window and app

struct ContentView: View {
    @ObservedObject var engine: Engine
    var body: some View {
        NavigationSplitView {
            List(Page.allCases, selection: Binding(get: { Optional(engine.page) }, set: { if let p = $0 { engine.page = p } })) { page in
                Label(page.rawValue, systemImage: page.icon).tag(page)
            }
            .navigationSplitViewColumnWidth(min: 180, ideal: 200)
        } detail: {
            Group {
                switch engine.page {
                case .overview: OverviewPage(engine: engine)
                case .receiver: ReceiverPage(engine: engine)
                case .transmit: TransmitPage(engine: engine)
                case .tci: TCIPage(engine: engine)
                case .capture: CapturePage(engine: engine)
                case .diagnostics: DiagnosticsPage(engine: engine)
                case .logs: LogsPage(engine: engine)
                }
            }
            .navigationTitle(engine.page.rawValue)
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Text(engine.menuTitle).font(.callout.weight(.semibold))
                        .foregroundStyle(engine.transmitting || engine.lockedOut ? Color.red : (engine.receiving ? Color.green : Color.secondary))
                }
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        if let dir = ProcessInfo.processInfo.environment["TRUSDX_SNAPSHOT_DIR"] { Snapshot.run(URL(fileURLWithPath: dir)) }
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
    @ObservedObject var engine = Engine.shared
    var body: some Scene {
        Window("truSDX", id: "main") {
            ContentView(engine: engine).frame(minWidth: 900, minHeight: 640)
        }
        .defaultSize(width: 1180, height: 860)
        MenuBarExtra {
            MenuContent(engine: engine)
        } label: {
            Text(engine.menuTitle)
        }
    }
}

struct MenuContent: View {
    @ObservedObject var engine: Engine
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        Text(engine.exitNote)
        if let hz = engine.status?.radioDialHz { Text("Dial \(hz) Hz") }
        Divider()
        Button("Show truSDX") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        if engine.running { Button("Stop engine") { engine.stop() } } else { Button("Start engine") { engine.start() } }
        Divider()
        Button("Quit truSDX") { NSApp.terminate(nil) }
    }
}

// MARK: - CI snapshot mode (TRUSDX_SNAPSHOT_DIR): runs the simulated radio and saves each page as PNG

enum Snapshot {
    static func run(_ dir: URL) {
        let engine = Engine.shared
        engine.snapshot = true
        engine.simulate = true; engine.txEnabled = false; engine.captureEnabled = false; engine.listenPort = 50071
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var steps: [(Double, () -> Void)] = [(1, {
            // The CI runner's display is small; size the window as a MacBook Air user would see it.
            if let w = NSApp.windows.filter({ $0.isVisible && $0.frame.width > 400 }).first {
                w.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 900), display: true)
            }
            engine.start()
        })]
        for page in Page.allCases {
            steps.append((page == .overview ? 25 : 1.5, { engine.page = page }))
            steps.append((1.2, { capture(dir, "rx-\(page.rawValue.replacingOccurrences(of: " ", with: "").replacingOccurrences(of: "&", with: "-"))") }))
        }
        steps.append((0.5, { engine.stop { engine.txEnabled = true; engine.txMode = .segments; engine.start() } }))
        steps.append((7, { engine.page = .transmit }))
        steps.append((1.5, { capture(dir, "tx-Transmit") }))
        steps.append((0.5, { engine.page = .overview }))
        steps.append((1.5, { capture(dir, "tx-Overview") }))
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
        // The window server's own capture draws translucent materials (the sidebar); the in-app render is the fallback.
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
