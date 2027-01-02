import Foundation
import AppKit
import SwiftUI
import Observation
import UniformTypeIdentifiers

// CW Messenger: reading, composing and sending Morse code. This file is the state behind the tab; CWViews.swift draws
// it. Decoding, encoding and timing all happen in the Rust engine, never here.
//
// Two separate processes feed it. "Radio" is the running engine, the only one that can key anything. "Practice" is a
// second copy started with --cw-lab, which has no port and no transmit code path: the two are never given each
// other's commands, so practising cannot transmit.

// MARK: - Engine lines

struct CwChar: Decodable, Equatable { var id: Int; var t: String; var sure: Bool; var code: String }
struct CwSignal: Decodable, Identifiable, Equatable { var id: Int; var hz: Double; var wpm: Double?; var snr: Double; var copying: Bool; var present: Bool; var quiet: Double }
struct CwReceiverMsg: Decodable {
    var fresh: Bool?      // the dial moved: what follows is someone else
    var text: [CwChar]; var state: String; var signal: CwSignal?; var others: [CwSignal]; var tone: Double?
    var load: Double; var latency: Double; var dropped: UInt64; var blanked: UInt64
}
struct CwFallMsg: Decodable { var lo: Double; var step: Double; var bins: String }
struct CwFacts: Decodable, Equatable { var call: String?; var calls: [String]; var cq: Bool; var toMe: Bool; var ending: Bool; var rst: String?; var name: String?; var qth: String?; var grid: String? }
struct CwPreview: Decodable { var seq: Int; var text: String; var sends: String; var missing: [String]; var unsupported: [String]; var morse: String; var seconds: Double; var chars: Int }
struct CwOwn: Decodable, Equatable { var sent: String; var now: String; var rest: String; var elapsed: Double; var total: Double }
struct CwTxMsg: Decodable {
    var armed: Bool; var state: String; var keyed: Bool; var why: String?; var unknown: Bool
    var sent: String; var now: String; var rest: String; var elapsed: Double; var total: Double; var rfHz: Double?; var gaps: UInt64
}
struct CwLabMsg: Decodable { var kind: String; var busy: Bool; var answer: String; var hidden: Bool; var position: Double; var length: Double; var own: CwOwn? }

// MARK: - Practice process

/// `bierwave-engine --cw-lab`: text to sound and sound to text, with no radio. Ends when its input closes.
final class CwLab {
    private var process: Process?
    private var input: FileHandle?
    private var pending = Data()
    var onLine: (String) -> Void = { _ in }
    var running: Bool { process != nil }

    func start(_ url: URL) -> Bool {
        if process != nil { return true }
        signal(SIGPIPE, SIG_IGN)   // writing to a helper that has just ended must not end the app
        let p = Process(), out = Pipe(), inp = Pipe()
        p.executableURL = url; p.arguments = ["--cw-lab"]; p.standardOutput = out; p.standardInput = inp; p.standardError = FileHandle.nullDevice
        pending.removeAll()
        out.fileHandleForReading.readabilityHandler = { [weak self, weak p] h in
            let data = h.availableData
            if data.isEmpty { h.readabilityHandler = nil; return }
            DispatchQueue.main.async { guard let self = self, let p = p, self.process === p else { return }; self.consume(data) }
        }
        p.terminationHandler = { [weak self] done in DispatchQueue.main.async { if self?.process === done { self?.process = nil; self?.input = nil } } }
        do { try p.run() } catch { out.fileHandleForReading.readabilityHandler = nil; return false }
        process = p; input = inp.fileHandleForWriting
        return true
    }
    func send(_ line: String) { try? input?.write(contentsOf: Data((line + "\n").utf8)) }
    func stop() { try? input?.close(); input = nil; process = nil }
    private func consume(_ data: Data) {
        pending.append(data)
        while let end = pending.firstIndex(of: 10) {
            let line = String(decoding: pending[pending.startIndex..<end], as: UTF8.self)
            pending.removeSubrange(pending.startIndex...end)
            onLine(line)
        }
    }
}

// MARK: - Waterfall

/// Rows of spectrum as the engine measured them, newest at the top, and the picture drawn from them.
@Observable
final class CwFall {
    static let height = 240
    var image: CGImage?
    var trace: [Double] = []
    // One variable to a line here and in CwDesk: @Observable refuses "var a = 1, b = 2".
    var lo = 300.0
    var step = 3.8
    var count = 0
    /// Noise level of the latest rows, dB, which the colours are measured from.
    @ObservationIgnored private var floor = -90.0
    @ObservationIgnored private var rows: [[UInt8]] = []
    @ObservationIgnored private var ctx: CGContext?
    var hi: Double { lo + step * Double(count) }

