import SwiftUI
import AppKit
import UniformTypeIdentifiers

// MARK: - Engine messages (one JSON line each, see rust-engine/src/main.rs and wsjtx.rs)

struct EngineStatus: Decodable {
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
    var rxLevelDbfs: Double?
    var txLevelDbfs: Double?
    var txSentBytes: UInt64
    var wsjtxPort: Int?
    var wsjtx: String?
    var tunePending: Bool
}

struct WsjtxStatus: Decodable {
    var id: String
    var dialHz: UInt64
    var mode: String
    var dxCall: String
    var report: String
    var txMode: String
    var txEnabled: Bool
    var transmitting: Bool
    var decoding: Bool
    var rxDf: Int
    var txDf: Int
    var deCall: String
    var deGrid: String
    var dxGrid: String
    var txWatchdog: Bool
    var subMode: String
    var fast: Bool
    var trPeriodS: Int
    var config: String
    var txMessage: String
}

struct DecodeMsg: Decodable {
    var id: String
    var new: Bool
    var timeMs: Int
    var snr: Int
    var dt: Double?
    var df: Int
    var mode: String
    var message: String
    var lowConfidence: Bool
    var offAir: Bool
}

struct WsprMsg: Decodable {
    var id: String
    var new: Bool
    var timeMs: Int
    var snr: Int
    var dt: Double?
    var freqHz: UInt64
    var drift: Int
    var call: String
    var grid: String
    var dbm: Int
    var offAir: Bool
}

struct QsoMsg: Decodable {
    var timeOff: Double?
    var timeOn: Double?
    var dxCall: String
    var dxGrid: String
    var freqHz: UInt64
    var mode: String
    var rstSent: String
    var rstRcvd: String
    var txPower: String
    var comments: String
    var name: String
    var myCall: String
    var myGrid: String
}

struct AckMsg: Decodable { var cmd: String; var ok: Bool; var detail: String }

// MARK: - App data

struct Decode: Identifiable {
    let id = UUID()
    let received: Date
    let timeMs: Int
    let snr: Int
    let dt: Double
    let df: Int
    let modeCode: String
    let message: String
    let lowConfidence: Bool
    let wspr: Bool

    var utc: String {
        let s = timeMs / 1000
        return String(format: "%02d:%02d:%02d", s / 3600, (s / 60) % 60, s % 60)
    }
    var mode: String { wspr ? "WSPR" : Modes.name(code: modeCode) }
    var isCQ: Bool { message.hasPrefix("CQ ") }
    var tokens: [String] { message.split(separator: " ").map { String($0).trimmingCharacters(in: CharacterSet(charactersIn: "<>")) } }
    /// Sender callsign and grid, from the standard FT8/FT4 message forms.
    var sender: (call: String, grid: String?)? {
        let t = tokens
        if wspr { return t.isEmpty ? nil : (t[0], t.count > 1 && Maidenhead.valid(t[1]) ? t[1] : nil) }
        if t.first == "CQ" {
            guard t.count >= 2 else { return nil }
            if t.count >= 3 && !Callsign.looksLike(t[1]) && Callsign.looksLike(t[2]) {
                return (t[2], t.count > 3 && Maidenhead.valid(t[3]) ? t[3] : nil)
            }
            return Callsign.looksLike(t[1]) ? (t[1], t.count > 2 && Maidenhead.valid(t[2]) ? t[2] : nil) : nil
        }
        guard t.count >= 2, Callsign.looksLike(t[1]) else { return nil }
        return (t[1], t.count > 2 && Maidenhead.valid(t[2]) ? t[2] : nil)
    }
    func addressedTo(_ call: String) -> Bool { !call.isEmpty && tokens.first?.uppercased() == call.uppercased() }
}

struct Station: Identifiable {
    var id: String { call }
    var call: String
    var grid: String?
    var snr: Int
    var df: Int
    var mode: String
    var last: Date
    var count: Int
}

struct QSO: Codable, Identifiable {
    var id = UUID()
    var timeOn: Date
    var timeOff: Date
    var call: String
    var grid: String
    var freqHz: UInt64
    var mode: String
    var rstSent: String
    var rstRcvd: String
    var txPower: String
    var name: String
    var comments: String
    var myCall: String
    var myGrid: String
}

enum Callsign {
    static func looksLike(_ s: String) -> Bool {
        guard (3...11).contains(s.count), s.rangeOfCharacter(from: .decimalDigits) != nil, s.rangeOfCharacter(from: .letters) != nil else { return false }
        return s.allSatisfy { $0.isLetter || $0.isNumber || $0 == "/" } && !Maidenhead.valid(s)
    }
}

