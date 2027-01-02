import SwiftUI
import AppKit
import UniformTypeIdentifiers
import Observation

// MARK: - Engine messages (one JSON line each, see rust-engine/src/main.rs and wsjtx.rs)

struct EngineStatus: Decodable {
    var uptimeS: Double
    var simulated: Bool
    var kiwi: String?
    var kiwiError: String?
    var kiwiEnded: Bool?     // it will not be tried again by itself
    var wfError: String?
    // Packet modem / KISS TNC (engine 0.7)
    var kissPort: Int?
    var kissClients: Int?
    var packetRx: Int?
    var packetTx: Int?
    var packetDropped: Int?
    var packetBusy: Bool?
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
    var reconnects: Int
    var reconnecting: Bool
    var monitor: Bool
    var tciLoops: UInt64?
    var tciText: UInt64?
    var tciBinary: UInt64?
    // nG health checks (engine 0.5)
    var firmware: String?
    var firmwareTxBlock: String?
    var rxRestarts: UInt64?
    var radioUpS: UInt64?
    var warmingUp: Bool?
    var driftHzMin: Double?
    var driftN: Int?
    var txPitchHz: Double?
    var txPitchMaxHz: Double?
    var txClipPct: Double?
    var txWarnings: [String]?
    var radioRefused: String?
    var port: String?
    var driverWarning: String?
    var volume: Int?
    var agc: Int?
    var rigctldPort: Int?
    var rigctldClients: Int?
    // Tuner tab (engine 0.6): the radio's mode as reported (USB, LSB, CW, FM, AM), a mode change awaiting the
    // radio's answer, and whether the Tuner has the radio (transmit locked).
    var radioMode: String?
    var modeUnconfirmed: Bool?
    var tuner: Bool?
    // Voice from the Tuner (engine 0.6): armed, on the air, and why voice would be refused on this dial/mode.
    var phone: Bool?
    var phoneKeyed: Bool?
    var phoneBlock: String?
    // Emergency fast start: the radio's USB serial, and whether nG is trusted from an earlier session (unconfirmed).
    var portSerial: String?
    var fwTrusted: Bool?
    // Sound-device link (engine 0.7): BierWave TX audio is being captured, and a Hamlib PTT over is on the air.
    var dataLink: Bool?
    var dataKeyed: Bool?
}

struct ClockMsg: Decodable { var server: String; var ok: Bool; var offsetMs: Double?; var rttMs: Double?; var error: String?; var answered: Int?; var asked: Int? }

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
    var qrzLogId: String? = nil
    var lotwSent: Bool? = nil
    /// Receive recording made during the contact (a WAV file on this Mac) and what the transcriber heard.
    var recording: String? = nil
    var transcript: String? = nil
    var qth: String? = nil
    var qthText: String { get { qth ?? "" } set { qth = newValue.isEmpty ? nil : newValue } }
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

/// Label blocks for the band map: well-known activity on each band. `dial` is the USB dial that puts the activity
/// in the passband; `mode` is set when the block is one of the app's modes, so clicking it also selects that mode.
struct BandMarker: Identifiable {
    var id: String { label + String(hz) }
    let label: String
    let hz: UInt64        // where it is drawn
    let dial: UInt64      // where clicking tunes
    let mode: String?
    let kind: Kind
    enum Kind { case digital, beacon, image }
    static func on(_ band: Band) -> [BandMarker] {
        var out: [BandMarker] = []
        for m in Modes.plans { if let hz = Modes.dials[m]?[band.name] { out.append(BandMarker(label: m, hz: hz, dial: hz, mode: m, kind: .digital)) } }
        let psk: [String: UInt64] = ["80m": 3_580_000, "40m": 7_070_000, "30m": 10_142_000, "20m": 14_070_000, "17m": 18_100_000, "15m": 21_070_000, "12m": 24_920_000, "10m": 28_120_000]
        if let hz = psk[band.name] { out.append(BandMarker(label: "PSK31", hz: hz, dial: hz, mode: nil, kind: .digital)) }
        // NCDXF/IARU International Beacon Project: 18 stations take turns, 10 s each, on these five frequencies.
        let ibp: [String: UInt64] = ["20m": 14_100_000, "17m": 18_110_000, "15m": 21_150_000, "12m": 24_930_000, "10m": 28_200_000]
        if let hz = ibp[band.name] { out.append(BandMarker(label: "IBP beacons", hz: hz, dial: hz - 1_000, mode: nil, kind: .beacon)) }
        let sstv: [String: UInt64] = ["80m": 3_845_000, "40m": 7_171_000, "20m": 14_230_000, "15m": 21_340_000, "10m": 28_680_000]
        if let hz = sstv[band.name] { out.append(BandMarker(label: "SSTV", hz: hz, dial: hz, mode: nil, kind: .image)) }
        return out.sorted { $0.hz < $1.hz }
    }
}

enum Phase { case stopped, starting, running, stopping }
enum TxMode: String { case segments, anyFrequency }