    func clear() { rows.removeAll(); ctx = nil; image = nil; trace = [] }
    func add(_ m: CwFallMsg, range: Double, level: Double, palette: Int) {
        guard let d = Data(base64Encoded: m.bins), d.count > 8 else { return }
        if d.count != count || m.lo != lo || m.step != step { clear(); lo = m.lo; step = m.step; count = d.count }
        let row = [UInt8](d), db = row.map { Double($0) / 2 - 120 }
        let median = db.sorted()[db.count / 2]
        floor = rows.isEmpty ? median : floor + 0.1 * (median - floor)
        trace = trace.count == db.count ? zip(trace, db).map { $0 * 0.6 + $1 * 0.4 } : db
        rows.insert(row, at: 0); if rows.count > Self.height { rows.removeLast() }
        guard ctx != nil, let base = ctx?.data?.assumingMemoryBound(to: UInt8.self) else { render(range: range, level: level, palette: palette); return }
        memmove(base + count * 4, base, count * 4 * (Self.height - 1))
        paint(row, base, range, level, palette)
        image = ctx?.makeImage()
    }
    func render(range: Double, level: Double, palette: Int) {
        guard count > 0 else { return }
        if ctx == nil {
            ctx = CGContext(data: nil, width: count, height: Self.height, bitsPerComponent: 8, bytesPerRow: count * 4,
                            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        }
        guard let base = ctx?.data?.assumingMemoryBound(to: UInt8.self) else { return }
        let blank = [UInt8](repeating: 0, count: count)
        for y in 0..<Self.height { paint(y < rows.count ? rows[y] : blank, base + y * count * 4, range, level, palette) }
        image = ctx?.makeImage()
    }
    private func paint(_ row: [UInt8], _ p: UnsafeMutablePointer<UInt8>, _ range: Double, _ level: Double, _ palette: Int) {
        let pal = Engine.palettes[max(0, min(palette, Engine.palettes.count - 1))]
        for x in 0..<row.count {
            let t = (Double(row[x]) / 2 - 120 - floor + 8 + level) / max(10, range)
            let c = pal[Int(max(0, min(1, t)) * 255)]
            p[x * 4] = c.0; p[x * 4 + 1] = c.1; p[x * 4 + 2] = c.2; p[x * 4 + 3] = 255
        }
    }
    /// The trace's height above the noise at a fraction 0...1 of the scale.
    func height(_ db: Double, range: Double) -> Double { max(0, min(1, (db - floor + 8) / max(10, range))) }
}

// MARK: - Conversation

struct CwLine: Identifiable, Equatable {
    let id: Int
    let time: Date
    let mine: Bool
    var hz: Double
    var chars: [CwChar]
    var note: String? = nil
    var text: String { chars.map(\.t).joined().trimmingCharacters(in: .whitespaces) }
    var morse: String { chars.map { $0.t == " " ? "/" : $0.code }.filter { !$0.isEmpty }.joined(separator: " ") }
}
struct CwMacro: Codable, Identifiable, Equatable { var id = UUID(); var name: String; var text: String }

// MARK: - The tab's state

@Observable
final class CwDesk {
    enum Source: String { case radio, practice }
    @ObservationIgnored weak var e: Engine?
    @ObservationIgnored private let lab = CwLab()
    @ObservationIgnored private let speaker = Monitor()
    @ObservationIgnored let fall = CwFall()
    @ObservationIgnored private let defaults = UserDefaults.standard
    @ObservationIgnored private var ready = false
    @ObservationIgnored private var escape: Any?

    // Station profile (callsign and grid are the app's own) and sending; kept between launches.
    var myName: String { didSet { keep(myName, "cwName"); refreshPreview() } }
    var myQth: String { didSet { keep(myQth, "cwQth"); refreshPreview() } }
    var rig: String { didSet { keep(rig, "cwRig"); refreshPreview() } }
    var antenna: String { didSet { keep(antenna, "cwAntenna"); refreshPreview() } }
    var power: String { didSet { keep(power, "cwPower"); refreshPreview() } }
    var macros: [CwMacro] { didSet { if ready, e?.snapshot != true, let d = try? JSONEncoder().encode(macros) { defaults.set(d, forKey: "cwMacros") } } }
    var wpm: Double { didSet { keep(wpm, "cwWpm"); refreshPreview() } }
    /// Farnsworth: characters at `wpm`, spacing stretched to this overall speed. 0 is off.
    var overall: Double { didSet { keep(overall, "cwOverall"); refreshPreview() } }
    var ownTone: Double { didSet { keep(ownTone, "cwOwnTone") } }
    var zeroBeat: Bool { didSet { keep(zeroBeat, "cwZeroBeat") } }
    var drive: Double { didSet { keep(drive, "cwDrive") } }
    /// The operator has run the dummy-load test with this radio and said it was good.
    var validated: Bool { didSet { keep(validated, "cwValidated") } }
    // Receiver
    var bandwidth: Double { didSet { keep(bandwidth, "cwBandwidth"); configure("bw=\(Int(bandwidth))") } }
    var fixedWpm: Double { didSet { keep(fixedWpm, "cwFixedWpm"); configure("wpm=\(fixedSpeed)") } }
    var sensitivity: Double { didSet { keep(sensitivity, "cwSensitivity"); configure("sens=\(Int(sensitivity))") } }
    var track: Bool { didSet { keep(track, "cwTrack"); configure("track=\(track ? 1 : 0)") } }
    var otherCount: Int { didSet { keep(otherCount, "cwOthers"); configure("others=\(otherCount)") } }
    var background: Bool { didSet { keep(background, "cwBackground") } }
    // Waterfall
    var lo: Double { didSet { keep(lo, "cwLo") } }
    var hi: Double { didSet { keep(hi, "cwHi") } }
    var fft: Int { didSet { keep(fft, "cwFft"); configure("fft=\(fft)") } }
    var rowMs: Int { didSet { keep(rowMs, "cwRow"); configure("row=\(rowMs)") } }
    var range: Double { didSet { keep(range, "cwRange"); repaint() } }
    var level: Double { didSet { keep(level, "cwLevel"); repaint() } }
    var palette: Int { didSet { keep(palette, "cwPalette"); repaint() } }
    var showTrace: Bool { didSet { keep(showTrace, "cwTrace") } }
    // Conversation
    var fontSize: Double { didSet { keep(fontSize, "cwFont") } }
    var showTimes: Bool { didSet { keep(showTimes, "cwTimes") } }
    var showMorse: Bool { didSet { keep(showMorse, "cwMorse") } }