enum Maidenhead {
    static func valid(_ s: String) -> Bool {
        let u = Array(s.uppercased().unicodeScalars)
        guard u.count == 4 || u.count == 6, s.uppercased() != "RR73" else { return false }
        func letter(_ c: Unicode.Scalar, _ max: Unicode.Scalar) -> Bool { c >= "A" && c <= max }
        guard letter(u[0], "R"), letter(u[1], "R"), CharacterSet.decimalDigits.contains(u[2]), CharacterSet.decimalDigits.contains(u[3]) else { return false }
        return u.count == 4 || (letter(u[4], "X") && letter(u[5], "X"))
    }
    /// Centre of the Maidenhead square.
    static func coordinate(_ s: String) -> (lat: Double, lon: Double)? {
        guard valid(s) else { return nil }
        let u = Array(s.uppercased().unicodeScalars).map { Double($0.value) }
        var lon = (u[0] - 65) * 20 - 180 + (u[2] - 48) * 2
        var lat = (u[1] - 65) * 10 - 90 + (u[3] - 48)
        if u.count == 6 { lon += (u[4] - 65) * (2.0 / 24) + 1.0 / 24; lat += (u[5] - 65) * (1.0 / 24) + 0.5 / 24 } else { lon += 1; lat += 0.5 }
        return (lat, lon)
    }
    static func distanceKm(_ a: String, _ b: String) -> Double? {
        guard let p = coordinate(a), let q = coordinate(b) else { return nil }
        let r = Double.pi / 180
        let d = sin(p.lat * r) * sin(q.lat * r) + cos(p.lat * r) * cos(q.lat * r) * cos((p.lon - q.lon) * r)
        return acos(max(-1, min(1, d))) * 6371
    }
}

struct Band: Identifiable, Hashable {
    var id: String { name }
    let name: String
    let lowHz: UInt64
    let highHz: UInt64
    static let all: [Band] = [
        Band(name: "160m", lowHz: 1_800_000, highHz: 2_000_000), Band(name: "80m", lowHz: 3_500_000, highHz: 4_000_000),
        Band(name: "60m", lowHz: 5_330_500, highHz: 5_406_500), Band(name: "40m", lowHz: 7_000_000, highHz: 7_300_000),
        Band(name: "30m", lowHz: 10_100_000, highHz: 10_150_000), Band(name: "20m", lowHz: 14_000_000, highHz: 14_350_000),
        Band(name: "17m", lowHz: 18_068_000, highHz: 18_168_000), Band(name: "15m", lowHz: 21_000_000, highHz: 21_450_000),
        Band(name: "12m", lowHz: 24_890_000, highHz: 24_990_000), Band(name: "10m", lowHz: 28_000_000, highHz: 29_700_000),
    ]
    static func of(_ hz: UInt64) -> Band? { all.first { (($0.lowHz)...($0.highHz)).contains(hz) } }
    var label: String { String(format: "%@ (%.3f – %.3f MHz)", name, Double(lowHz) / 1e6, Double(highHz) / 1e6) }
}

enum Modes {
    static let plans = ["FT8", "FT4", "WSPR", "JS8"]
    /// Conventional USB dial frequencies per band.
    static let dials: [String: [String: UInt64]] = [
        "FT8": ["160m": 1_840_000, "80m": 3_573_000, "60m": 5_357_000, "40m": 7_074_000, "30m": 10_136_000, "20m": 14_074_000,
                "17m": 18_100_000, "15m": 21_074_000, "12m": 24_915_000, "10m": 28_074_000],
        "FT4": ["80m": 3_575_000, "40m": 7_047_500, "30m": 10_140_000, "20m": 14_080_000, "17m": 18_104_000, "15m": 21_140_000,
                "12m": 24_919_000, "10m": 28_180_000],
        "WSPR": ["160m": 1_836_600, "80m": 3_568_600, "60m": 5_364_700, "40m": 7_038_600, "30m": 10_138_700, "20m": 14_095_600,
                 "17m": 18_104_600, "15m": 21_094_600, "12m": 24_924_600, "10m": 28_124_600],
        "JS8": ["160m": 1_842_000, "80m": 3_578_000, "40m": 7_078_000, "30m": 10_130_000, "20m": 14_078_000, "17m": 18_104_000,
                "15m": 21_078_000, "12m": 24_922_000, "10m": 28_078_000],
    ]
    static func period(_ mode: String) -> Double {
        switch mode { case "FT4": return 7.5; case "WSPR": return 120; case "JT65", "JT9": return 60; default: return 15 }
    }
    static func name(code: String) -> String {
        switch code { case "~": return "FT8"; case "+": return "FT4"; case "#": return "JT65"; case "@": return "JT9"; case "`": return "FST4"; case ":": return "Q65"; default: return code }
    }
}

enum Phase { case stopped, starting, running, stopping }
enum TxMode: String { case segments, anyFrequency }
enum Tab: String, CaseIterable, Identifiable {
    case radio = "Radio", waterfall = "Waterfall", decode = "Decode", logbook = "Logbook", transmit = "Transmit", settings = "Settings"
    var id: Tab { self }
    var icon: String {
        switch self {
        case .radio: return "antenna.radiowaves.left.and.right"
        case .waterfall: return "chart.bar.xaxis"
        case .decode: return "text.viewfinder"
        case .logbook: return "book.closed"
        case .transmit: return "dot.radiowaves.up.forward"
        case .settings: return "gearshape"
        }
    }
}

struct LogLine: Identifiable {
    enum Kind { case info, warning, error, app }
    let id: Int
    let time: Date
    let text: String
    let kind: Kind
}

// MARK: - Engine controller