/// A KiwiSDR used as a receive-only test source in place of the radio.
struct KiwiSite: Codable, Identifiable, Hashable {
    var id: String { address }
    var name: String
    var address: String      // host or host:port
    var password: String = ""
}
/// US licence class; the engine enforces its HF data segments (47 CFR 97.301, 97.305(c), ITU Region 2).
enum LicenseClass: String, CaseIterable, Identifiable {
    case technician, general, extra
    var id: String { rawValue }
    var name: String { switch self { case .technician: "Technician"; case .general: "General"; case .extra: "Amateur Extra" } }
    var short: String { switch self { case .technician: "Technician"; case .general: "General"; case .extra: "Extra" } }
    /// HF data segments in Hz; mirrors the engine's tables in tx.rs (the engine is what actually enforces them).
    var segments: [(UInt64, UInt64)] {
        switch self {
        case .extra: [(1_800_000, 2_000_000), (3_500_000, 3_600_000), (7_000_000, 7_125_000), (10_100_000, 10_150_000), (14_000_000, 14_150_000),
                      (18_068_000, 18_110_000), (21_000_000, 21_200_000), (24_890_000, 24_930_000), (28_000_000, 28_300_000)]
        case .general: [(1_800_000, 2_000_000), (3_525_000, 3_600_000), (7_025_000, 7_125_000), (10_100_000, 10_150_000), (14_025_000, 14_150_000),
                        (18_068_000, 18_110_000), (21_025_000, 21_200_000), (24_890_000, 24_930_000), (28_000_000, 28_300_000)]
        case .technician: [(28_000_000, 28_300_000)]
        }
    }
    /// Where FT8/FT4/WSPR/JS8 may be sent, as shown to the operator. Must match the engine's tables in tx.rs.
    var segmentsText: String {
        switch self {
        case .extra: "160 m 1.800–2.000 · 80 m 3.500–3.600 · 40 m 7.000–7.125 · 30 m 10.100–10.150 · 20 m 14.000–14.150 · 17 m 18.068–18.110 · 15 m 21.000–21.200 · 12 m 24.890–24.930 · 10 m 28.000–28.300 MHz."
        case .general: "160 m 1.800–2.000 · 80 m 3.525–3.600 · 40 m 7.025–7.125 · 30 m 10.100–10.150 · 20 m 14.025–14.150 · 17 m 18.068–18.110 · 15 m 21.025–21.200 · 12 m 24.890–24.930 · 10 m 28.000–28.300 MHz. The bottom 25 kHz of 80, 40, 20 and 15 m are Extra only (DX expeditions often call there)."
        case .technician: "10 m 28.000–28.300 MHz only. On HF, Technicians may send data only on 10 m (80, 40 and 15 m are CW only). Upgrading to General opens every HF band."
        }
    }
}
enum Tab: String, CaseIterable, Identifiable {
    case operate = "Operate", cw = "CW Messenger", tuner = "Tuner", logbook = "Logbook", map = "Map", tools = "Tools", settings = "Settings"
    var id: Tab { self }
    var icon: String {
        switch self {
        case .operate: return "antenna.radiowaves.left.and.right"
        case .cw: return "ellipsis.message"
        case .tuner: return "dial.medium"
        case .logbook: return "book.closed"
        case .map: return "globe.americas"
        case .tools: return "wrench.and.screwdriver"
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

@Observable
final class Engine {
    static let shared = Engine()
    static let bins = 512
    static let rowsShown = 300
    static let spanHz = 3906.25
    static let version = "0.8.0"

    // Persisted settings
    var simulate: Bool { didSet { save() } }
    /// Receive from a KiwiSDR instead of the radio (receive only).
    var useKiwi: Bool { didSet { save() } }
    var kiwis: [KiwiSite] { didSet { save() } }
    var kiwiSelected: String { didSet { save(); if kiwiSelected != oldValue { switchKiwiLive() } } }
    var port: String { didSet { save() } }
    var dialHz: Int { didSet { save() } }
    var rxRate: Int { didSet { save() } }
    var strict: Bool { didSet { save() } }
    var listenPort: Int { didSet { save() } }
    var txEnabled: Bool { didSet { save() } }
    var txMode: TxMode { didSet { save() } }
    var license: LicenseClass { didSet { save() } }
    var maxTx: Int { didSet { save() } }
    var wsjtxEnabled: Bool { didSet { save() } }
    var wsjtxPort: Int { didSet { save() } }
    var myCall: String { didSet { save() } }
    var myGrid: String { didSet { save() } }
    var macros: [String] { didSet { save() } }
    // Display settings (persisted)
    var specRange: Double { didSet { save(); render() } }
    var specRef: Double { didSet { save(); render() } }
    var autoScale: Bool { didSet { save(); render() } }
    var averaging: Double { didSet { save() } }
    var smoothing: Double { didSet { save() } }
    var peakHold: Bool { didSet { save(); peak = [] } }
    var signalLabels: Bool { didSet { save() } }
    var palette: Int { didSet { save(); render() } }
    var speed: Int { didSet { save() } }
    var contrast: Double { didSet { save(); render() } }
    var brightness: Double { didSet { save(); render() } }
    var plan: String { didSet { save() } }
    var viewMode: Int { didSet { save() } }   // 0 spectrum, 1 waterfall, 2 combined
    var monitorOn: Bool { didSet { save(); applyMonitor() } }
    var monitorVolume: Double { didSet { save(); monitor.volume = Float(monitorVolume) } }
    var notifyCalls: Bool { didSet { save(); if notifyCalls && !loading { Notify.authorize() } } }
    var pskEnabled: Bool { didSet { save(); if pskEnabled { refreshSpots() } } }
    var solarEnabled: Bool { didSet { save(); if solarEnabled { refreshSolar() } } }
    var lookupEnabled: Bool { didSet { save() } }
    var qrzAuto: Bool { didSet { save() } }
    var fieldMode: Int { didSet { save(); applyFieldMode() } }   // 0 auto (on battery), 1 on, 2 off
    var timeServer: String { didSet { save() } }
    var rigctldEnabled: Bool { didSet { save() } }
    var rigctldPort: Int { didSet { save() } }
    /// Receive AGC (0 off, 1 on, 2 DIGI) and volume (0-31) chosen in the app; -1 leaves the radio's own setting.
    var agcMode: Int { didSet { save() } }
    var rxVolume: Int { didSet { save() } }

    // Session state
    /// The expert Tuner tab takes the radio and keeps it, frequency and mode, while you look at the Logbook, Map,
    /// Tools or Settings. Only Operate (WSJT-X) hands it back: WSJT-X transmits on its own dial in USB, so the radio
    /// must be back there, in USB, before WSJT-X may key it.
    var tab: Tab = .operate {
        didSet {
            guard tab != oldValue else { return }
            if tab == .tuner { tuner.enter() }
            else if tab == .operate { tuner.exit() }
            else if oldValue == .tuner { tuner.leaveTab() }
            if oldValue == .cw { cw.leave() } else if tab == .cw { cw.enter() }
        }
    }
    @ObservationIgnored let tuner = Tuner()
    var phase: Phase = .stopped
    var status: EngineStatus?
    var stale = false
    var exitNote = "Engine stopped"
    var log: [LogLine] = []
    var ports: [String] = []
    var captureURL: URL?
    var captureEnabled = false
    var replayRunning = false
    var waterfall: CGImage?
    var trace: [Double] = []
    var peak: [Double] = []
    var levels: (lo: Double, hi: Double) = (-120, -40)
    var rowTimes: [Date] = []
    var wsjtx: WsjtxStatus?
    var wsjtxHeard: Date?
    var wsjtxVersion = ""
    var decodes: [Decode] = []
    var stations: [String: Station] = [:]
    var qsos: [QSO] = []
    var cpu: Double?
    var memMB: Double?
    var appMemMB: Double?
    var rxBps: Double = 0
    var txBps: Double = 0
    var queueHistory: [Double] = []
    var trimHistory: [Double] = []
    var toast: String?
    var message = ""
    var selected: UUID?
    // View-local UI state kept here rather than in SwiftUI @State: the Command Line Tools SDK lacks the SwiftUI
    // macro plugin that @State needs, and keeping it here lets the app build without the full Xcode.
    var freqEditing = false
    var freqEntry = ""
    var tuneStep: UInt64 = 100
    var activityTab = 0
    var stationEditing = false
    var bandMapHoverHz: UInt64?
    var bandMapRows = 2
    var macroDraft = ""
    var kiwiDraftAddress = ""
    var kiwiDraftName = ""
    var kiwiDraftPassword = ""
    var qrzDraft = ""
    var confirmAnyFrequency = false
    var spots: [Spot] = []
    var spotsUpdated: Date?
    var spotsError: String?
    var solar: Solar?
    var clockOffsetMs: Double?
    var clockError: String?
    var clockChecked: Date?
    var lookups: [String: CallInfo] = [:]
    var onBattery = false
    var uploading = false
    @ObservationIgnored let monitor = Monitor()
    @ObservationIgnored let soundLink = SoundLink()
    /// Sound-device link to the BierWave RX/TX devices, for JS8Call and other sound-card programs.
    var soundLinkOn = UserDefaults.standard.bool(forKey: "soundLinkOn") {
        didSet { UserDefaults.standard.set(soundLinkOn, forKey: "soundLinkOn"); if soundLinkOn != oldValue { applySoundLink() } }
    }
    var soundLinkNote = ""
    var soundLinkLevel: Float = 0
    /// Seconds of receive audio delivered into BierWave RX since the link started.
    var soundLinkSeconds = 0
    /// Built-in packet modem and KISS TNC (Reticulum, APRS): applies at the next engine start.
    var packetEnabled = UserDefaults.standard.object(forKey: "packetEnabled") as? Bool ?? true {
        didSet { UserDefaults.standard.set(packetEnabled, forKey: "packetEnabled") }
    }
    var kissPort = UserDefaults.standard.object(forKey: "kissPort") as? Int ?? 8001 {
        didSet { UserDefaults.standard.set(kissPort, forKey: "kissPort") }
    }
    var driverInstalled = SoundLink.installed
    /// Manual logging, lookups, recording, transcription and CW (Station.swift). Observable on its own.
    @ObservationIgnored let desk = LogDesk()
    /// The CW Messenger tab (CW.swift). Observable on its own.
    @ObservationIgnored let cw = CwDesk()
    @ObservationIgnored private var notified: [String: Date] = [:]
    @ObservationIgnored private var lookupPending: Set<String> = []
    @ObservationIgnored private var wfContext: CGContext?
    @ObservationIgnored var rawStatus = ""
    @ObservationIgnored var snapshot = false

    @ObservationIgnored private var process: Process?
    @ObservationIgnored private var input: Pipe?
    @ObservationIgnored private var pending = Data()
    @ObservationIgnored private var pendingErr = Data()
    @ObservationIgnored private var lastStatus: TimeInterval?
    @ObservationIgnored private var prevCounters: (uptime: Double, input: UInt64, sent: UInt64)?
    @ObservationIgnored private var activity: NSObjectProtocol?
    @ObservationIgnored private var rows: [[Double]] = []
    @ObservationIgnored private var accum: [Double] = []
    @ObservationIgnored private var accumCount = 0
    @ObservationIgnored private var avg: [Double] = []
    @ObservationIgnored private var lineID = 0
    @ObservationIgnored private var exitWaiters: [() -> Void] = []
    @ObservationIgnored private var timers: [Timer] = []
    @ObservationIgnored private var loading = true
    @ObservationIgnored private let defaults = UserDefaults.standard

    private init() {
        Engine.migrateFromAirwave()
        let d = UserDefaults.standard
        func b(_ k: String, _ v: Bool) -> Bool { d.object(forKey: k) as? Bool ?? v }
        func i(_ k: String, _ v: Int) -> Int { d.object(forKey: k) as? Int ?? v }
        func f(_ k: String, _ v: Double) -> Double { d.object(forKey: k) as? Double ?? v }
        simulate = b("simulate", true); useKiwi = b("useKiwi", false); kiwiSelected = d.string(forKey: "kiwiSelected") ?? ""
        kiwis = (d.data(forKey: "kiwis")).flatMap { try? JSONDecoder().decode([KiwiSite].self, from: $0) } ?? []; port = { let p = d.string(forKey: "port") ?? ""; return p.isEmpty ? "auto" : p }()
        dialHz = i("dialHz", 14_074_000); rxRate = i("rxRate", 7812); strict = true; listenPort = i("listenPort", 50001)
        txEnabled = b("txEnabled", false); txMode = TxMode(rawValue: d.string(forKey: "txMode") ?? "") ?? .segments; license = LicenseClass(rawValue: d.string(forKey: "license") ?? "") ?? .extra; maxTx = i("maxTx", 150)
        wsjtxEnabled = b("wsjtxEnabled", true); wsjtxPort = i("wsjtxPort", 2237)
        myCall = d.string(forKey: "myCall") ?? ""; myGrid = d.string(forKey: "myGrid") ?? ""
        macros = d.stringArray(forKey: "macros") ?? ["CQ {MYCALL} {MYGRID}", "{DXCALL} {MYCALL} {MYGRID}", "{DXCALL} {MYCALL} RR73", "{DXCALL} {MYCALL} 73", "TNX 73 GL"]
        specRange = f("specRange", 80); specRef = f("specRef", -40); autoScale = b("autoScale", true)
        averaging = f("averaging", 0.5); smoothing = f("smoothing", 1); peakHold = b("peakHold", false); signalLabels = b("signalLabels", true)
        palette = i("palette", 0); speed = i("speed", 1); contrast = f("contrast", 1); brightness = f("brightness", 0)
        plan = d.string(forKey: "plan") ?? "FT8"
        viewMode = i("viewMode", 2); monitorOn = b("monitorOn", false); monitorVolume = f("monitorVolume", 0.6)
        notifyCalls = b("notifyCalls", true); pskEnabled = b("pskEnabled", true); solarEnabled = b("solarEnabled", true)
        lookupEnabled = b("lookupEnabled", true); qrzAuto = b("qrzAuto", false); fieldMode = i("fieldMode", 0)
        // Open NTP Pool by default; earlier builds defaulted to Apple's server, so move those over too.
        timeServer = { let t = d.string(forKey: "timeServer") ?? ""; return t.isEmpty || t == "time.apple.com" ? "pool.ntp.org" : t }()
        rigctldEnabled = b("rigctldEnabled", true); rigctldPort = i("rigctldPort", 4532)
        agcMode = i("agcMode", -1); rxVolume = i("rxVolume", -1)
        loading = false
        onBattery = Power.onBattery
        loadQsos()
        timers.append(Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.tick() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in self?.sampleProcess() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 300, repeats: true) { [weak self] _ in self?.refreshSpots() })     // PSK Reporter's limit
        timers.append(Timer.scheduledTimer(withTimeInterval: 1800, repeats: true) { [weak self] _ in self?.refreshSolar() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 900, repeats: true) { [weak self] _ in self?.checkClock() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { [weak self] _ in self?.powerTick() })
        timers.append(Timer.scheduledTimer(withTimeInterval: 600, repeats: true) { [weak self] _ in self?.healthNote() })
        if notifyCalls { Notify.authorize() }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in self?.refreshSolar(); self?.refreshSpots() }
        tuner.e = self; desk.e = self; cw.e = self
    }

    private func save() {
        guard !snapshot, !loading else { return }
        let d = defaults
        d.set(simulate, forKey: "simulate"); d.set(useKiwi, forKey: "useKiwi"); d.set(kiwiSelected, forKey: "kiwiSelected")
        if let k = try? JSONEncoder().encode(kiwis) { d.set(k, forKey: "kiwis") }
        d.set(port, forKey: "port"); d.set(dialHz, forKey: "dialHz"); d.set(rxRate, forKey: "rxRate")
        d.set(strict, forKey: "strict"); d.set(listenPort, forKey: "listenPort"); d.set(txEnabled, forKey: "txEnabled")
        d.set(txMode.rawValue, forKey: "txMode"); d.set(license.rawValue, forKey: "license"); d.set(maxTx, forKey: "maxTx"); d.set(wsjtxEnabled, forKey: "wsjtxEnabled")
        d.set(wsjtxPort, forKey: "wsjtxPort"); d.set(myCall, forKey: "myCall"); d.set(myGrid, forKey: "myGrid"); d.set(macros, forKey: "macros")
        d.set(specRange, forKey: "specRange"); d.set(specRef, forKey: "specRef"); d.set(autoScale, forKey: "autoScale")
        d.set(averaging, forKey: "averaging"); d.set(smoothing, forKey: "smoothing"); d.set(peakHold, forKey: "peakHold")
        d.set(signalLabels, forKey: "signalLabels"); d.set(palette, forKey: "palette"); d.set(speed, forKey: "speed")
        d.set(contrast, forKey: "contrast"); d.set(brightness, forKey: "brightness"); d.set(plan, forKey: "plan")
        d.set(viewMode, forKey: "viewMode"); d.set(monitorOn, forKey: "monitorOn"); d.set(monitorVolume, forKey: "monitorVolume")
        d.set(notifyCalls, forKey: "notifyCalls"); d.set(pskEnabled, forKey: "pskEnabled"); d.set(solarEnabled, forKey: "solarEnabled")
        d.set(lookupEnabled, forKey: "lookupEnabled"); d.set(qrzAuto, forKey: "qrzAuto"); d.set(fieldMode, forKey: "fieldMode")
        d.set(timeServer, forKey: "timeServer")
        d.set(rigctldEnabled, forKey: "rigctldEnabled"); d.set(rigctldPort, forKey: "rigctldPort"); d.set(agcMode, forKey: "agcMode"); d.set(rxVolume, forKey: "rxVolume")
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
        return !txEnabled ? "receive_only" : (txMode == .anyFrequency ? "any_frequency" : license.rawValue)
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
        case .stopped: return "BierWave · Off"
        case .starting: return "BierWave · …"
        case .stopping: return "BierWave · Stopping"
        case .running:
            if transmitting { return "BierWave · TX" }
            if lockedOut { return "BierWave · LOCK" }
            if tuner.active { return receiving ? "BierWave · Tuner" : "BierWave · ?" }
            return receiving ? "BierWave · RX" : "BierWave · ?"
        }
    }
    var validationError: String? {
        if !(100_000...60_000_000).contains(dialHz) { return "Dial frequency must be 100 kHz to 60 MHz" }
        if !(7000...9000).contains(rxRate) { return "RX sample rate must be 7000 to 9000 Hz" }
        if !(1...65535).contains(listenPort) { return "TCI port must be 1 to 65535" }
        if wsjtxEnabled && (!(1...65535).contains(wsjtxPort) || wsjtxPort == listenPort) { return "WSJT-X UDP port must be 1 to 65535 and differ from TCI" }
        if useKiwi && kiwi == nil { return "Choose a KiwiSDR in Settings" }
        if !useKiwi && !simulate && port.isEmpty { return "Choose the radio's serial device in Settings" }
        if rigctldEnabled && (!(1...65535).contains(rigctldPort) || rigctldPort == listenPort || (wsjtxEnabled && rigctldPort == wsjtxPort)) { return "Hamlib port must be 1 to 65535 and differ from the TCI and WSJT-X ports" }
        if txEnabled && !(1...300).contains(maxTx) { return "Maximum transmission must be 1 to 300 s" }
        if captureEnabled && (simulate || useKiwi) { return "Capture records a physical radio" }
        if captureEnabled && captureURL == nil { return "Choose where to save the capture" }
        return nil
    }
    var kiwi: KiwiSite? { kiwis.first { $0.address == kiwiSelected } ?? kiwis.first }
    var sourceName: String { useKiwi ? "KiwiSDR \(kiwi?.name ?? "")" : (simulate ? "simulated radio" : port) }
    func addKiwi() {
        var addr = kiwiDraftAddress.trimmingCharacters(in: .whitespaces)
        for p in ["http://", "https://", "ws://"] where addr.lowercased().hasPrefix(p) { addr = String(addr.dropFirst(p.count)) }
        addr = String(addr.split(whereSeparator: { "/?#".contains($0) }).first ?? "")
        guard !addr.isEmpty, !addr.contains(" ") else { flash("Enter the KiwiSDR's address, like sdr.example.org:8073"); return }
        let name = kiwiDraftName.trimmingCharacters(in: .whitespaces)
        kiwis.removeAll { $0.address == addr }
        kiwis.append(KiwiSite(name: name.isEmpty ? addr : name, address: addr, password: kiwiDraftPassword))
        kiwiSelected = addr; kiwiDraftAddress = ""; kiwiDraftName = ""; kiwiDraftPassword = ""
    }
    /// A running KiwiSDR engine changes Kiwi in place, so Hamlib, TCI and WSJT-X UDP clients stay connected.
    func switchKiwiLive() {
        guard running, useKiwi, let k = kiwi, k.address == kiwiSelected else { return }
        send(k.password.isEmpty ? "KIWI \(k.address)" : "KIWI \(k.address) \(k.password)")
        note("Switching to KiwiSDR \(k.name)", .app)
        tuner.wide.clear()
    }
    /// Why the running KiwiSDR source is not receiving, in words for the person using it; nil while it works or is still connecting.
    var kiwiTrouble: (title: String, detail: String, ended: Bool)? {
        guard phase == .running, useKiwi, let err = status?.kiwiError else { return nil }
        let name = kiwi?.name ?? "The receiver", ended = status?.kiwiEnded == true
        let hungUp = err.contains("closed the connection")
        let why = hungUp ? "Receivers do this when they are busy, or limit how long one person listens." : "Reason: \(err)."
        return (hungUp ? "\(name) closed the connection" : "Can't receive from \(name)", why + (ended ? " Choose another receiver, or try this one later." : " BierWave will try again shortly."), ended)
    }
    func retryKiwi() { guard let k = kiwi else { return }; if kiwiSelected != k.address { kiwiSelected = k.address } else { switchKiwiLive() } }
    func removeKiwi(_ k: KiwiSite) { kiwis.removeAll { $0.address == k.address }; if kiwiSelected == k.address { kiwiSelected = kiwis.first?.address ?? "" } }
    var engineURL: URL { Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/bierwave-engine") }

    func arguments() -> [String] {
        var a = ["--app", "--listen", String(listenPort), "--dial-hz", String(dialHz), "--rx-rate", String(rxRate)]
        if wsjtxEnabled { a += ["--wsjtx-udp", String(wsjtxPort)] }
        if let k = kiwi, useKiwi {
            // A Kiwi is a receiver: no capture and no transmit arguments. It's told who is listening (your callsign).
            a += ["--kiwi", k.address, "--kiwi-user", myCall.trimmingCharacters(in: .whitespaces).uppercased()]
            if !k.password.isEmpty { a += ["--kiwi-password", k.password] }
            if rigctldEnabled { a += ["--rigctld", String(rigctldPort)] }
            if packetEnabled { a += ["--kiss", String(kissPort)] }
            return a
        }
        if simulate { a.append("--simulate") } else { a += ["--port", port] }
        if rigctldEnabled { a += ["--rigctld", String(rigctldPort)] }
        if packetEnabled { a += ["--kiss", String(kissPort)] }
        if captureEnabled, !simulate, let url = captureURL { a += ["--capture", url.path] }
        if txEnabled {
            a.append("--tx")
            a += txMode == .anyFrequency ? ["--allow-any-frequency"] : ["--license", license.rawValue]
            // In any-frequency (emergency) mode, the radio confirmed as nG before may transmit at once; the engine
            // still measures it and blocks if it is not what was trusted.
            if txMode == .anyFrequency, let serial = UserDefaults.standard.string(forKey: "confirmedNgSerial"), !serial.isEmpty {
                a += ["--trust-ng", serial]
            }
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
        // Separate pipes: the engine's machine lines (stdout) and its log (stderr) must never interleave mid-line.
        let p = Process(); let out = Pipe(); let err = Pipe(); let inp = Pipe()
        p.executableURL = engineURL
        p.arguments = arguments()
        p.standardOutput = out; p.standardError = err; p.standardInput = inp
        pending.removeAll(); pendingErr.removeAll(); lastStatus = nil; status = nil; stale = false; rawStatus = ""; prevCounters = nil
        rows.removeAll(); rowTimes.removeAll(); waterfall = nil; wfContext = nil; trace = []; peak = []; avg = []; accum = []; accumCount = 0
        queueHistory = []; trimHistory = []; rxBps = 0; txBps = 0
        out.fileHandleForReading.readabilityHandler = { [weak self, weak p] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            DispatchQueue.main.async { guard let self = self, let p = p, self.process === p else { return }; self.consume(data) }
        }
        err.fileHandleForReading.readabilityHandler = { [weak self, weak p] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            DispatchQueue.main.async { guard let self = self, let p = p, self.process === p else { return }; self.consume(data, stderr: true) }
        }
        p.terminationHandler = { [weak self] finished in
            DispatchQueue.main.async {
                guard let self = self, self.process === finished else { return }
                if !self.pending.isEmpty { self.consume(Data([10])) }
                if !self.pendingErr.isEmpty { self.consume(Data([10]), stderr: true) }
                self.process = nil; self.input = nil; self.phase = .stopped; self.status = nil; self.stale = false
                self.cpu = nil; self.memMB = nil; self.monitor.stop(); self.desk.engineStopped(); self.cw.engineStopped()
                self.endActivity()
                self.exitNote = "Engine stopped (exit \(finished.terminationStatus))"
                self.note(self.exitNote, .app)
                if self.captureEnabled { self.captureURL = nil; self.captureEnabled = false }   // a capture file is never reused
                let waiters = self.exitWaiters; self.exitWaiters = []
                waiters.forEach { $0() }
            }
        }
        do {
            note(txEnabled ? "Starting engine with transmit enabled (\(txMode == .anyFrequency ? "any frequency" : "\(license.name) data segments"))..."
                 : "Starting receive engine (\(sourceName))...", .app)
            if wsjtxEnabled { note("WSJT-X UDP listener on 127.0.0.1:\(wsjtxPort)", .app) }
            try p.run()
            process = p; input = inp; phase = .starting; exitNote = "Starting"
            beginActivity()
        } catch {
            out.fileHandleForReading.readabilityHandler = nil; err.fileHandleForReading.readabilityHandler = nil
            exitNote = "Launch failed: \(error.localizedDescription)"; note(exitNote, .error)
        }
    }

    func stop(then done: (() -> Void)? = nil) {
        tuner.stopAll()   // no scan or sweep may keep tuning a stopped (or restarting) engine
        guard let p = process else { done?(); return }
        if let done = done { exitWaiters.append(done) }
        guard phase != .stopping else { return }
        phase = .stopping; exitNote = "Stopping: returning the radio to receive"
        if p.isRunning { p.interrupt() }
    }

    func restart() { stop { [weak self] in self?.start() } }

    func send(_ line: String) {
        guard let h = input?.fileHandleForWriting else { flash("Start the engine first"); return }
        h.write(Data((line + "\n").utf8))
    }

    /// nG receive controls. Applied now if the engine runs, and again each time the radio connects (it forgets them on reset).
    /// Clear a safety lockout without restarting, once the engine sees the radio receiving again.
    func rearm() {
        guard running else { return }
        send("REARM")
        note("Re-arm requested: transmit unlocks if the radio is receiving", .app)
    }
    func setAGC(_ mode: Int) {
        agcMode = mode
        if running, mode >= 0 { send("AGC " + ["off", "on", "digi"][min(mode, 2)]) }
    }
    func setVolume(_ v: Int) {
        rxVolume = max(-1, min(31, v))
        if running, rxVolume >= 0 { send("VOLUME \(rxVolume)") }
    }
    private func applyRadioControls() {
        if tuner.active { send("TUNER on") }   // a reconnected or restarted engine starts without the Tuner
        if agcMode >= 0 { send("AGC " + ["off", "on", "digi"][min(agcMode, 2)]) }
        if rxVolume >= 0 { send("VOLUME \(rxVolume)") }
    }
    /// The radio's firmware as measured by the engine: nG, 2.00x, checking, or unknown.
    var firmware: String? { phase == .running ? status?.firmware : nil }
    /// Problems with the last (or current) transmission that the operator can fix.
    var txWarnings: [String] { phase == .running ? (status?.txWarnings ?? []) : [] }
    /// WSJT-X's TX offset is above what nG passes cleanly (about 2.1 kHz; FT8 is 50 Hz wide).
    var txOffsetTooHigh: Int? {
        guard wsjtxLive, let df = wsjtx?.txDf, df > 2000, ["FT8", "FT4", "JS8"].contains(wsjtx?.mode ?? "") else { return nil }
        return df
    }

    func tune(_ hz: UInt64) {
        guard (100_000...60_000_000).contains(hz) else { flash("Frequency out of range"); return }
        if running { send("TUNE \(hz)") } else { dialHz = Int(hz) }
    }
    func tune(marker m: BandMarker) {
        if let mode = m.mode { selectMode(mode, tuning: false) }
        tune(m.dial)
    }
    /// Pick a mode: remember it, tune to its usual frequency on this band, and switch WSJT-X to it (JS8 runs in JS8Call).
    func selectMode(_ m: String, tuning: Bool = true) {
        plan = m
        if tuning, let b = Band.of(dial), Modes.dials[m]?[b.name] != nil { tune(band: b) }
        if wsjtxLive, m != "JS8" { send("WSJTX_MODE \(m)") }
    }
    /// The mode really in use. With WSJT-X connected that is WSJT-X's mode; otherwise the mode whose usual frequency
    /// the radio is on. Nil when neither says (for example after tuning somewhere else).
    var activePlan: String? {
        if wsjtxLive, let m = wsjtx?.mode, Modes.plans.contains(m) { return m }
        guard let b = Band.of(dial) else { return nil }
        return Modes.plans.first { Modes.dials[$0]?[b.name] == dial }
    }
    /// Shown under the mode buttons when the radio is not on the usual frequency for the mode in use.
    var modeNote: String {
        guard let m = activePlan else { return "Not on a usual FT8, FT4, WSPR or JS8 frequency. Pick a mode to tune to it." }
        if let b = Band.of(dial), let hz = Modes.dials[m]?[b.name], hz != dial {
            return String(format: "%@ is usually on %.4f MHz on %@; the radio is on %.4f.", m, Double(hz) / 1e6, b.name, Double(dial) / 1e6)
        }
        return wsjtxLive ? "Mode follows WSJT-X. Picking one here switches WSJT-X too." : "Tunes to the \(m) frequency on this band."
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

    // MARK: plug and go

    /// A USB serial device that could be the radio is connected.
    var radioPlugged = false
    /// Connect by itself when the radio is plugged in (or is there when the app opens). Receiving only: nothing keys.
    var autoConnect = UserDefaults.standard.object(forKey: "autoConnect") as? Bool ?? true {
        didSet { UserDefaults.standard.set(autoConnect, forKey: "autoConnect") }
    }
    /// Acts once each time a device appears, so Stop stays stopped. The engine itself checks the USB chip and opens
    /// only a (tr)uSDX's CH340; any other adapter is left alone.
    private func watchForRadio() {
        guard !snapshot else { return }
        let here = ((try? FileManager.default.contentsOfDirectory(atPath: "/dev")) ?? []).contains { $0.hasPrefix("cu.usbserial") || $0.hasPrefix("cu.wchusbserial") }
        guard here != radioPlugged else { return }
        radioPlugged = here
        guard here, autoConnect, !useKiwi, port == "auto" else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
            guard let self = self, self.radioPlugged, self.phase == .stopped, self.process == nil else { return }
            self.note("Radio plugged in: connecting", .app); self.connectRadio()
        }
    }
    /// Use the real radio, whatever was chosen before.
    func connectRadio() {
        guard !transmitting else { return }
        let go = { [weak self] in
            guard let self = self else { return }
            self.simulate = false; self.useKiwi = false; if self.port.isEmpty { self.port = "auto" }
            self.start()
        }
        if running { stop(then: go) } else { go() }
    }
    /// Enable TX and reconnect. Nothing keys until a program or the operator asks, and every check still applies.
    func turnOnTransmit() {
        guard !transmitting else { return }
        stop { [weak self] in self?.txEnabled = true; self?.start() }
    }

    private func tick() {
        watchForRadio()
        guard phase == .running || phase == .starting else { stale = false; return }
        stale = lastStatus.map { ProcessInfo.processInfo.systemUptime - $0 > 4 } ?? false
    }

    /// This app's own memory footprint (what Activity Monitor shows), for spotting growth in long runs.
    static func appFootprintMB() -> Double? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) { $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count) } }
        return kr == KERN_SUCCESS ? Double(info.phys_footprint) / 1_048_576 : nil
    }

    /// Every 10 minutes while running, one log line with the numbers that reveal a slow leak or drift on long runs.
    private func healthNote() {
        guard running, let s = status else { return }
        let head = String(format: "Health: engine %.1f%% CPU, %.1f MB; app %.0f MB", cpu ?? 0, memMB ?? 0, appMemMB ?? 0)
        let line = head + "; buffer \(s.queue / 48) ms; drops \(s.dropped), gaps \(s.missing); drift \(s.rateTrimPpm) ppm; reconnects \(s.reconnects); TCI text \(s.tciText ?? 0), binary \(s.tciBinary ?? 0)"
        note(line, .app)
    }

    private func sampleProcess() {
        guard let pid = process?.processIdentifier else { return }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let p = Process(); let out = Pipe()
            p.executableURL = URL(fileURLWithPath: "/bin/ps"); p.arguments = ["-o", "%cpu=,rss=", "-p", String(pid)]
            p.standardOutput = out; p.standardError = Pipe()
            guard (try? p.run()) != nil else { return }
            let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self); p.waitUntilExit()
            let f = text.split(separator: " ").compactMap { Double($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
            DispatchQueue.main.async { [weak self] in
                guard let self = self, f.count == 2, self.process?.processIdentifier == pid else { return }
                self.cpu = f[0]; self.memMB = f[1] / 1024; self.appMemMB = Engine.appFootprintMB()
            }
        }
    }

    // MARK: engine output

    private func consume(_ data: Data, stderr: Bool = false) {
        var buf = stderr ? pendingErr : pending
        buf.append(data)
        while let end = buf.firstIndex(of: 10) {
            let line = String(decoding: buf[buf.startIndex..<end], as: UTF8.self)
            buf.removeSubrange(buf.startIndex...end)
            handle(line)
        }
        if buf.count > 65536 { note(String(decoding: buf, as: UTF8.self), .info); buf.removeAll() }
        if stderr { pendingErr = buf } else { pending = buf }
    }

    @ObservationIgnored private let decoder: JSONDecoder = { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }()
    private func decode<T: Decodable>(_ type: T.Type, _ line: String, _ prefix: String) -> T? {
        try? decoder.decode(T.self, from: Data(line.dropFirst(prefix.count).utf8))
    }

    private func handle(_ line: String) {
        // The engine refused or ended an over on its own (outside the licence segments, the dial moved while keyed,
        // the time limit or another watchdog tripped, or the radio did not key). WSJT-X ignores a trx:false answer while it is in Tune or sending, so it would
        // keep showing "Tx" with a running timer: stop it over UDP as HALT TX does.
        if line.hasPrefix("TX refused:") || (line.hasPrefix("WARNING:") && (line.contains("un-keying") || line.contains("did not switch to transmit") || line.contains("transmit stopped"))) {
            if wsjtxLive { send("WSJTX_HALT") }
        }
        if line.hasPrefix("TRUSDX_SPECTRUM ") {
            if let bins = Engine.decodeHex(line.dropFirst(16)), bins.count == Engine.bins { addSpectrum(bins) }
        } else if line.hasPrefix("TRUSDX_STATUS ") {
            if let s = decode(EngineStatus.self, line, "TRUSDX_STATUS ") {
                noteChanges(from: status, to: s)
                updateRates(s)
                status = s; rawStatus = String(line.dropFirst(14)); lastStatus = ProcessInfo.processInfo.systemUptime; stale = false
                if s.firmware == "nG", s.fwTrusted != true, let serial = s.portSerial, !serial.isEmpty,
                   UserDefaults.standard.string(forKey: "confirmedNgSerial") != serial {
                    UserDefaults.standard.set(serial, forKey: "confirmedNgSerial")   // measured, not trusted: remember it
                }
                if phase == .starting {
                    phase = .running; exitNote = s.kiwi.map { "Running · KiwiSDR \($0)" } ?? (s.simulated ? "Running · simulated radio" : "Running · physical radio")
                    applyMonitor(); applyFieldMode(); checkClock(); desk.engineStarted(); cw.engineStarted()
                    if soundLink.running { send("DATA on") } else if soundLinkOn { applySoundLink() }   // remembered from last time
                    if tuner.active && useKiwi { tuner.wideFit() }
                }
            } else { note(line, .warning) }
        } else if line.hasPrefix("TRUSDX_AUDIO ") {
            if let data = Data(base64Encoded: String(line.dropFirst(13))) {
                let bytes = [UInt8](data)
                if monitorOn { monitor.play(bytes) }
                if soundLink.running {
                    soundLink.play(bytes)
                    let sec = soundLink.fed / 48000
                    if sec != soundLinkSeconds { soundLinkSeconds = sec }
                }
                desk.audio(bytes)
            }
        } else if cw.line(line) {
            return
        } else if line.hasPrefix("TRUSDX_WF ") {
            if let m = decode(WfMsg.self, line, "TRUSDX_WF "), let d = Data(base64Encoded: m.bins), tuner.active {
                tuner.wide.add(start: m.start, span: m.span, bins: [UInt8](d), palette: Engine.palettes[max(0, min(palette, Engine.palettes.count - 1))])
            }
        } else if line.hasPrefix("TRUSDX_CW ") {
            if let m = decode(CwMsg.self, line, "TRUSDX_CW ") { desk.cw(m) }
        } else if line.hasPrefix("TRUSDX_CLOCK ") {
            if let c = decode(ClockMsg.self, line, "TRUSDX_CLOCK ") {
                clockChecked = Date()
                if c.ok, let o = c.offsetMs {
                    clockOffsetMs = o; clockError = nil
                    let from = (c.asked ?? 1) > 1 ? "\(c.server) (median of \(c.answered ?? 0)/\(c.asked ?? 0) servers)" : c.server
                    note(String(format: "Clock vs %@: %+.0f ms (round trip %.0f ms)", from, o, c.rttMs ?? 0), abs(o) > 500 ? .warning : .app)
                    if abs(o) > 1000 { flash(String(format: "This Mac's clock is %.1f s off; FT8 needs under 1 s. Sync it in System Settings → Date & Time.", abs(o) / 1000)) }
                } else { clockError = c.error; note("Clock check failed: \(c.error ?? "?")", .warning) }
            }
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
                if !a.ok { flash("\(a.cmd.hasPrefix("CW") ? "CW" : a.cmd.replacingOccurrences(of: "WSJTX_", with: "WSJT-X ").capitalized): \(a.detail)") }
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
        if old?.reconnecting != true && s.reconnecting { note("Radio connection lost; waiting for it to return", .warning); flash("Radio disconnected: waiting for it to return (receive only)") }
        if let o = old, s.reconnects > o.reconnects { note("Radio reconnected", .app); flash("Radio reconnected") }
        // The radio forgets these on every reset (each port open); a reconnect can be quicker than one status line.
        if (!(old?.connected ?? false) && s.connected) || s.reconnects > (old?.reconnects ?? s.reconnects) { applyRadioControls() }
        if let r = s.radioRefused, r != old?.radioRefused { note("Radio refused to transmit: \(r)", .error); flash("The radio did not transmit: check SWR, ID and supply") }
        if let w = s.driverWarning, w != old?.driverWarning { note(w, .warning) }
        if let n = s.rxRestarts, n > (old?.rxRestarts ?? 0) { note("Receive audio stalled; the stream was restarted (\(n) so far)", .warning) }
        if old?.txKeyed == true && !s.txKeyed { for w in s.txWarnings ?? [] { note("TX check: \(w)", .warning) }; if let w = s.txWarnings?.first { flash(w) } }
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
        if notifyCalls, d.addressedTo(myCall), let s = d.sender {
            let last = notified[s.call]
            if last.map({ Date().timeIntervalSince($0) > 120 }) ?? true {
                notified[s.call] = Date()
                Notify.post("\(s.call) is calling you", "\(d.message) · \(d.snr) dB · \(d.df) Hz")
            }
        }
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

    static let paletteNames = ["Deep Blue", "Ocean", "Ember", "Gray", "Rainbow"]
    private static let paletteStops: [[(Double, Double, Double)]] = [
        // Deep Blue (default): the noise floor sits in a lively blue, signals climb through cyan and green to yellow and red.
        [(0.0, 0.0, 0.14), (0.02, 0.07, 0.48), (0.04, 0.17, 0.80), (0.05, 0.62, 0.95), (0.20, 0.92, 0.45), (0.98, 0.95, 0.15), (1.0, 0.40, 0.05), (0.92, 0.04, 0.06)],
        [(0.01, 0.02, 0.08), (0.05, 0.10, 0.35), (0.10, 0.30, 0.60), (0.15, 0.60, 0.70), (0.45, 0.85, 0.75), (0.90, 0.98, 0.85), (1, 1, 1)],
        [(0.02, 0.0, 0.02), (0.25, 0.02, 0.20), (0.55, 0.05, 0.15), (0.85, 0.25, 0.05), (1.0, 0.60, 0.10), (1.0, 0.92, 0.50), (1, 1, 1)],
        [(0, 0, 0), (1, 1, 1)],
        [(0.02, 0.03, 0.14), (0.04, 0.10, 0.42), (0.05, 0.30, 0.85), (0.10, 0.78, 0.95), (0.35, 0.95, 0.40), (1.0, 0.92, 0.20), (1.0, 0.42, 0.10), (1, 1, 1)],
    ]
    static let palettes: [[(UInt8, UInt8, UInt8)]] = paletteStops.map { stops in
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
        if tuner.active { tuner.spectrum(db) }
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
            pushRow(rows[0])
        }
    }

    /// Colour one waterfall line.
    private func colorize(_ row: [Double], into p: UnsafeMutablePointer<UInt8>) {
        let pal = Engine.palettes[max(0, min(palette, Engine.palettes.count - 1))]
        let lo = levels.lo, span = max(10, levels.hi - levels.lo), c = contrast, b = brightness
        for x in 0..<row.count {
            let t = ((row[x] - lo) / span - 0.5) * c + 0.5 + b
            let color = pal[Int(max(0, min(1, t)) * 255)]
            p[x * 4] = color.0; p[x * 4 + 1] = color.1; p[x * 4 + 2] = color.2; p[x * 4 + 3] = 255
        }
    }
    private func makeContext() -> CGContext? {
        CGContext(data: nil, width: Engine.bins, height: Engine.rowsShown, bitsPerComponent: 8, bytesPerRow: Engine.bins * 4,
                  space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    }
    /// New line: shift the bitmap down one line (one memory move) and colour only the new line.
    private func pushRow(_ row: [Double]) {
        if wfContext == nil { render(); return }
        guard let ctx = wfContext, let base = ctx.data?.assumingMemoryBound(to: UInt8.self) else { return }
        let rowBytes = Engine.bins * 4
        memmove(base + rowBytes, base, rowBytes * (Engine.rowsShown - 1))
        colorize(row, into: base)
        waterfall = ctx.makeImage()
    }
    /// Full redraw: only when display settings change or on the first line.
    func render() {
        guard !loading else { return }
        if wfContext == nil { wfContext = makeContext() }
        guard let ctx = wfContext, let base = ctx.data?.assumingMemoryBound(to: UInt8.self) else { return }
        let rowBytes = Engine.bins * 4
        let pal = Engine.palettes[max(0, min(palette, Engine.palettes.count - 1))]
        for y in 0..<Engine.rowsShown {
            let p = base + y * rowBytes
            if y < rows.count { colorize(rows[y], into: p) }
            else { for x in 0..<Engine.bins { p[x * 4] = pal[0].0; p[x * 4 + 1] = pal[0].1; p[x * 4 + 2] = pal[0].2; p[x * 4 + 3] = 255 } }
        }
        waterfall = ctx.makeImage()
    }

    /// Strongest signal in the FT8 passband (200-3000 Hz) above the median noise floor, in dB.
    var signalOverNoise: (peak: Double, floor: Double)? {
        guard trace.count == Engine.bins else { return nil }
        let floor = trace.sorted()[trace.count / 2]
        let a = Int(200 / Engine.spanHz * Double(Engine.bins)), b = Int(3000 / Engine.spanHz * Double(Engine.bins))
        let peak = trace[a..<b].max() ?? floor
        return (peak - floor, floor)
    }

    // MARK: monitor, field mode, clock, network services

    /// The engine sends receive audio when the speaker monitor, a recording or the transcriber needs it.
    func applyMonitor() {
        guard running else { if !monitorOn { monitor.stop() }; return }
        if monitorOn { monitor.start(); monitor.volume = Float(monitorVolume) } else { monitor.stop() }
        send("MONITOR \((monitorOn || desk.needsAudio || soundLink.running) ? 1 : 0)")
    }
    /// Start or stop the sound-device link. Capturing BierWave TX needs macOS microphone permission (asked once).
    func applySoundLink() {
        driverInstalled = SoundLink.installed
        guard soundLinkOn else {
            soundLink.stop(); soundLinkLevel = 0
            if running { send("DATA off") }
            soundLinkNote = "Off"; applyMonitor(); return
        }
        guard driverInstalled else { soundLinkOn = false; soundLinkNote = "BierWave Audio driver isn't installed"; return }
        SoundLink.requestCapture { [weak self] ok in
            guard let self = self, self.soundLinkOn else { return }
            guard ok else {
                self.soundLinkOn = false
                self.soundLinkNote = "Microphone permission is off for BierWave (System Settings > Privacy & Security > Microphone)"
                return
            }
            self.soundLink.onLine = { [weak self] line in DispatchQueue.main.async { self?.send(line) } }
            self.soundLink.onLevel = { [weak self] v in DispatchQueue.main.async { self?.soundLinkLevel = v } }
            do {
                try self.soundLink.start()
                self.soundLinkNote = "On: receive audio in BierWave RX, transmit audio from BierWave TX"
                if self.running { self.send("DATA on") }
                self.applyMonitor()
            } catch {
                self.soundLinkOn = false; self.soundLinkNote = error.localizedDescription
            }
        }
    }
    /// Field mode: on battery (or forced), spectra every 600 ms instead of 200 ms and a slower waterfall.
    var fieldActive: Bool { fieldMode == 1 || (fieldMode == 0 && onBattery) }
    /// The Tuner measures signals from the spectra, so it always gets them every 200 ms.
    func applyFieldMode() { if running && phase == .running { send("SPECTRUM \(fieldActive && !tuner.active ? 600 : 200)") } }
    private func powerTick() {
        let b = Power.onBattery
        if b != onBattery { onBattery = b; applyFieldMode(); note(b ? "On battery: field mode" : "On mains power", .app) }
    }
    func checkClock() { if running { send("CLOCK \(timeServer)") } }

    func refreshSpots() {
        guard pskEnabled, !snapshot else { return }
        let call = myCall.trimmingCharacters(in: .whitespaces).uppercased()
        guard Callsign.looksLike(call) else { return }
        if let t = spotsUpdated, Date().timeIntervalSince(t) < 290 { return }
        spotsUpdated = Date()
        Task { @MainActor in
            do { spots = try await PSKReporter.fetch(call: call); spotsError = nil }
            catch { spotsError = error.localizedDescription }
        }
    }
    func refreshSolar() {
        guard solarEnabled else { return }   // read-only public data; also used in CI screenshots
        Task { @MainActor in if let s = try? await SolarService.fetch() { solar = s } }
    }
    func lookup(_ call: String) {
        guard !snapshot, lookups[call] == nil, !lookupPending.contains(call), Callsign.looksLike(call) else { return }
        // The offline FCC database first: no network needed, and no request leaves the Mac.
        if let info = desk.fcc?.lookup(call) { lookups[call] = info; return }
        guard lookupEnabled else { return }
        lookupPending.insert(call)
        Task { @MainActor in
            if let info = await Lookup.callook(call) { lookups[call] = info }
            lookupPending.remove(call)
        }
    }
    /// Best (most distant) report of us, in km.
    var bestSpotKm: Double? { spots.compactMap { Maidenhead.distanceKm(myGrid, String($0.locator.prefix(6))) }.max() }

    func logManually(_ d: Decode) {
        guard let s = d.sender else { flash("No callsign in that message"); return }
        let now = Date()
        let q = QSO(timeOn: now, timeOff: now, call: s.call, grid: s.grid ?? stations[s.call]?.grid ?? "", freqHz: dial + UInt64(max(0, d.df)),
                    mode: d.mode, rstSent: "", rstRcvd: String(format: "%+03d", d.snr), txPower: "", name: lookups[s.call]?.name ?? "",
                    comments: "Logged from the decode list", myCall: myCall, myGrid: myGrid)
        qsos.insert(q, at: 0); saveQsos(); flash("Logged \(q.call)")
        if qrzAuto { uploadQRZ([q]) }
    }
    func adifRecord(_ q: QSO) -> String { adif(only: [q]).components(separatedBy: "<EOH>\n").last ?? "" }
    func uploadQRZ(_ list: [QSO]? = nil) {
        guard let key = Keychain.get("qrz-logbook"), !key.isEmpty else { flash("Add your QRZ logbook API key in Settings"); return }
        let todo = (list ?? qsos).filter { $0.qrzLogId == nil }
        guard !todo.isEmpty else { flash("Nothing new to upload to QRZ"); return }
        uploading = true
        Task { @MainActor in
            var ok = 0
            var failed: String?
            for q in todo {
                do {
                    let id = try await QRZLogbook.insert(key: key, adif: adifRecord(q))
                    if let i = qsos.firstIndex(where: { $0.id == q.id }) { qsos[i].qrzLogId = id }
                    ok += 1
                } catch { failed = error.localizedDescription }
            }
            saveQsos(); uploading = false
            flash(failed.map { "QRZ: \(ok) uploaded; \($0)" } ?? "QRZ: \(ok) uploaded")
            note("QRZ logbook upload: \(ok) of \(todo.count)" + (failed.map { " (\($0))" } ?? ""), failed == nil ? .app : .warning)
        }
    }
    func uploadLoTW() {
        guard LoTW.installed else {
            flash("Install ARRL's TQSL (with your LoTW certificate) to upload")
            NSWorkspace.shared.open(URL(string: "https://lotw.arrl.org/lotw-help/installation/")!)
            return
        }
        let todo = qsos.filter { $0.lotwSent != true }
        guard !todo.isEmpty else { flash("Nothing new to upload to LoTW"); return }
        uploading = true
        Task { @MainActor in
            let (status, out) = await LoTW.upload(adif: adif(only: todo))
            uploading = false
            for l in out.split(separator: "\n") { note("TQSL: \(l)", .info) }
            if status == 0 || status == 9 {   // 9: some were already uploaded (duplicates skipped)
                for q in todo { if let i = qsos.firstIndex(where: { $0.id == q.id }) { qsos[i].lotwSent = true } }
                saveQsos(); flash("LoTW: \(todo.count) QSOs signed and uploaded")
            } else { flash("TQSL failed (exit \(status)); see Tools → Log") }
        }
    }

    // MARK: serial devices, capture and replay

    func refreshPorts() {
        let url = engineURL
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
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
        panel.nameFieldStringValue = "bierwave-capture-\(Int(Date().timeIntervalSince1970)).bin"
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

    /// The app was called Airwave, then BeerWave; bring their settings and logbook across once, on the first BierWave launch.
    static let previousIDs = [("io.github.oliversheley.beerwave", "BeerWave"), ("io.github.oliversheley.airwave", "Airwave")]
    static func migrateFromAirwave() {
        let d = UserDefaults.standard
        guard !d.bool(forKey: "migratedToBierWave") else { return }
        let fm = FileManager.default, support = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let newDir = support.appendingPathComponent("BierWave", isDirectory: true)
        for (id, folder) in previousIDs {   // newest first: its values win
            if let old = UserDefaults(suiteName: id)?.dictionaryRepresentation() {
                for (k, v) in old where d.object(forKey: k) == nil && !k.hasPrefix("NS") && !k.hasPrefix("Apple") && !k.hasPrefix("com.apple") { d.set(v, forKey: k) }
            }
            let oldDir = support.appendingPathComponent(folder, isDirectory: true)
            if fm.fileExists(atPath: oldDir.path) && !fm.fileExists(atPath: newDir.path) { try? fm.copyItem(at: oldDir, to: newDir) }
        }
        d.set(true, forKey: "migratedToBierWave")
    }

    private var logbookURL: URL {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("BierWave", isDirectory: true)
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
        if qrzAuto { uploadQRZ([q]) }
        note("QSO logged: \(q.call) \(q.mode) \(Band.of(q.freqHz)?.name ?? "")", .app)
    }
    func deleteQso(_ q: QSO) { qsos.removeAll { $0.id == q.id }; saveQsos() }
    /// A contact logged by hand (voice, CW) from the Logbook tab.
    func addQso(_ q: QSO) {
        qsos.insert(q, at: 0); saveQsos(); flash("Logged \(q.call)")
        note("QSO logged: \(q.call) \(q.mode) \(Band.of(q.freqHz)?.name ?? "")", .app)
        if qrzAuto { uploadQRZ([q]) }
    }
    func updateQso(_ q: QSO) {
        guard let i = qsos.firstIndex(where: { $0.id == q.id }) else { return }
        qsos[i] = q; saveQsos(); flash("Saved \(q.call)")
    }
    /// Adds the contacts that aren't already in the log (same call, band and mode within two minutes). Returns how many.
    func importQsos(_ list: [QSO]) -> Int {
        var added = 0
        for q in list {
            let band = Band.of(q.freqHz)?.name
            let dup = qsos.contains { $0.call == q.call && Band.of($0.freqHz)?.name == band && $0.mode == q.mode && abs($0.timeOn.timeIntervalSince(q.timeOn)) < 120 }
            if !dup { qsos.append(q); added += 1 }
        }
        qsos.sort { $0.timeOn > $1.timeOn }
        if added > 0 { saveQsos() }
        return added
    }

    func adif() -> String { adif(only: qsos) }
    func adif(only list: [QSO]) -> String {
        func f(_ tag: String, _ v: String) -> String { v.isEmpty ? "" : "<\(tag):\(v.utf8.count)>\(v) " }
        let date = DateFormatter(); date.dateFormat = "yyyyMMdd"; date.timeZone = TimeZone(identifier: "UTC")
        let time = DateFormatter(); time.dateFormat = "HHmmss"; time.timeZone = TimeZone(identifier: "UTC")
        var out = "BierWave \(Engine.version) logbook export\n<ADIF_VER:5>3.1.4 <PROGRAMID:8>BierWave <EOH>\n"
        for q in list.reversed() {
            var mode = q.mode, sub = ""
            if ["FT4", "JS8", "FST4", "Q65"].contains(q.mode) { mode = "MFSK"; sub = q.mode }
            out += f("CALL", q.call) + f("GRIDSQUARE", q.grid) + f("MODE", mode) + f("SUBMODE", sub)
            out += f("QSO_DATE", date.string(from: q.timeOn)) + f("TIME_ON", time.string(from: q.timeOn))
            out += f("QSO_DATE_OFF", date.string(from: q.timeOff)) + f("TIME_OFF", time.string(from: q.timeOff))
            out += f("FREQ", String(format: "%.6f", Double(q.freqHz) / 1e6)) + f("BAND", Band.of(q.freqHz)?.name.uppercased() ?? "")
            out += f("RST_SENT", q.rstSent) + f("RST_RCVD", q.rstRcvd) + f("TX_PWR", q.txPower) + f("NAME", q.name) + f("QTH", q.qthText) + f("COMMENT", q.comments)
            if let x = desk.entity(q.call) { out += f("COUNTRY", x.name) + f("CQZ", String(x.cq)) + f("ITUZ", String(x.itu)) + f("CONT", x.continent) }
            out += f("STATION_CALLSIGN", q.myCall) + f("MY_GRIDSQUARE", q.myGrid) + "<EOR>\n"
        }
        return out
    }
    func exportAdif() {
        let panel = NSSavePanel()
        panel.title = "Export ADIF"; panel.nameFieldStringValue = "bierwave-log.adi"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try adif().write(to: url, atomically: true, encoding: .utf8); flash("Exported \(qsos.count) QSOs") } catch { flash("Export failed: \(error.localizedDescription)") }
    }
}