    // Session
    var source: Source = .radio
    var open = false
    var receiver: CwReceiverMsg?
    var receiverAt = Date.distantPast
    var selectedTone: Double?          // nil: the receiver finds a signal itself
    var toneEntry = ""
    var lines: [CwLine] = []
    var followEnd = true
    var background1: [Int: String] = [:]   // what each of the other signals has sent
    var facts: CwFacts?
    var tx: CwTxMsg?
    var draft = "" { didSet { if draft != oldValue { refreshPreview() } } }
    var preview: CwPreview?
    var labState: CwLabMsg?
    var listening = false              // the side tone of a preview is playing
    var setupOpen = false
    var macrosOpen = false
    var logOpen = false
    var settingsOpen = false
    var testArmed = false
    var testedOver = false
    // Contact
    var call = "" { didSet { let u = call.uppercased().filter { !$0.isWhitespace }; if u != call { call = u }; if oldValue.isEmpty && !call.isEmpty && started == nil { started = Date() }; refreshPreview() } }
    var rstSent = "599" { didSet { refreshPreview() } }
    var rstRcvd = ""
    var name = ""
    var qth = ""
    var grid = ""
    var notes = ""
    var started: Date?
    var keepTranscript = true
    // Practice
    var pKind = "partner"
    var pText = "CQ CQ DE N0XYZ N0XYZ K"
    var pWpm = 18.0
    var pOverall = 0.0
    var pTone = 600.0
    var pSnr = 15.0
    var pNoise = 0.02
    var pDrift = 0.0
    var pFade = 0.0
    var pJitter = 0.03
    var pCrashes = 0.0
    var pQrm = 0
    var pHide = true
    var pLoop = true
    var pGuess = ""
    var volume: Double { didSet { keep(volume, "cwVolume"); speaker.volume = Float(volume) } }

    @ObservationIgnored private var seq = 0
    @ObservationIgnored private var lineId = 0
    @ObservationIgnored private var lastHeard = Date.distantPast
    @ObservationIgnored private var freshLine = true
    @ObservationIgnored private var outLine: Int?
    @ObservationIgnored private var inLine: Int?      // the received line being added to; your own may be below it
    @ObservationIgnored private var sentDraft = ""
    @ObservationIgnored private var txTone = 600.0

    static let defaultMacros: [CwMacro] = [
        ("CQ", "CQ CQ CQ DE {MYCALL} {MYCALL} K"), ("Answer CQ", "{HISCALL} DE {MYCALL} {MYCALL} K"),
        ("Report", "{HISCALL} DE {MYCALL} UR RST {RST} {RST} BK"), ("Name/QTH", "NAME {MYNAME} {MYNAME} QTH {MYQTH} BK"),
        ("Equipment", "RIG {RIG} PWR {POWER} ANT {ANTENNA} BK"), ("Repeat", "AGN AGN PSE K"), ("QRS", "PSE QRS QRS BK"), ("QRZ?", "QRZ? DE {MYCALL} K"),
        ("R R", "R R"), ("BK", "BK"), ("73", "73"), ("End QSO", "{HISCALL} DE {MYCALL} TNX FER QSO 73 <SK>"),
    ].map { CwMacro(name: $0.0, text: $0.1) }