final class Engine: ObservableObject {
    static let shared = Engine()
    static let bins = 512
    static let rowsShown = 300
    static let spanHz = 3906.25
    static let version = "0.3.0"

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
    @Published var wsjtxEnabled: Bool { didSet { save() } }
    @Published var wsjtxPort: Int { didSet { save() } }
    @Published var myCall: String { didSet { save() } }
    @Published var myGrid: String { didSet { save() } }
    @Published var macros: [String] { didSet { save() } }
    // Display settings (persisted)
    @Published var specRange: Double { didSet { save(); render() } }
    @Published var specRef: Double { didSet { save(); render() } }
    @Published var autoScale: Bool { didSet { save(); render() } }
    @Published var averaging: Double { didSet { save() } }
    @Published var smoothing: Double { didSet { save() } }
    @Published var peakHold: Bool { didSet { save(); peak = [] } }
    @Published var signalLabels: Bool { didSet { save() } }
    @Published var palette: Int { didSet { save(); render() } }
    @Published var speed: Int { didSet { save() } }
    @Published var contrast: Double { didSet { save(); render() } }
    @Published var brightness: Double { didSet { save(); render() } }
    @Published var plan: String { didSet { save() } }

    // Session state
    @Published var tab: Tab = .radio
    @Published var phase: Phase = .stopped
    @Published var status: EngineStatus?
    @Published var stale = false
    @Published var exitNote = "Engine stopped"
    @Published var log: [LogLine] = []
    @Published var ports: [String] = []
    @Published var captureURL: URL?
    @Published var captureEnabled = false
    @Published var replayRunning = false
    @Published var waterfall: CGImage?
    @Published var trace: [Double] = []
    @Published var peak: [Double] = []
    @Published var levels: (lo: Double, hi: Double) = (-120, -40)
    @Published var rowTimes: [Date] = []
    @Published var wsjtx: WsjtxStatus?
    @Published var wsjtxHeard: Date?
    @Published var wsjtxVersion = ""
    @Published var decodes: [Decode] = []
    @Published var stations: [String: Station] = [:]
    @Published var qsos: [QSO] = []
    @Published var cpu: Double?
    @Published var memMB: Double?
    @Published var rxBps: Double = 0
    @Published var txBps: Double = 0
    @Published var queueHistory: [Double] = []
    @Published var trimHistory: [Double] = []
    @Published var toast: String?
    @Published var message = ""
    var rawStatus = ""
    var snapshot = false

    private var process: Process?
    private var input: Pipe?
    private var pending = Data()
    private var lastStatus: TimeInterval?
    private var prevCounters: (uptime: Double, input: UInt64, sent: UInt64)?
    private var activity: NSObjectProtocol?
    private var rows: [[Double]] = []
    private var accum: [Double] = []
    private var accumCount = 0
    private var avg: [Double] = []
    private var lineID = 0
    private var exitWaiters: [() -> Void] = []
    private var timers: [Timer] = []
    private var loading = true
    private let defaults = UserDefaults.standard

    private init() {
        let d = UserDefaults.standard
        func b(_ k: String, _ v: Bool) -> Bool { d.object(forKey: k) as? Bool ?? v }
        func i(_ k: String, _ v: Int) -> Int { d.object(forKey: k) as? Int ?? v }
        func f(_ k: String, _ v: Double) -> Double { d.object(forKey: k) as? Double ?? v }
        simulate = b("simulate", true); port = d.string(forKey: "port") ?? ""
        dialHz = i("dialHz", 14_074_000); rxRate = i("rxRate", 7812); strict = b("strict", true); listenPort = i("listenPort", 50001)
        txEnabled = b("txEnabled", false); txMode = TxMode(rawValue: d.string(forKey: "txMode") ?? "") ?? .segments; maxTx = i("maxTx", 150)
        wsjtxEnabled = b("wsjtxEnabled", true); wsjtxPort = i("wsjtxPort", 2237)
        myCall = d.string(forKey: "myCall") ?? ""; myGrid = d.string(forKey: "myGrid") ?? ""
        macros = d.stringArray(forKey: "macros") ?? ["CQ {MYCALL} {MYGRID}", "{DXCALL} {MYCALL} {MYGRID}", "{DXCALL} {MYCALL} RR73", "{DXCALL} {MYCALL} 73", "TNX 73 GL"]
        specRange = f("specRange", 80); specRef = f("specRef", -40); autoScale = b("autoScale", true)
        averaging = f("averaging", 0.5); smoothing = f("smoothing", 1); peakHold = b("peakHold", false); signalLabels = b("signalLabels", true)
        palette = i("palette", 0); speed = i("speed", 1); contrast = f("contrast", 1); brightness = f("brightness", 0)
        plan = d.string(forKey: "plan") ?? "FT8"
        loading = false
        loadQsos()
        timers.append(Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.tick() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in self?.sampleProcess() })
    }

    private func save() {
        guard !snapshot, !loading else { return }
        let d = defaults
        d.set(simulate, forKey: "simulate"); d.set(port, forKey: "port"); d.set(dialHz, forKey: "dialHz"); d.set(rxRate, forKey: "rxRate")
        d.set(strict, forKey: "strict"); d.set(listenPort, forKey: "listenPort"); d.set(txEnabled, forKey: "txEnabled")
        d.set(txMode.rawValue, forKey: "txMode"); d.set(maxTx, forKey: "maxTx"); d.set(wsjtxEnabled, forKey: "wsjtxEnabled")
        d.set(wsjtxPort, forKey: "wsjtxPort"); d.set(myCall, forKey: "myCall"); d.set(myGrid, forKey: "myGrid"); d.set(macros, forKey: "macros")
        d.set(specRange, forKey: "specRange"); d.set(specRef, forKey: "specRef"); d.set(autoScale, forKey: "autoScale")
        d.set(averaging, forKey: "averaging"); d.set(smoothing, forKey: "smoothing"); d.set(peakHold, forKey: "peakHold")
        d.set(signalLabels, forKey: "signalLabels"); d.set(palette, forKey: "palette"); d.set(speed, forKey: "speed")
        d.set(contrast, forKey: "contrast"); d.set(brightness, forKey: "brightness"); d.set(plan, forKey: "plan")
    }

    // MARK: derived state

    var running: Bool { process != nil }
    var endpoint: String { "ws://127.0.0.1:\(status?.tciPort ?? listenPort)" }
    var dial: UInt64 { status?.radioDialHz ?? UInt64(max(dialHz, 0)) }
    var txState: String { status?.txState ?? "Disconnected" }
    var lockedOut: Bool { txState == "LockedOut" || status?.txFault != nil }
    var transmitting: Bool { status?.txKeyed == true || txState == "Transmitting" || txState == "TxUncertain" }
    var receiving: Bool { phase == .running && status?.connected == true && status?.fresh == true && !stale }
    var wsjtxLive: Bool { wsjtxHeard.map { Date().timeIntervalSince($0) < 20 } ?? false }
    var policy: String {
        if let s = status, phase == .running { return s.txPolicy }
        return !txEnabled ? "receive_only" : (txMode == .anyFrequency ? "any_frequency" : "extra")
    }
    var period: Double {
        if let p = wsjtx?.trPeriodS, p > 0, wsjtxLive { return Double(p) }
        return Modes.period(wsjtxLive ? (wsjtx?.mode ?? plan) : plan)
    }
    var currentMode: String { wsjtxLive ? (wsjtx?.mode ?? plan) : plan }
    var audioLossPercent: Double {
        guard let s = status, s.inputSamples > 0 else { return 0 }
        return Double(s.dropped + s.missing) / Double(s.inputSamples * 6 + 1) * 100   // 48 kHz samples vs ~7.8 kHz input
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
        if wsjtxEnabled && (!(1...65535).contains(wsjtxPort) || wsjtxPort == listenPort) { return "WSJT-X UDP port must be 1 to 65535 and differ from TCI" }
        if !simulate && port.isEmpty { return "Choose the radio's serial device in Settings" }
        if txEnabled && !(1...300).contains(maxTx) { return "Maximum transmission must be 1 to 300 s" }
        if captureEnabled && simulate { return "Capture records a physical radio" }
        if captureEnabled && captureURL == nil { return "Choose where to save the capture" }
        return nil
    }
    var engineURL: URL { Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/trusdx-engine") }

    func arguments() -> [String] {
        var a = ["--app", "--listen", String(listenPort), "--dial-hz", String(dialHz), "--rx-rate", String(rxRate)]
        if wsjtxEnabled { a += ["--wsjtx-udp", String(wsjtxPort)] }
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
        if let problem = validationError { exitNote = problem; note(problem, .warning); flash(problem); return }
        guard FileManager.default.isExecutableFile(atPath: engineURL.path) else {
            exitNote = "Bundled engine missing"; note("Bundled engine missing at \(engineURL.path)", .error); return
        }
        let p = Process(); let out = Pipe(); let inp = Pipe()
        p.executableURL = engineURL
        p.arguments = arguments()
        p.standardOutput = out; p.standardError = out; p.standardInput = inp
        pending.removeAll(); lastStatus = nil; status = nil; stale = false; rawStatus = ""; prevCounters = nil
        rows.removeAll(); rowTimes.removeAll(); waterfall = nil; trace = []; peak = []; avg = []; accum = []; accumCount = 0
        queueHistory = []; trimHistory = []; rxBps = 0; txBps = 0
        out.fileHandleForReading.readabilityHandler = { [weak self, weak p] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            DispatchQueue.main.async { guard let self = self, let p = p, self.process === p else { return }; self.consume(data) }
        }
        p.terminationHandler = { [weak self] finished in
            DispatchQueue.main.async {
                guard let self = self, self.process === finished else { return }
                if !self.pending.isEmpty { self.consume(Data([10])) }
                self.process = nil; self.input = nil; self.phase = .stopped; self.status = nil; self.stale = false
                self.cpu = nil; self.memMB = nil
                self.endActivity()
                self.exitNote = "Engine stopped (exit \(finished.terminationStatus))"
                self.note(self.exitNote, .app)
                if self.captureEnabled { self.captureURL = nil; self.captureEnabled = false }   // a capture file is never reused
                let waiters = self.exitWaiters; self.exitWaiters = []
                waiters.forEach { $0() }
            }
        }
        do {
            note(txEnabled ? "Starting engine with transmit enabled (\(txMode == .anyFrequency ? "any frequency" : "Amateur Extra data segments"))..."
                 : "Starting receive engine (\(simulate ? "simulated radio" : port))...", .app)
            if wsjtxEnabled { note("WSJT-X UDP listener on 127.0.0.1:\(wsjtxPort)", .app) }
            note(strict ? "Strict framing enabled" : "Legacy framing enabled", .app)
            try p.run()
            process = p; input = inp; phase = .starting; exitNote = "Starting"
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
        phase = .stopping; exitNote = "Stopping: returning the radio to receive"
        if p.isRunning { p.interrupt() }
    }

    func restart() { stop { [weak self] in self?.start() } }

    private func send(_ line: String) {
        guard let h = input?.fileHandleForWriting else { flash("Start the engine first"); return }
        h.write(Data((line + "\n").utf8))
    }

    func tune(_ hz: UInt64) {
        guard (100_000...60_000_000).contains(hz) else { flash("Frequency out of range"); return }
        if running { send("TUNE \(hz)") } else { dialHz = Int(hz) }
    }
    func tune(band: Band) {
        if let hz = Modes.dials[plan]?[band.name] { tune(hz) } else { flash("No \(plan) frequency on \(band.name)") }
    }
    func halt() {
        if running { send("HALT") }
        if wsjtxLive { send("WSJTX_HALT") }
        note("HALT TX requested", .warning)
    }
    func reply(to d: Decode) {
        guard !d.wspr else { return }
        guard policy != "receive_only" else { flash("Transmit is off: enable it on the Transmit tab to answer stations"); return }
        guard wsjtxLive else { flash("WSJT-X has not been heard on UDP"); return }
        let fields = [String(d.timeMs), String(d.snr), String(d.dt), String(d.df), d.modeCode, d.message, d.lowConfidence ? "1" : "0"]
        send("WSJTX_REPLY " + fields.joined(separator: "\t"))
    }
    func freeText(_ text: String, send now: Bool) {
        let t = text.trimmingCharacters(in: .whitespaces).uppercased()
        guard !t.isEmpty else { return }
        guard wsjtxLive else { flash("WSJT-X has not been heard on UDP"); return }
        send("WSJTX_FREETEXT \(now ? 1 : 0)\t\(t)")
    }
    func expand(_ macro: String) -> String {
        macro.replacingOccurrences(of: "{MYCALL}", with: myCall.uppercased())
            .replacingOccurrences(of: "{MYGRID}", with: String(myGrid.uppercased().prefix(4)))
            .replacingOccurrences(of: "{DXCALL}", with: wsjtx?.dxCall ?? "")
            .trimmingCharacters(in: .whitespaces)
    }
    func flash(_ text: String) {
        toast = text
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [weak self] in if self?.toast == text { self?.toast = nil } }
    }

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

    private func sampleProcess() {
        guard let pid = process?.processIdentifier else { return }
        DispatchQueue.global(qos: .utility).async {
            let p = Process(); let out = Pipe()
            p.executableURL = URL(fileURLWithPath: "/bin/ps"); p.arguments = ["-o", "%cpu=,rss=", "-p", String(pid)]
            p.standardOutput = out; p.standardError = Pipe()
            guard (try? p.run()) != nil else { return }
            let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self); p.waitUntilExit()
            let f = text.split(separator: " ").compactMap { Double($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
            DispatchQueue.main.async { [weak self] in
                guard let self = self, f.count == 2, self.process?.processIdentifier == pid else { return }
                self.cpu = f[0]; self.memMB = f[1] / 1024
            }
        }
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

    private let decoder: JSONDecoder = { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }()
    private func decode<T: Decodable>(_ type: T.Type, _ line: String, _ prefix: String) -> T? {
        try? decoder.decode(T.self, from: Data(line.dropFirst(prefix.count).utf8))
    }

    private func handle(_ line: String) {
        if line.hasPrefix("TRUSDX_SPECTRUM ") {
            if let bins = Engine.decodeHex(line.dropFirst(16)), bins.count == Engine.bins { addSpectrum(bins) }
        } else if line.hasPrefix("TRUSDX_STATUS ") {
            if let s = decode(EngineStatus.self, line, "TRUSDX_STATUS ") {
                noteChanges(from: status, to: s)
                updateRates(s)
                status = s; rawStatus = String(line.dropFirst(14)); lastStatus = ProcessInfo.processInfo.systemUptime; stale = false
                if phase == .starting { phase = .running; exitNote = s.simulated ? "Running · simulated radio" : "Running · physical radio" }
            } else { note(line, .warning) }
        } else if line.hasPrefix("TRUSDX_DECODE ") {
            if let m = decode(DecodeMsg.self, line, "TRUSDX_DECODE ") {
                wsjtxHeard = Date()
                add(Decode(received: Date(), timeMs: m.timeMs, snr: m.snr, dt: m.dt ?? 0, df: m.df, modeCode: m.mode, message: m.message,
                           lowConfidence: m.lowConfidence, wspr: false))
            }
        } else if line.hasPrefix("TRUSDX_WSPR ") {
            if let m = decode(WsprMsg.self, line, "TRUSDX_WSPR ") {
                wsjtxHeard = Date()
                let df = Int(Int64(m.freqHz) - Int64(dial))
                add(Decode(received: Date(), timeMs: m.timeMs, snr: m.snr, dt: m.dt ?? 0, df: df, modeCode: "WSPR",
                           message: "\(m.call) \(m.grid) \(m.dbm)", lowConfidence: false, wspr: true))
            }
        } else if line.hasPrefix("TRUSDX_WSJTX_STATUS ") {
            if let m = decode(WsjtxStatus.self, line, "TRUSDX_WSJTX_STATUS ") {
                if wsjtx == nil { note("WSJT-X status received (\(m.id), \(m.mode))", .app) }
                if wsjtx?.transmitting != true && m.transmitting { note("WSJT-X transmitting: \(m.txMessage)", .warning) }
                wsjtx = m; wsjtxHeard = Date()
                if myCall.isEmpty && !m.deCall.isEmpty { myCall = m.deCall }
                if myGrid.isEmpty && !m.deGrid.isEmpty { myGrid = m.deGrid }
            }
        } else if line.hasPrefix("TRUSDX_WSJTX_HEARTBEAT ") {
            if wsjtxHeard == nil { note("WSJT-X heard on UDP", .app) }
            wsjtxHeard = Date()
            if let r = line.range(of: "\"version\":\""), let e = line[r.upperBound...].firstIndex(of: "\"") { wsjtxVersion = String(line[r.upperBound..<e]) }
        } else if line.hasPrefix("TRUSDX_WSJTX_CLEAR ") {
            decodes.removeAll()
        } else if line.hasPrefix("TRUSDX_WSJTX_CLOSE ") {
            note("WSJT-X closed", .app); wsjtxHeard = nil; wsjtx = nil
        } else if line.hasPrefix("TRUSDX_QSO ") {
            if let m = decode(QsoMsg.self, line, "TRUSDX_QSO ") { logQso(m) }
        } else if line.hasPrefix("TRUSDX_ACK ") {
            if let a = decode(AckMsg.self, line, "TRUSDX_ACK ") {
                note("\(a.cmd): \(a.detail)", a.ok ? .app : .warning)
                if !a.ok { flash("\(a.cmd.replacingOccurrences(of: "WSJTX_", with: "WSJT-X ").capitalized): \(a.detail)") }
            }
        } else {
            let lower = line.lowercased()
            let kind: LogLine.Kind = lower.contains("warning") || lower.contains("failed") || lower.contains("error") ? .error
                : (lower.contains("refused") || lower.contains("notice") ? .warning : .info)
            note(line, kind)
        }
    }

    private func noteChanges(from old: EngineStatus?, to s: EngineStatus) {
        if !(old.map { $0.connected && $0.fresh } ?? false) && s.connected && s.fresh { note("Receive audio arriving from the radio", .app) }
        if old?.observedHz == nil, let hz = s.observedHz { note(String(format: "Observed receive rate stabilizing at %.1f Hz", hz), .app) }
        if old?.client != true && s.client { note("TCI client connected (127.0.0.1)", .app) }
        if old?.client == true && !s.client { note("TCI client disconnected", .app) }
        if old?.streaming != true && s.streaming { note("TCI audio stream started", .app) }
        if old?.streaming == true && !s.streaming { note("TCI audio stream stopped", .app) }
        if let o = old, o.radioDialHz != s.radioDialHz, let hz = s.radioDialHz { note("Dial \(hz) Hz", .app) }
        if old?.txKeyed != true && s.txKeyed { note("Transmitting at \(s.radioDialHz.map(String.init) ?? "unknown") Hz", .warning) }
        if old?.txKeyed == true && !s.txKeyed { note("Transmission ended", .app) }
        if old?.txFault == nil, let f = s.txFault { note("Safety trip (\(f)): transmit locked out until restart", .error) }
        if let r = s.txRefused, r != old?.txRefused { flash("TX refused: \(r)") }
    }

    private func updateRates(_ s: EngineStatus) {
        if let p = prevCounters, s.uptimeS > p.uptime {
            let dt = s.uptimeS - p.uptime
            rxBps = Double(s.inputSamples &- p.input) / dt
            txBps = Double(s.txSentBytes &- p.sent) / dt
        }
        prevCounters = (s.uptimeS, s.inputSamples, s.txSentBytes)
        queueHistory.append(Double(s.queue) / 48); if queueHistory.count > 90 { queueHistory.removeFirst() }
        trimHistory.append(Double(s.rateTrimPpm)); if trimHistory.count > 90 { trimHistory.removeFirst() }
    }

    func note(_ text: String, _ kind: LogLine.Kind) {
        lineID += 1
        log.append(LogLine(id: lineID, time: Date(), text: text, kind: kind))
        if log.count > 3000 { log.removeFirst(log.count - 3000) }
    }

    private func add(_ d: Decode) {
        decodes.append(d)
        if decodes.count > 600 { decodes.removeFirst(decodes.count - 600) }
        if let s = d.sender {
            var st = stations[s.call] ?? Station(call: s.call, grid: nil, snr: d.snr, df: d.df, mode: d.mode, last: d.received, count: 0)
            st.grid = s.grid ?? st.grid; st.snr = d.snr; st.df = d.df; st.mode = d.mode; st.last = d.received; st.count += 1
            stations[s.call] = st
        }
        let cutoff = Date().addingTimeInterval(-30 * 60)
        if stations.count > 300 { stations = stations.filter { $0.value.last > cutoff } }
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

    // MARK: spectrum and waterfall

    static let paletteNames = ["Classic", "Ocean", "Ember", "Gray"]
    private static let paletteStops: [[(Double, Double, Double)]] = [
        [(0.02, 0.03, 0.14), (0.04, 0.10, 0.42), (0.05, 0.30, 0.85), (0.10, 0.78, 0.95), (0.35, 0.95, 0.40), (1.0, 0.92, 0.20), (1.0, 0.42, 0.10), (1, 1, 1)],
        [(0.01, 0.02, 0.08), (0.05, 0.10, 0.35), (0.10, 0.30, 0.60), (0.15, 0.60, 0.70), (0.45, 0.85, 0.75), (0.90, 0.98, 0.85), (1, 1, 1)],
        [(0.02, 0.0, 0.02), (0.25, 0.02, 0.20), (0.55, 0.05, 0.15), (0.85, 0.25, 0.05), (1.0, 0.60, 0.10), (1.0, 0.92, 0.50), (1, 1, 1)],
        [(0, 0, 0), (1, 1, 1)],
    ]
    private static let palettes: [[(UInt8, UInt8, UInt8)]] = paletteStops.map { stops in
        (0..<256).map { i in
            let t = Double(i) / 255 * Double(stops.count - 1)
            let k = min(Int(t), stops.count - 2); let f = t - Double(k)
            let a = stops[k], b = stops[k + 1]
            func c(_ x: Double, _ y: Double) -> UInt8 { UInt8(max(0, min(255, (x + (y - x) * f) * 255))) }
            return (c(a.0, b.0), c(a.1, b.1), c(a.2, b.2))
        }
    }
    static func gradient(_ index: Int) -> Gradient {
        Gradient(colors: paletteStops[max(0, min(index, paletteStops.count - 1))].map { Color(red: $0.0, green: $0.1, blue: $0.2) })
    }

    private func addSpectrum(_ bytes: [UInt8]) {
        let db = bytes.map { Double($0) / 2 - 120 }
        // Display trace: exponential average over time, then moving average across bins.
        if avg.count != db.count { avg = db } else { let a = max(0, min(0.95, averaging)); for i in 0..<db.count { avg[i] = avg[i] * a + db[i] * (1 - a) } }
        let w = max(1, Int(smoothing.rounded()))
        var smooth = avg
        if w > 1 {
            for i in 0..<avg.count {
                let lo = max(0, i - w / 2), hi = min(avg.count - 1, i + w / 2)
                var sum = 0.0; for j in lo...hi { sum += avg[j] }
                smooth[i] = sum / Double(hi - lo + 1)
            }
        }
        trace = smooth
        if peakHold { peak = peak.count == smooth.count ? zip(peak, smooth).map { max($0 - 0.3, $1) } : smooth }
        if autoScale {
            let median = db.sorted()[db.count / 2]
            let lo = max(-130, floor((median - 10) / 10) * 10)
            levels = (lo, lo + specRange)
        } else {
            levels = (specRef - specRange, specRef)
        }
        // Waterfall: one line per 1, 3 or 6 spectra (~0.2, 0.6 or 1.2 s), keeping each bin's maximum.
        let every = [1, 3, 6][max(0, min(speed, 2))]
        if accum.count != db.count { accum = db; accumCount = 0 } else { for i in 0..<db.count { accum[i] = max(accum[i], db[i]) } }
        accumCount += 1
        if accumCount >= every {
            rows.insert(accum, at: 0); rowTimes.insert(Date(), at: 0)
            if rows.count > Engine.rowsShown { rows.removeLast(rows.count - Engine.rowsShown); rowTimes.removeLast(rowTimes.count - Engine.rowsShown) }
            accum = []; accumCount = 0
            render()
        }
    }

    func render() {
        guard !loading else { return }
        let w = Engine.bins, h = Engine.rowsShown
        let pal = Engine.palettes[max(0, min(palette, Engine.palettes.count - 1))]
        let lo = levels.lo, span = max(10, levels.hi - levels.lo)
        let c = contrast, b = brightness
        var px = [UInt8](repeating: 0, count: w * h * 4)
        let empty = pal[0]
        for y in 0..<h {
            let row: [Double]? = y < rows.count ? rows[y] : nil
            for x in 0..<w {
                var color = empty
                if let row = row {
                    let t = ((row[x] - lo) / span - 0.5) * c + 0.5 + b
                    color = pal[Int(max(0, min(1, t)) * 255)]
                }
                let o = (y * w + x) * 4
                px[o] = color.0; px[o + 1] = color.1; px[o + 2] = color.2; px[o + 3] = 255
            }
        }
        guard let provider = CGDataProvider(data: Data(px) as CFData) else { return }
        waterfall = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }

    /// Strongest signal in the FT8 passband (200-3000 Hz) above the median noise floor, in dB.
    var signalOverNoise: (peak: Double, floor: Double)? {
        guard trace.count == Engine.bins else { return nil }
        let floor = trace.sorted()[trace.count / 2]
        let a = Int(200 / Engine.spanHz * Double(Engine.bins)), b = Int(3000 / Engine.spanHz * Double(Engine.bins))
        let peak = trace[a..<b].max() ?? floor
        return (peak - floor, floor)
    }

    // MARK: serial devices, capture and replay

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

    func chooseCapture() {
        let panel = NSSavePanel()
        panel.title = "Capture raw RX stream"
        panel.nameFieldStringValue = "trusdx-\(Int(Date().timeIntervalSince1970)).bin"
        panel.allowedContentTypes = [.data]
        if panel.runModal() == .OK, let url = panel.url {
            if FileManager.default.fileExists(atPath: url.path) { flash("That file exists; captures never overwrite"); return }
            captureURL = url; captureEnabled = true
        }
    }

    func openReplay() {
        let open = NSOpenPanel()
        open.title = "Open a raw capture"; open.allowsMultipleSelection = false; open.canChooseDirectories = false
        guard open.runModal() == .OK, let src = open.url else { return }
        let save = NSSavePanel()
        save.title = "Save decoded audio"; save.allowedContentTypes = [.wav]
        save.nameFieldStringValue = src.deletingPathExtension().lastPathComponent + ".wav"
        guard save.runModal() == .OK, let wav = save.url else { return }
        if FileManager.default.fileExists(atPath: wav.path) { try? FileManager.default.removeItem(at: wav) }   // user confirmed replace
        replay(capture: src, wav: wav)
    }

    func replay(capture: URL, wav: URL) {
        guard !replayRunning else { return }
        let p = Process(); let out = Pipe()
        p.executableURL = engineURL
        p.arguments = ["--replay", capture.path, wav.path, String(rxRate)] + (strict ? [] : ["--legacy"])
        p.standardOutput = out; p.standardError = out
        replayRunning = true
        note("Replay: \(capture.lastPathComponent) → \(wav.lastPathComponent)", .app)
        p.terminationHandler = { [weak self] finished in
            let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            DispatchQueue.main.async {
                guard let self = self else { return }
                for l in text.split(separator: "\n") { self.note(String(l), .info) }
                let ok = finished.terminationStatus == 0
                self.note(ok ? "Replay finished: \(wav.path)" : "Replay failed (\(finished.terminationStatus))", ok ? .app : .error)
                self.replayRunning = false
            }
        }
        do { try p.run() } catch { replayRunning = false; note("Replay failed: \(error.localizedDescription)", .error) }
    }

    // MARK: logbook

    private var logbookURL: URL {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("truSDX", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent(snapshot ? "logbook-snapshot.json" : "logbook.json")
    }
    private func loadQsos() {
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .secondsSince1970
        if let data = try? Data(contentsOf: logbookURL), let list = try? dec.decode([QSO].self, from: data) { qsos = list }
    }
    private func saveQsos() {
        let enc = JSONEncoder(); enc.dateEncodingStrategy = .secondsSince1970
        if let data = try? enc.encode(qsos) { try? data.write(to: logbookURL, options: .atomic) }
    }
    func resetLogbookForSnapshot() { qsos = []; try? FileManager.default.removeItem(at: logbookURL) }
    private func logQso(_ m: QsoMsg) {
        let off = m.timeOff.map { Date(timeIntervalSince1970: $0) } ?? Date()
        let q = QSO(timeOn: m.timeOn.map { Date(timeIntervalSince1970: $0) } ?? off, timeOff: off, call: m.dxCall, grid: m.dxGrid, freqHz: m.freqHz,
                    mode: m.mode, rstSent: m.rstSent, rstRcvd: m.rstRcvd, txPower: m.txPower, name: m.name, comments: m.comments,
                    myCall: m.myCall.isEmpty ? myCall : m.myCall, myGrid: m.myGrid.isEmpty ? myGrid : m.myGrid)
        qsos.insert(q, at: 0); saveQsos()
        note("QSO logged: \(q.call) \(q.mode) \(Band.of(q.freqHz)?.name ?? "")", .app)
    }
    func deleteQso(_ q: QSO) { qsos.removeAll { $0.id == q.id }; saveQsos() }

    func adif() -> String {
        func f(_ tag: String, _ v: String) -> String { v.isEmpty ? "" : "<\(tag):\(v.utf8.count)>\(v) " }
        let date = DateFormatter(); date.dateFormat = "yyyyMMdd"; date.timeZone = TimeZone(identifier: "UTC")
        let time = DateFormatter(); time.dateFormat = "HHmmss"; time.timeZone = TimeZone(identifier: "UTC")
        var out = "truSDX Digital Radio Engine \(Engine.version) logbook export\n<ADIF_VER:5>3.1.4 <PROGRAMID:6>truSDX <EOH>\n"
        for q in qsos.reversed() {
            var mode = q.mode, sub = ""
            if ["FT4", "JS8", "FST4", "Q65"].contains(q.mode) { mode = "MFSK"; sub = q.mode }
            out += f("CALL", q.call) + f("GRIDSQUARE", q.grid) + f("MODE", mode) + f("SUBMODE", sub)
            out += f("QSO_DATE", date.string(from: q.timeOn)) + f("TIME_ON", time.string(from: q.timeOn))
            out += f("QSO_DATE_OFF", date.string(from: q.timeOff)) + f("TIME_OFF", time.string(from: q.timeOff))
            out += f("FREQ", String(format: "%.6f", Double(q.freqHz) / 1e6)) + f("BAND", Band.of(q.freqHz)?.name.uppercased() ?? "")
            out += f("RST_SENT", q.rstSent) + f("RST_RCVD", q.rstRcvd) + f("TX_PWR", q.txPower) + f("NAME", q.name) + f("COMMENT", q.comments)
            out += f("STATION_CALLSIGN", q.myCall) + f("MY_GRIDSQUARE", q.myGrid) + "<EOR>\n"
        }
        return out
    }
    func exportAdif() {
        let panel = NSSavePanel()
        panel.title = "Export ADIF"; panel.nameFieldStringValue = "truSDX-log.adi"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try adif().write(to: url, atomically: true, encoding: .utf8); flash("Exported \(qsos.count) QSOs") } catch { flash("Export failed: \(error.localizedDescription)") }
    }
}