    init() {
        let d = UserDefaults.standard
        func s(_ k: String) -> String { d.string(forKey: k) ?? "" }
        func f(_ k: String, _ v: Double) -> Double { d.object(forKey: k) as? Double ?? v }
        func i(_ k: String, _ v: Int) -> Int { d.object(forKey: k) as? Int ?? v }
        func b(_ k: String, _ v: Bool) -> Bool { d.object(forKey: k) as? Bool ?? v }
        myName = s("cwName"); myQth = s("cwQth"); rig = s("cwRig"); antenna = s("cwAntenna"); power = s("cwPower")
        macros = d.data(forKey: "cwMacros").flatMap { try? JSONDecoder().decode([CwMacro].self, from: $0) } ?? CwDesk.defaultMacros
        wpm = f("cwWpm", 18); overall = f("cwOverall", 0); ownTone = f("cwOwnTone", 600); zeroBeat = b("cwZeroBeat", true); drive = f("cwDrive", 0.7); validated = b("cwValidated", false)
        bandwidth = f("cwBandwidth", 120); fixedWpm = f("cwFixedWpm", 0); sensitivity = f("cwSensitivity", 5); track = b("cwTrack", true); otherCount = i("cwOthers", 2); background = b("cwBackground", true)
        lo = f("cwLo", 300); hi = f("cwHi", 1200); fft = i("cwFft", 2048); rowMs = i("cwRow", 100); range = f("cwRange", 45); level = f("cwLevel", 0); palette = i("cwPalette", 0); showTrace = b("cwTrace", true)
        fontSize = f("cwFont", 15); showTimes = b("cwTimes", true); showMorse = b("cwMorse", false); volume = f("cwVolume", 0.5)
        ready = true
        lab.onLine = { [weak self] l in self?.labLine(l) }
        // The Mac is about to sleep: never leave a transmission to a sleeping computer.
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in self?.disarm() }
    }
    private func keep(_ v: Any, _ k: String) { if ready, e?.snapshot != true { defaults.set(v, forKey: k) } }

    // MARK: opening, closing and where the audio comes from

    func enter() {
        guard let e = e else { return }
        open = true
        if !lab.start(e.engineURL) { e.flash("The practice helper could not start") }
        lab.send(settings(fall: source == .practice))
        connect(); refreshPreview()
        if escape == nil {
            escape = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] ev in
                guard ev.keyCode == 53, let self = self, self.open, self.busy || self.listening || self.e?.transmitting == true else { return ev }
                self.abort(); return nil
            }
        }
    }
    func leave() {
        open = false
        disarm(); stopListening()
        if let m = escape { NSEvent.removeMonitor(m); escape = nil }
        lab.send("STOP"); lab.stop(); labState = nil; speaker.stop()
        if source == .practice { source = .radio; receiver = nil; clearConversation() }
        guard let e = e, e.running else { return }
        e.send(background ? "CWM fall=0" : "CWM off")
    }
    func engineStarted() { tx = nil; if open || (background && !lines.isEmpty) { connect() } }
    func engineStopped() { tx = nil; testArmed = false; if source == .radio { receiver = nil; finishOut(nil) } }
    private func connect() {
        guard let e = e, e.running, e.phase == .running else { return }
        if source == .radio { e.send("CWM on"); e.send(settings(fall: open)) } else { e.send("CWM off") }
    }
    private func settings(fall on: Bool) -> String {
        let me = (e?.myCall ?? "").uppercased().filter { $0.isLetter || $0.isNumber || $0 == "/" }
        return "CWM fall=\(on ? 1 : 0) bw=\(Int(bandwidth)) wpm=\(fixedSpeed) sens=\(Int(sensitivity)) track=\(track ? 1 : 0) others=\(otherCount) "
            + "lo=\(Int(lo)) hi=\(Int(hi)) fft=\(fft) row=\(rowMs) tone=\(selectedTone.map { String(Int($0)) } ?? "auto")" + (me.isEmpty ? "" : " mycall=\(me)")
    }
    /// The slider shows Auto below 5 WPM, the slowest speed the receiver can be fixed at.
    private var fixedSpeed: String { fixedWpm >= 5 ? String(Int(fixedWpm)) : "auto" }
    /// A receiver setting, for whichever receiver is in use.
    private func configure(_ s: String) {
        guard ready else { return }
        if source == .practice { lab.send("CWM " + s) } else if let e = e, e.running, open { e.send("CWM " + s) }
    }
    func use(_ s: Source) {
        guard s != source, !busy else { return }
        disarm(); stopListening()
        lab.send("STOP"); source = s; receiver = nil; facts = nil; selectedTone = nil; labState = nil; fall.clear(); clearConversation(); newContact()
        lab.send(settings(fall: s == .practice)); connect()
        if s == .practice { speaker.start(); speaker.volume = Float(volume) } else { speaker.stop() }
    }

    // MARK: receiving

    func select(_ hz: Double?) {
        selectedTone = hz.map { max(150, min(3000, $0.rounded())) }
        facts = nil; freshLine = true
        configure("tone=\(selectedTone.map { String(Int($0)) } ?? "auto")")
    }
    func applyToneEntry() { if let v = Double(toneEntry.trimmingCharacters(in: .whitespaces)), (150...3000).contains(v) { select(v) } else { e?.flash("Enter an audio frequency from 150 to 3000 Hz") } }
    func resetReceiver() { facts = nil; freshLine = true; configure("reset") }
    func setRange(_ a: Double, _ b: Double) { lo = max(100, min(a, 3000)); hi = max(lo + 200, min(b, 3400)); configure("lo=\(Int(lo)) hi=\(Int(hi))") }
    func zoom() { if let hz = receiver?.signal?.hz ?? selectedTone { setRange(hz - 150, hz + 150) } }
    private func repaint() { fall.render(range: range, level: level, palette: palette) }

    /// A line from the running engine. True if it was ours.
    func line(_ l: String) -> Bool {
        if l.hasPrefix("TRUSDX_CWX ") { if let m = parse(CwTxMsg.self, l, 11) { transmitState(m) }; return true }
        guard l.hasPrefix("TRUSDX_CWM ") || l.hasPrefix("TRUSDX_CWF ") || l.hasPrefix("TRUSDX_CWQ ") else { return false }
        if source == .radio { receive(l) }
        return true
    }
    private func labLine(_ l: String) {
        if l.hasPrefix("TRUSDX_AUDIO ") {
            if source == .practice || listening, let d = Data(base64Encoded: String(l.dropFirst(13))) { speaker.play([UInt8](d)) }
        } else if l.hasPrefix("TRUSDX_CWP ") { if let p = parse(CwPreview.self, l, 11), p.seq == seq { preview = p } }
        else if l.hasPrefix("TRUSDX_CWL ") {
            guard let m = parse(CwLabMsg.self, l, 11) else { return }
            let was = labState?.own; labState = m
            if listening { if was != nil && m.own == nil { stopListening() } }
            else if source == .practice {
                if let o = m.own { writeOut(o.sent + o.now, hz: txTone) } else if was != nil {
                    if aborting && draft.isEmpty { draft = sentDraft }      // as on the radio: nothing typed is lost
                    finishOut(aborting ? "stopped" : nil); aborting = false
                }
            }
        } else if l.hasPrefix("TRUSDX_ACK ") { if let a = parse(AckMsg.self, l, 11), !a.ok { e?.flash(a.detail) } }
        else if source == .practice { receive(l) }
    }
    @ObservationIgnored private let decoder: JSONDecoder = { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }()
    private func parse<T: Decodable>(_ t: T.Type, _ l: String, _ n: Int) -> T? { try? decoder.decode(T.self, from: Data(l.dropFirst(n).utf8)) }
    private func receive(_ l: String) {
        if l.hasPrefix("TRUSDX_CWF ") { if open, let m = parse(CwFallMsg.self, l, 11) { fall.add(m, range: range, level: level, palette: palette) } }
        else if l.hasPrefix("TRUSDX_CWQ ") { facts = parse(CwFacts.self, l, 11) }
        else if l.hasPrefix("TRUSDX_CWM "), let m = parse(CwReceiverMsg.self, l, 11) {
            receiver = m; receiverAt = Date()
            if m.fresh == true { freshLine = true; inLine = nil; facts = nil; background1 = [:] }
            for c in m.text { if c.id == 0 { heard(c, hz: m.signal?.hz ?? 0) } else { background1[c.id] = String(((background1[c.id] ?? "") + c.t).suffix(120)) } }
            let live = Set(m.others.map(\.id)); for k in background1.keys where !live.contains(k) { background1[k] = nil }
        }
    }
    private func heard(_ c: CwChar, hz: Double) {
        let now = Date()
        defer { lastHeard = now }
        let gap = now.timeIntervalSince(lastHeard)
        if !freshLine, let id = inLine, let i = lines.lastIndex(where: { $0.id == id }), gap < 6, !(c.t == " " && lines[i].chars.count > 260) {
            if c.t == " " && lines[i].chars.last?.t == " " { return }
            lines[i].chars.append(c); return
        }
        guard c.t != " " else { return }
        let id = nextId(); inLine = id; freshLine = false
        append(CwLine(id: id, time: now, mine: false, hz: hz, chars: [c]))
    }
    private func nextId() -> Int { lineId += 1; return lineId }
    private func append(_ l: CwLine) { lines.append(l); if lines.count > 600 { lines.removeFirst(lines.count - 600) } }
    func clearConversation() { lines.removeAll(); outLine = nil; inLine = nil; freshLine = true; background1 = [:] }

    var transcript: String { transcript(since: .distantPast) }
    private func transcript(since t: Date) -> String {
        lines.filter { $0.time >= t }.map { "\(StatusBar.utcTime.string(from: $0.time))Z \($0.mine ? "TX" : "RX") \($0.text)" + ($0.note.map { " [\($0)]" } ?? "") }.joined(separator: "\n")
    }
    func copyAll() { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(transcript, forType: .string); e?.flash("Conversation copied") }
    func saveTranscript() {
        let p = NSSavePanel(); p.title = "Save the conversation"; p.nameFieldStringValue = "cw-\(Self.stamp.string(from: Date())).txt"; p.allowedContentTypes = [.plainText]
        guard p.runModal() == .OK, let url = p.url else { return }
        let head = "BierWave CW Messenger\(source == .practice ? " (practice)" : ""), \(Self.stamp.string(from: Date())) UTC\n\u{25AF} marks Morse that matched no character.\n\n"
        do { try (head + transcript + "\n").write(to: url, atomically: true, encoding: .utf8) } catch { e?.flash("Could not save: \(error.localizedDescription)") }
    }
    static let stamp: DateFormatter = { let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd-HHmm"; f.timeZone = TimeZone(identifier: "UTC"); f.locale = Locale(identifier: "en_US_POSIX"); return f }()
    private static let callPattern = try! NSRegularExpression(pattern: "^(?:[A-Z0-9]{1,4}/)?(?:[A-Z]{1,2}[0-9]{1,2}|[0-9][A-Z]{1,2}[0-9]{1,2}|[A-Z][0-9][A-Z]?[0-9])[A-Z]{1,4}(?:/[A-Z0-9]{1,4})?$")
    static func isCall(_ w: String) -> Bool { w.count >= 3 && callPattern.firstMatch(in: w, range: NSRange(w.startIndex..., in: w)) != nil }

    // MARK: contact

    func take(call c: String) { if call != c { if !call.isEmpty { name = ""; qth = ""; grid = ""; rstRcvd = ""; notes = ""; started = Date() }; call = c } }
    /// Things heard in the text that aren't in the contact yet. Nothing is filled in until it's clicked.
    var suggestions: [(String, String)] {
        guard let f = facts else { return [] }
        var o: [(String, String)] = []
        if let c = f.call, c != call { o.append(("Call", c)) }
        for c in f.calls.suffix(3) where c != call && c != f.call && c != e?.myCall.uppercased() { o.append(("Call", c)) }
        if let v = f.rst, v != rstRcvd { o.append(("RST", v)) }
        if let v = f.name, v != name { o.append(("Name", v)) }
        if let v = f.qth, v != qth { o.append(("QTH", v)) }
        if let v = f.grid, v != grid { o.append(("Grid", v)) }
        return o
    }
    func accept(_ s: (String, String)) { switch s.0 { case "Call": take(call: s.1); case "RST": rstRcvd = s.1; case "Name": name = s.1; case "QTH": qth = s.1; default: grid = s.1 } }
    func newContact() { call = ""; rstSent = "599"; rstRcvd = ""; name = ""; qth = ""; grid = ""; notes = ""; started = nil }
    /// The carrier frequency of the contact: dial plus the audio tone, because the radio is in USB.
    var carrierHz: UInt64? { guard let e = e, e.status?.radioDialHz != nil || !e.running else { return nil }; return e.dial + UInt64(max(0, receiver?.signal?.hz ?? txTone)) }
    var loggedEntry: QSO {
        var q = QSO(timeOn: started ?? Date(), timeOff: Date(), call: call, grid: grid.uppercased(), freqHz: carrierHz ?? 0, mode: "CW", rstSent: rstSent, rstRcvd: rstRcvd,
                    txPower: power.filter { $0.isNumber || $0 == "." }, name: name, comments: notes, myCall: e?.myCall ?? "", myGrid: e?.myGrid ?? "")
        q.qth = qth.isEmpty ? nil : qth
        if keepTranscript { let t = transcript(since: (started ?? Date()).addingTimeInterval(-180)); q.transcript = t.isEmpty ? nil : t }
        return q
    }
    func saveLog() {
        guard let e = e else { return }
        guard source == .radio else { e.flash("Practice contacts are not logged"); return }
        guard Callsign.looksLike(call) else { e.flash("Enter the other station's callsign"); return }
        e.addQso(loggedEntry); logOpen = false; newContact()
    }

    // MARK: composing

    private var vars: [(String, String)] {
        [("MYCALL", (e?.myCall ?? "").uppercased()), ("HISCALL", call), ("MYNAME", myName), ("MYQTH", myQth), ("MYGRID", String((e?.myGrid ?? "").uppercased().prefix(4))),
         ("RST", rstSent), ("POWER", power), ("RIG", rig), ("ANTENNA", antenna)].map { ($0.0, $0.1.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\t", with: " ").uppercased()) }
    }
    private func clean(_ s: String) -> String { String(s.map { $0.isNewline || $0 == "\t" ? " " : $0 }) }
    var sending: String { "wpm=\(Int(wpm)) overall=\(Int(overall)) tone=\(Int(replyTone)) level=\(String(format: "%.2f", drive))" }
    /// Where the reply goes: on the other station's pitch, which puts both on one frequency, or on your own.
    var replyTone: Double { if zeroBeat, let s = receiver?.signal, s.hz > 200, s.hz < 2000 { return s.hz.rounded() }; return ownTone }
    func refreshPreview() {
        guard ready, open else { return }
        seq += 1; preview = nil
        lab.send("PREVIEW \(seq) \(sending)\t\(clean(draft))\t" + vars.map { "\($0.0)=\($0.1)" }.joined(separator: "\t"))
    }
    /// Put a macro in the composer, filled in as far as is known. It is never sent by this.
    func insert(_ m: CwMacro) {
        var t = m.text.uppercased()
        for (k, v) in vars where !v.isEmpty { t = t.replacingOccurrences(of: "{\(k)}", with: v) }
        let d = draft.trimmingCharacters(in: .whitespaces)
        draft = d.isEmpty ? t : d + " " + t
    }
    var draftProblem: String? {
        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Nothing to send" }
        guard let p = preview else { return "Checking…" }
        if !p.missing.isEmpty { return "Fill in: " + p.missing.map { Self.names[$0] ?? $0 }.joined(separator: ", ") }
        if !p.unsupported.isEmpty { return "No Morse code for: " + p.unsupported.joined(separator: " ") }
        if p.chars == 0 { return "Nothing to send" }
        if source == .radio, let m = e?.status?.maxTxS, p.seconds + 1.2 > Double(m) { return "Longer than the \(m) s transmit limit" }
        return nil
    }
    private static let names = ["MYCALL": "your callsign", "HISCALL": "their callsign", "MYNAME": "your name", "MYQTH": "your QTH", "MYGRID": "your grid", "RST": "the report you send", "POWER": "power", "RIG": "rig", "ANTENNA": "antenna"]

    func listen() {
        if listening { stopListening(); return }
        guard !busy, draftProblem == nil || draftProblem?.hasPrefix("Longer") == true, let p = preview else { return }
        speaker.start(); speaker.volume = Float(volume); listening = true
        lab.send("TONE \(sending) loop=0\t\(p.text)")
    }
    private func stopListening() { guard listening else { return }; listening = false; lab.send("ABORT"); if source == .radio { speaker.stop() } }

    // MARK: transmitting

    var armed: Bool { tx?.armed == true }
    /// An over is being prepared, sent or ended (on the radio, or in practice).
    var busy: Bool { source == .practice ? (labState?.own != nil && !listening) : ["preparing", "sending", "aborting", "returning"].contains(tx?.state ?? "") }
    var onAir: Bool { source == .radio && tx?.keyed == true && busy }
    var own: CwOwn? {
        if source == .practice { return listening ? nil : labState?.own }
        return busy ? tx.map { CwOwn(sent: $0.sent, now: $0.now, rest: $0.rest, elapsed: $0.elapsed, total: $0.total) } : nil
    }
    @ObservationIgnored private var aborting = false
    /// Why CW can't be enabled now, in the order the operator would fix it.
    var armProblem: String? {
        guard let e = e, e.running, e.phase == .running, let s = e.status else { return "Start the engine first" }
        if s.kiwi != nil { return "A KiwiSDR can only receive" }
        if e.policy == "receive_only" { return Self.txOff }
        if e.tuner.active { return "The Tuner has the radio. Take it with the button above" }
        if e.lockedOut { return "Transmit is locked out after a safety trip. Check the radio, then re-arm in Operate" }
        if !e.receiving { return "No receive audio from the radio" }
        if let b = s.firmwareTxBlock { return b }
        if let m = s.radioMode, m != "USB" { return "The radio must be in USB (it is in \(m))" }
        return nil
    }
    static let txOff = "Transmit is off for this connection"
    var sendProblem: String? {
        if let p = draftProblem { return p }
        if source == .practice { return nil }
        if let p = armProblem { return p }
        return armed ? nil : "CW transmit is off"
    }
    func arm(test: Bool = false) {
        guard let e = e else { return }
        if let p = armProblem { e.flash(p); return }
        guard validated || test || e.status?.simulated == true else { setupOpen = true; return }
        testArmed = test; testedOver = false
        e.send("CWX arm on")
    }
    func disarm() { testArmed = false; if let e = e, e.running, armed || ["preparing", "sending"].contains(tx?.state ?? "") { e.send("CWX arm off") } }
    /// Send the composer's text. Only the Send button and its shortcut call this.
    func send() {
        guard let e = e, !busy, let p = preview, sendProblem == nil else { return }
        stopListening(); txTone = replyTone; sentDraft = draft; aborting = false
        if source == .practice { lab.send("SEND \(sending) loop=\(pLoop ? 1 : 0)\t\(p.text)") } else { e.send("CWX send \(sending)\t\(p.text)") }
        draft = ""
    }
    /// Add the composer's text to the over being sent.
    func addToOver() {
        guard let e = e, source == .radio, tx?.state == "sending", draftProblem == nil, let p = preview else { return }
        e.send("CWX add \(p.text)"); sentDraft += " " + draft; draft = ""
    }
    /// Stop whatever is being sent, by this tab or anything else.
    func abort() {
        stopListening(); aborting = true
        if source == .practice { lab.send("ABORT") }
        guard let e = e, e.running else { return }
        e.send("CWX abort")
        if e.transmitting && !busy { e.halt() }
    }
    private func transmitState(_ m: CwTxMsg) {
        let was = tx; tx = m
        guard source == .radio else { return }
        if ["sending", "aborting", "returning"].contains(m.state) { writeOut(m.sent + m.now, hz: txTone) }
        let ended = ["done", "aborted", "refused", "fault"].contains(m.state)
        guard ended, let w = was, w.state != m.state else { return }
        if m.state == "done" { if testArmed { testedOver = true } }
        else {
            if draft.isEmpty { draft = sentDraft }      // nothing typed is lost
            if m.state != "aborted", let why = m.why { e?.flash("CW: \(why)") }
        }
        if outLine != nil, !(m.sent + m.now).isEmpty { writeOut(m.sent + m.now, hz: txTone) }
        finishOut(m.state == "done" ? nil : (m.why ?? "stopped"))
    }
    private func writeOut(_ t: String, hz: Double) {
        guard !t.isEmpty else { return }
        let chars = t.map { CwChar(id: 0, t: String($0), sure: true, code: "") }
        if let id = outLine, let i = lines.lastIndex(where: { $0.id == id }) { if lines[i].chars != chars { lines[i].chars = chars } }
        else {
            let id = nextId(); outLine = id; append(CwLine(id: id, time: Date(), mine: true, hz: hz, chars: chars))
            if source == .practice { freshLine = true }   // your own sending, read back, is a line of its own
        }
    }
    private func finishOut(_ note: String?) {
        if let id = outLine, let n = note, let i = lines.lastIndex(where: { $0.id == id }) { lines[i].note = n }
        outLine = nil; freshLine = true
    }

    /// What is going on, in the words of the status bar. Never says "receiving" unless audio is arriving.
    var state: (text: String, color: Color) {
        if source == .practice {
            if busy { return ("Practice: sending to the speaker", Theme.purple) }
            return ("Practice: " + (labState?.kind.isEmpty == false ? listeningState : "stopped"), Theme.purple)
        }
        guard let e = e, e.running else { return ("Disconnected", Theme.text3) }
        if tx?.unknown == true { return ("UNKNOWN: may be transmitting", Theme.red) }
        switch tx?.state ?? "" {
        case "preparing": return ("Preparing to transmit", Theme.amber)
        case "sending": return ("TRANSMITTING", Theme.red)
        case "aborting": return ("Stopping", Theme.red)
        case "returning": return ("Returning to receive", Theme.amber)
        default: break
        }
        if e.transmitting { return ("Another program is transmitting", Theme.red) }
        if let k = e.kiwiTrouble { return (k.ended ? "Receiver unavailable" : "Reconnecting", Theme.amber) }
        if e.phase == .starting || e.status?.connected != true { return ("Connecting", Theme.amber) }
        if e.lockedOut || tx?.state == "fault" { return ("Fault: " + (tx?.why ?? "transmit locked out"), Theme.red) }
        if !e.receiving || Date().timeIntervalSince(receiverAt) > 3 { return ("No receive audio", Theme.amber) }
        return (listeningState, receiver?.state == "decoding" ? Theme.green : Theme.cyan)
    }
    private var listeningState: String { switch receiver?.state ?? "" { case "decoding": return "Decoding"; case "acquiring": return "Acquiring signal"; default: return "Receiving" } }

    // MARK: practice

    func startPractice() {
        clearConversation(); facts = nil; newContact(); pGuess = ""; selectedTone = nil
        lab.send(settings(fall: true))
        lab.send("SIM kind=\(pKind) wpm=\(Int(pWpm)) overall=\(pOverall >= 2 ? Int(pOverall) : 0) tone=\(Int(pTone)) snr=\(Int(pSnr)) noise=\(String(format: "%.3f", pNoise)) drift=\(Int(pDrift)) fade=\(Int(pFade)) period=6 "
                 + "jitter=\(String(format: "%.2f", pJitter)) crashes=\(Int(pCrashes)) qrm=\(pQrm) hide=\(pHide ? 1 : 0)\t\(clean(pText).uppercased())")
    }
    func stopPractice() { if busy { aborting = true }; lab.send("STOP") }
    /// Play a recording through the decoder: a WAV file from the Logbook's recorder, or any other.
    func openWav(fast: Bool) {
        let p = NSOpenPanel(); p.title = "Decode a recording"; p.allowedContentTypes = [.wav]; p.allowsMultipleSelection = false
        guard p.runModal() == .OK, let url = p.url else { return }
        clearConversation(); facts = nil
        lab.send("WAV fast=\(fast ? 1 : 0)\t\(url.path)")
    }
    func exportWav() {
        let p = NSSavePanel(); p.title = "Save this practice as sound"; p.nameFieldStringValue = "cw-practice.wav"; p.allowedContentTypes = [.wav]
        guard p.runModal() == .OK, let url = p.url else { return }
        try? FileManager.default.removeItem(at: url)   // the panel has asked about replacing it
        lab.send("EXPORT \(url.path)")
    }
    /// How much of what was sent you typed correctly: the words in common, in order.
    var practiceScore: String? {
        guard let a = labState?.answer, !a.isEmpty, !pGuess.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        let x = a.split(separator: " ").map(String.init), y = pGuess.uppercased().split(whereSeparator: \.isWhitespace).map(String.init)
        var t = [[Int]](repeating: [Int](repeating: 0, count: y.count + 1), count: x.count + 1)
        for i in 1...x.count { for j in 1...max(1, y.count) where j <= y.count { t[i][j] = x[i - 1] == y[j - 1] ? t[i - 1][j - 1] + 1 : max(t[i - 1][j], t[i][j - 1]) } }
        return "\(t[x.count][y.count]) of \(x.count) words"
    }
}
