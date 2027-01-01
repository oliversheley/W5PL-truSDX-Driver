import SwiftUI
import AppKit
import AVFoundation

// MARK: - Tuner (expert receive): manual tuning, modes, band sweep and scanner
//
// While the Tuner tab is open it owns the radio: the engine refuses to transmit, WSJT-X gets no audio and no dial
// changes (so it decodes and spots nothing wrong), and Hamlib cannot tune. Other tabs (Logbook, Map, Tools,
// Settings) leave the radio where it is; opening Operate sets USB again and tunes back to where WSJT-X was. The radio sends only ~3.9 kHz of audio, so a whole-band picture is built by
// sweeping: tune, wait for the audio to settle, take a spectrum, move on.

struct TunerMemory: Codable, Identifiable, Hashable {
    var id = UUID()
    var name: String
    var hz: UInt64
    var mode: String
}

struct SweepPeak: Hashable {
    let hz: UInt64
    let db: Double
}

struct ScanHit: Identifiable {
    let id = UUID()
    let time: Date
    let hz: UInt64
    let mode: String
    let snr: Double
}

/// Short-wave broadcast bands and other receive-only ranges offered beside the amateur bands.
struct ListenBand: Identifiable, Hashable {
    var id: String { name }
    let name: String
    let lowHz: UInt64
    let highHz: UInt64
    let mode: String
    static let all: [ListenBand] = [
        ListenBand(name: "MW", lowHz: 530_000, highHz: 1_700_000, mode: "AM"),
        ListenBand(name: "49m", lowHz: 5_900_000, highHz: 6_200_000, mode: "AM"),
        ListenBand(name: "41m", lowHz: 7_200_000, highHz: 7_450_000, mode: "AM"),
        ListenBand(name: "31m", lowHz: 9_400_000, highHz: 9_900_000, mode: "AM"),
        ListenBand(name: "25m", lowHz: 11_600_000, highHz: 12_100_000, mode: "AM"),
        ListenBand(name: "19m", lowHz: 15_100_000, highHz: 15_800_000, mode: "AM"),
    ]
}

@Observable
final class Tuner {
    @ObservationIgnored weak var e: Engine?

    static let modes = ["USB", "LSB", "CW", "AM", "FM"]
    static let steps: [UInt64] = [10, 100, 1_000, 5_000, 10_000, 100_000]
    /// Bands the fitted low-band module filters (80-20 m). Elsewhere the radio still receives, unfiltered and weaker.
    static let moduleRange: ClosedRange<UInt64> = 3_500_000...14_350_000
    static let starterMemories: [TunerMemory] = [
        TunerMemory(name: "WWV", hz: 5_000_000, mode: "AM"),
        TunerMemory(name: "WWV", hz: 10_000_000, mode: "AM"),
        TunerMemory(name: "WWV", hz: 15_000_000, mode: "AM"),
        TunerMemory(name: "CHU Canada", hz: 7_850_000, mode: "USB"),
        TunerMemory(name: "NCDXF beacons 20 m", hz: 14_100_000, mode: "CW"),
        TunerMemory(name: "60 m channel 1", hz: 5_330_500, mode: "USB"),
        TunerMemory(name: "40 m SSB", hz: 7_200_000, mode: "LSB"),
        TunerMemory(name: "20 m SSB", hz: 14_230_000, mode: "USB"),
        TunerMemory(name: "Maritime Mobile Net", hz: 14_300_000, mode: "USB"),
        TunerMemory(name: "Hurricane Watch Net", hz: 14_325_000, mode: "USB"),
        TunerMemory(name: "75 m SSB", hz: 3_900_000, mode: "LSB"),
    ]

    // Ownership
    var active = false
    var savedHz: UInt64?

    // Tuning
    var step: UInt64 = 1_000
    var wantMode = "USB"
    /// Modes the radio ignored when asked over USB (nG keeps its mode for MD4 and MD5: no FM or AM from the Mac).
    var refused: Set<String> = []
    var entry = ""
    var entering = false

    // Measurements
    /// Strongest signal over the noise floor in the 300-2700 Hz passband (dB), from the latest spectrum.
    var snr: Double?
    @ObservationIgnored private var collectAfter: Date?
    @ObservationIgnored private var collected: [[Double]] = []

    // Band sweep
    var sweep: [Double] = []
    var sweepLo: UInt64 = 0
    var sweepColHz: UInt64 = 500
    var sweeping = false
    var sweepProgress = 0.0
    var lastSweep: Date?

    // Scanner
    enum Kind: Int { case range = 0, memories = 1, band = 2 }
    var kind: Kind = .range
    var fromMHz = "14.150"
    var toMHz = "14.350"
    var stepKHz = 5.0
    var dwell = 5.0
    var squelch = 15.0
    var scanning = false
    var paused = false
    var scanStatus = ""
    var stoppedOn: UInt64?
    var hits: [ScanHit] = []
    var lockouts: Set<UInt64> = []
    var memories: [TunerMemory] { didSet { saveMemories() } }
    var memoryName = ""
    var naming = false
    @ObservationIgnored private var task: Task<Void, Never>?

    // Voice (push-to-talk)
    var voiceArmed = false
    var talking = false
    var latch = false
    var micGain: Double = UserDefaults.standard.object(forKey: "micGain") as? Double ?? 1.0 { didSet { UserDefaults.standard.set(micGain, forKey: "micGain"); voice.gain = Float(micGain) } }
    var micLevel: Float = 0
    var talkSince: Date?
    @ObservationIgnored let voice = VoiceCapture()
    /// The Kiwi-style wide view (live Kiwi waterfall, or the sweep with the radio).
    let wide = WideScope()
    @ObservationIgnored private var keyMonitor: Any?
    @ObservationIgnored private var resignObserver: Any?
    /// The push-to-talk key: ` (backtick, under Esc). keyCode 50 on ANSI and ISO keyboards.
    static let pttKeyCode: UInt16 = 50
    @ObservationIgnored private var skipRequested = false

    init() {
        if let data = UserDefaults.standard.data(forKey: "tunerMemories"),
           let list = try? JSONDecoder().decode([TunerMemory].self, from: data) {
            memories = list
        } else {
            memories = Tuner.starterMemories
        }
    }
    private func saveMemories() {
        if let data = try? JSONEncoder().encode(memories) { UserDefaults.standard.set(data, forKey: "tunerMemories") }
    }

    // MARK: Ownership

    func enter() {
        guard let e = e, !active else { return }
        if e.transmitting {
            e.flash("Wait for the transmission to end before opening the Tuner")
            DispatchQueue.main.async { e.tab = .operate }
            return
        }
        savedHz = e.dial
        active = true
        wantMode = e.status?.radioMode ?? "USB"
        if e.running {
            e.send("TUNER on")
            if e.wsjtxLive { e.send("WSJTX_HALT") }
            e.applyFieldMode()
            e.note("Tuner has the radio: transmit locked, WSJT-X paused", .app)
            if e.useKiwi { wideFit() }
        }
    }

    /// Another tab than Operate opened: the radio stays where it is (frequency and mode), still receive only.
    /// Voice is disarmed (its push-to-talk lives on this tab) and a scan or sweep stops, so nothing retunes or
    /// transmits while you're looking elsewhere.
    func leaveTab() {
        guard let e = e, active else { return }
        disarmVoice()
        stopAll()
        wideOff()
        if e.running { e.note("Tuner keeps the radio on \(Tuner.mhz(e.dial)) MHz \(e.status?.radioMode ?? ""); open Operate to hand it back to WSJT-X", .app) }
    }

    /// `keepDial`: stay on this frequency (the CW Messenger took the radio) instead of going back to WSJT-X's.
    func exit(keepDial: Bool = false) {
        guard let e = e, active else { return }
        disarmVoice()
        stopAll()
        wideOff()
        active = false
        wantMode = "USB"
        if e.running {
            e.send("TUNER off")   // the engine sets USB and refuses transmit until the radio confirms it
            if let hz = savedHz, !keepDial { e.tune(hz) }
            e.applyFieldMode()
            e.note("Tuner released the radio: USB, \(keepDial ? "staying on" : "back to") \(Tuner.mhz(keepDial ? e.dial : savedHz ?? e.dial)) MHz", .app)
        }
    }

    /// Stop any scan or sweep (engine stopping, tab closing, or the operator pressing Stop).
    func stopAll() {
        task?.cancel(); task = nil
        scanning = false; paused = false; sweeping = false
        stoppedOn = nil; scanStatus = ""
        collectAfter = nil; collected = []
    }

    // MARK: Voice

    /// The sideband by convention: LSB below 10 MHz, USB above (60 m is USB but voice there is not offered).
    static func conventionalSideband(_ hz: UInt64) -> String { hz < 10_000_000 ? "LSB" : "USB" }

    func armVoice() {
        guard let e = e else { return }
        guard e.running else { e.flash("Start the engine first"); return }
        guard e.txEnabled else { e.flash("Turn on Enable TX on the Operate tab (stop the engine first), then arm voice"); return }
        VoiceCapture.authorize { [weak self] ok in
            guard let self = self, let e = self.e else { return }
            guard ok else { e.flash("BierWave has no microphone access: allow it in System Settings › Privacy & Security › Microphone"); return }
            self.voice.gain = Float(self.micGain)
            self.voice.onLevel = { [weak self] p in DispatchQueue.main.async { self?.micLevel = p } }
            self.voice.onBlock = { [weak self] b in
                let line = VoiceCapture.line(b)
                DispatchQueue.main.async { self?.e?.send(line) }
            }
            do { try self.voice.start() } catch { e.flash(error.localizedDescription); return }
            e.send("PHONE on")
            let sb = Tuner.conventionalSideband(e.dial)
            if self.currentMode != sb { self.setMode(sb) }
            self.voiceArmed = true
            self.installKeyPTT()
            e.note("Voice armed: push to talk from the Tuner, or hold the ` key (WSJT-X stays locked out)", .app)
        }
    }
    func disarmVoice() {
        guard voiceArmed else { return }
        removeKeyPTT()
        talk(false)
        voice.stop()
        voiceArmed = false; micLevel = 0
        if e?.running == true { e?.send("PHONE off") }
    }
    /// Push-to-talk. The engine checks the licence's phone segments, the sideband and the radio's mode before keying.
    func talk(_ on: Bool) {
        guard let e = e, voiceArmed, on != talking else { return }
        talking = on
        voice.sending = on
        e.send(on ? "PTT on" : "PTT off")
        talkSince = on ? Date() : nil
        if !on { voice.sending = false }
    }
    /// Hold ` to talk (or press to toggle with Latch). Only while BierWave is the active app and not typing in a
    /// field; key repeat is ignored; switching away from the window releases it, so a key can never stay down.
    private func installKeyPTT() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { [weak self] ev in
            guard let self = self, self.voiceArmed, ev.keyCode == Tuner.pttKeyCode,
                  ev.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return ev }
            if NSApp.keyWindow?.firstResponder is NSText { return ev }   // typing a frequency or a name
            if ev.type == .keyDown {
                if !ev.isARepeat {
                    if self.latch { self.talk(!self.talking) }
                    else if self.voiceBlock == nil || self.talking { self.talk(true) }
                    else { self.e?.flash("Not here: \(self.voiceBlock ?? "")") }
                }
            } else if !self.latch {
                self.talk(false)
            }
            return nil   // the key is push-to-talk, not a character
        }
        resignObserver = NotificationCenter.default.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: .main) { [weak self] _ in
            if self?.latch == false { self?.talk(false) }
        }
    }
    private func removeKeyPTT() {
        if let m = keyMonitor { NSEvent.removeMonitor(m) }
        if let o = resignObserver { NotificationCenter.default.removeObserver(o) }
        keyMonitor = nil; resignObserver = nil
    }

    /// Why voice would be refused here, from the engine (nil: the dial and sideband are inside your phone privileges).
    var voiceBlock: String? { e?.status?.phoneBlock }
    var onAir: Bool { e?.status?.phoneKeyed == true }

    // MARK: Tuning

    func tune(_ hz: UInt64) {
        guard let e = e else { return }
        guard (100_000...30_000_000).contains(hz) else { e.flash("The radio tunes 0.1 to 30 MHz"); return }
        e.tune(hz)
        wideFollow(hz)
    }
    func nudge(_ steps: Int) {
        guard let e = e else { return }
        let d = Int64(e.dial) + Int64(steps) * Int64(step)
        tune(UInt64(max(100_000, d)))
    }
    func setMode(_ m: String) {
        guard let e = e else { return }
        guard e.running else { e.flash("Start the engine first"); return }
        wantMode = m
        e.send("MODE \(m.lowercased())")
        // The engine reads the mode back; if the radio kept another, say so and mark the button.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
            guard let self = self, let e = self.e, self.active, self.wantMode == m, let now = e.status?.radioMode else { return }
            if now != m {
                self.refused.insert(m); self.wantMode = now
                e.flash("The radio stayed in \(now): it does not accept \(m) over USB. Choose \(m) on the radio itself.")
                e.note("Radio ignored the change to \(m) (still \(now))", .warning)
            } else { self.refused.remove(m) }
        }
    }
    func applyEntry() {
        entering = false
        let t = entry.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
        guard let v = Double(t), v > 0 else { e?.flash("Not a frequency"); return }
        // Below 100: MHz; below 100 000: kHz; otherwise Hz.
        tune(UInt64((v < 100 ? v * 1e6 : (v < 100_000 ? v * 1e3 : v)).rounded()))
    }
    func band(_ b: Band) {
        if let m = Modes.dials["FT8"]?[b.name], b.name != "60m" {
            // The phone end is where voices are; near the digital spots otherwise.
            let phone: [String: UInt64] = ["160m": 1_900_000, "80m": 3_850_000, "40m": 7_200_000, "20m": 14_230_000,
                                           "17m": 18_140_000, "15m": 21_300_000, "12m": 24_960_000, "10m": 28_400_000]
            tune(phone[b.name] ?? m)
            setModeIfRunning(b.lowHz < 10_000_000 ? "LSB" : "USB")
        } else {
            tune(b.lowHz)
            setModeIfRunning("USB")
        }
    }
    func listen(_ b: ListenBand) {
        tune((b.lowHz + b.highHz) / 2 / 5_000 * 5_000)
        setModeIfRunning(b.mode)
    }
    /// AM the radio will not take over USB is still heard in USB with the dial on the carrier.
    private func setModeIfRunning(_ m: String) {
        guard e?.running == true else { return }
        let use = refused.contains(m) ? (m == "AM" ? "USB" : nil) : m
        if let u = use, u != currentMode { setMode(u) }
    }
    /// Click on the live spectrum: put that audio offset where the mode is heard best.
    func clickTune(offsetHz: Double) {
        guard let e = e else { return }
        let dial = Double(e.dial)
        let target: Double
        switch e.status?.radioMode ?? wantMode {
        case "LSB": target = dial - offsetHz + 1_000
        case "CW": target = dial + offsetHz - 700
        case "AM", "FM": e.flash("In AM and FM the spectrum shows demodulated audio: tune with the dial"); return
        default: target = dial + offsetHz - 1_000
        }
        tune(UInt64(max(100_000, (target / 10).rounded() * 10)))
    }
    var outsideModule: Bool { !Tuner.moduleRange.contains(e?.dial ?? 0) }

    // MARK: Measuring

    /// Every spectrum while the Tuner is open (512 bins over 0-3.9 kHz of audio, in dB).
    func spectrum(_ db: [Double]) {
        snr = Tuner.signal(db)
        // Push-to-talk that the engine refused or ended (time limit, stalled mic, out of privileges): stop sending.
        if talking, !onAir, let since = talkSince, Date().timeIntervalSince(since) > 2.5 {
            if let why = e?.status?.txRefused ?? voiceBlock { e?.flash("Not transmitted: \(why)") }
            talk(false)
        }
        if let after = collectAfter, Date() >= after { collected.append(db) }
    }
    /// Strongest signal above the median (the noise floor) between 300 and 2700 Hz of audio. Bins are ~7.6 Hz
    /// wide; averaging 5 neighbours (~40 Hz) keeps single noise spikes from looking like signals (on the dummy
    /// load the raw maximum sat 14-17 dB above the median on noise alone).
    static func signal(_ db: [Double]) -> Double? {
        guard db.count > 16 else { return nil }
        let lo = Tuner.bin(300, db.count), hi = min(db.count - 1, Tuner.bin(2_700, db.count))
        guard hi > lo + 8 else { return nil }
        var smooth: [Double] = []
        for i in (lo + 2)...(hi - 2) { smooth.append((db[i - 2] + db[i - 1] + db[i] + db[i + 1] + db[i + 2]) / 5) }
        let sorted = smooth.sorted()
        return (sorted.last ?? 0) - sorted[sorted.count / 2]
    }
    static func bin(_ hz: Double, _ count: Int) -> Int { max(0, min(count - 1, Int(hz / Engine.spanHz * Double(count)))) }

    /// Tune, let the audio settle, then return each bin's average over the next spectra.
    @MainActor private func measure(_ hz: UInt64) async -> [Double]? {
        guard let e = e, e.running else { return nil }
        e.tune(hz)
        collected = []
        collectAfter = Date().addingTimeInterval(0.45)   // the radio retunes and its filters settle
        let deadline = Date().addingTimeInterval(2.0)
        while !Task.isCancelled && Date() < deadline && collected.count < 2 {
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        collectAfter = nil
        guard !Task.isCancelled, let first = collected.first else { return nil }
        var sum = first
        var n = 1.0
        for f in collected.dropFirst() where f.count == sum.count { for i in 0..<f.count { sum[i] += f[i] }; n += 1 }
        collected = []
        return sum.map { $0 / n }
    }

    // MARK: Band sweep

    /// Sweep the band the radio is on (or 400 kHz around the dial outside the amateur bands) in 3 kHz steps,
    /// keeping 500 Hz columns. About 0.6-1 s per step; the radio returns to the starting frequency afterwards.
    func startSweep() {
        guard let e = e else { return }
        guard e.running else { e.flash("Start the engine first"); return }
        stopAll()
        let dial = e.dial
        var lo: UInt64, hi: UInt64
        if let b = Band.of(dial) { lo = b.lowHz; hi = b.highHz } else { lo = dial > 200_000 ? dial - 200_000 : 100_000; hi = dial + 200_000 }
        if hi - lo > 400_000 { lo = dial > 200_000 ? max(lo, dial - 200_000) : lo; hi = min(hi, lo + 400_000) }
        let stepHz: UInt64 = 3_000, cols = 6
        let steps = Int((hi - lo) / stepHz) + 1
        sweepLo = lo; sweepColHz = stepHz / UInt64(cols)
        sweep = Array(repeating: -.infinity, count: steps * cols)
        sweeping = true; sweepProgress = 0
        let modeBefore = e.status?.radioMode ?? wantMode
        if modeBefore != "USB" { setMode("USB") }   // the sweep reads RF as upper-sideband audio
        task = Task { @MainActor [weak self] in
            guard let self = self else { return }
            for i in 0..<steps {
                if Task.isCancelled { break }
                guard let f = await self.measure(lo + UInt64(i) * stepHz) else { if Task.isCancelled { break } else { continue } }
                for k in 0..<cols {
                    // Audio 200-3200 Hz in 500 Hz columns: the USB passband the radio passes cleanly.
                    let a = Tuner.bin(200 + Double(k) * 500, f.count), b = Tuner.bin(700 + Double(k) * 500, f.count)
                    self.sweep[i * cols + k] = f[a..<max(a + 1, b)].max() ?? -120
                }
                self.sweepProgress = Double(i + 1) / Double(steps)
            }
            let finished = !Task.isCancelled
            self.sweeping = false
            if finished { self.lastSweep = Date() }
            self.tune(dial)
            if modeBefore != "USB" { self.setMode(modeBefore) }
            self.task = nil
        }
    }
    /// The strongest places on the last sweep: well above its median, merged within 3 kHz, strongest first.
    var peaks: [SweepPeak] {
        let vals = sweep.filter { $0.isFinite }
        guard vals.count > 8 else { return [] }
        let floor = vals.sorted()[vals.count / 2]
        var out: [SweepPeak] = []
        for (i, v) in sweep.enumerated() where v.isFinite && v > floor + squelch {
            let hz = sweepLo + UInt64(i) * sweepColHz + 200
            if let last = out.last, hz - last.hz < 3_000 { if v > last.db { out[out.count - 1] = SweepPeak(hz: last.hz, db: v) }; continue }
            out.append(SweepPeak(hz: hz, db: v))
        }
        return Array(out.sorted { $0.db > $1.db }.prefix(12))
    }
    var sweepFloor: Double? {
        let vals = sweep.filter { $0.isFinite }
        return vals.isEmpty ? nil : vals.sorted()[vals.count / 2]
    }

    // MARK: Scanner

    func startScan() {
        guard let e = e else { return }
        guard e.running else { e.flash("Start the engine first"); return }
        var list: [(hz: UInt64, mode: String?)] = []
        switch kind {
        case .range:
            guard let f = Double(fromMHz), let t = Double(toMHz), t > f, stepKHz >= 0.1 else { e.flash("Set From, To (MHz) and Step"); return }
            var hz = f * 1e6
            while hz <= t * 1e6 && list.count < 4_000 { list.append((hz: UInt64(hz.rounded()), mode: nil)); hz += stepKHz * 1e3 }
        case .memories:
            list = memories.map { (hz: $0.hz, mode: Optional($0.mode)) }
        case .band:
            // Stop on the sweep's peaks, centred for USB (signal ~1 kHz into the passband).
            list = peaks.sorted { $0.hz < $1.hz }.map { (hz: $0.hz > 1_000 ? $0.hz - 1_000 : $0.hz, mode: Optional("USB")) }
            if list.isEmpty { e.flash("Sweep the band first: its peaks are what Band scans"); return }
        }
        guard !list.isEmpty else { e.flash("Nothing to scan"); return }
        stopAll()
        scanning = true
        task = Task { @MainActor [weak self] in
            guard let self = self else { return }
            var i = 0
            while !Task.isCancelled && self.scanning {
                if self.paused { try? await Task.sleep(nanoseconds: 200_000_000); continue }
                let item = list[i % list.count]; i += 1
                if self.lockouts.contains(item.hz) {
                    if list.allSatisfy({ self.lockouts.contains($0.hz) }) { self.scanStatus = "Everything is locked out"; self.scanning = false; break }
                    continue
                }
                if let m = item.mode, m != (self.e?.status?.radioMode ?? self.wantMode) {
                    self.setMode(m)
                    try? await Task.sleep(nanoseconds: 300_000_000)
                }
                self.stoppedOn = nil
                self.scanStatus = "\(Tuner.mhz(item.hz)) · \((i - 1) % list.count + 1) of \(list.count)"
                guard let f = await self.measure(item.hz) else { continue }
                let s = Tuner.signal(f) ?? 0
                guard s >= self.squelch else { continue }
                self.hits.insert(ScanHit(time: Date(), hz: item.hz, mode: item.mode ?? self.wantMode, snr: s), at: 0)
                if self.hits.count > 200 { self.hits.removeLast(self.hits.count - 200) }
                self.stoppedOn = item.hz
                self.skipRequested = false
                var end = Date().addingTimeInterval(self.dwell)
                while !Task.isCancelled && self.scanning && !self.skipRequested && Date() < end {
                    self.scanStatus = "Stopped on signal · \(Tuner.mhz(item.hz)) · \(String(format: "%.0f", max(0, end.timeIntervalSinceNow))) s"
                    if self.paused { end = Date().addingTimeInterval(self.dwell); self.scanStatus = "Paused on \(Tuner.mhz(item.hz))" }
                    try? await Task.sleep(nanoseconds: 200_000_000)
                }
            }
            self.task = nil
        }
    }
    func skip() { skipRequested = true }
    func lockOut() {
        if let hz = stoppedOn { lockouts.insert(hz); e?.flash("Locked out \(Tuner.mhz(hz)) MHz for this session") }
        skip()
    }
    func saveCurrent() {
        guard let e = e else { return }
        let name = memoryName.trimmingCharacters(in: .whitespaces)
        memories.append(TunerMemory(name: name.isEmpty ? "\(Tuner.mhz(e.dial)) \(currentMode)" : name, hz: e.dial, mode: currentMode))
        memoryName = ""; naming = false
    }
    func recall(_ m: TunerMemory) {
        tune(m.hz)
        setModeIfRunning(m.mode)
    }
    var currentMode: String { e?.status?.radioMode ?? wantMode }

    static func mhz(_ hz: UInt64) -> String { String(format: "%.4f", Double(hz) / 1e6) }
}

// MARK: - Microphone

/// Captures the Mac's microphone as 48 kHz mono float, applies the operator's gain and a soft limiter, and hands
/// 20 ms blocks (960 samples) to `onBlock` while `sending` is on. Runs while voice is armed, so pressing
/// push-to-talk starts audio at once; the input meter works whether or not it is sending.
final class VoiceCapture {
    private let engine = AVAudioEngine()
    private var converter: AVAudioConverter?
    private let out = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false)!
    private var pending: [Float] = []
    private let lock = NSLock()
    private var _sending = false
    private var _gain: Float = 1
    var onBlock: (([Float]) -> Void)?
    var onLevel: ((Float) -> Void)?
    var sending: Bool { get { lock.withLock { _sending } } set { lock.withLock { _sending = newValue; if !newValue { pending.removeAll() } } } }
    var gain: Float { get { lock.withLock { _gain } } set { lock.withLock { _gain = newValue } } }
    private(set) var running = false

    static func authorize(_ done: @escaping (Bool) -> Void) {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: done(true)
        case .notDetermined: AVCaptureDevice.requestAccess(for: .audio) { ok in DispatchQueue.main.async { done(ok) } }
        default: done(false)
        }
    }

    func start() throws {
        guard !running else { return }
        let input = engine.inputNode
        let inFormat = input.outputFormat(forBus: 0)
        guard inFormat.sampleRate > 0, let conv = AVAudioConverter(from: inFormat, to: out) else {
            throw NSError(domain: "BierWave", code: 1, userInfo: [NSLocalizedDescriptionKey: "No microphone input is available"])
        }
        converter = conv
        input.installTap(onBus: 0, bufferSize: 1024, format: inFormat) { [weak self] buffer, _ in self?.process(buffer) }
        engine.prepare()
        try engine.start()
        running = true
    }
    func stop() {
        guard running else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        running = false
        sending = false
    }

    private func process(_ buffer: AVAudioPCMBuffer) {
        guard let conv = converter else { return }
        let ratio = out.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 64)
        guard let outBuf = AVAudioPCMBuffer(pcmFormat: out, frameCapacity: capacity) else { return }
        var given = false
        var err: NSError?
        conv.convert(to: outBuf, error: &err) { _, status in
            if given { status.pointee = .noDataNow; return nil }
            given = true; status.pointee = .haveData; return buffer
        }
        guard err == nil, let ch = outBuf.floatChannelData?[0] else { return }
        let n = Int(outBuf.frameLength)
        let g = gain
        var peak: Float = 0
        var samples = [Float](repeating: 0, count: n)
        for i in 0..<n {
            // Soft limiter: linear to 0.7, then a tanh knee towards 0.95 so peaks never hard-clip the radio.
            var v = ch[i] * g
            let a = abs(v)
            if a > 0.7 { v = (v < 0 ? -1 : 1) * (0.7 + 0.25 * tanhf((a - 0.7) / 0.25)) }
            samples[i] = v
            peak = max(peak, abs(v))
        }
        onLevel?(peak)
        lock.lock()
        guard _sending else { lock.unlock(); return }
        pending.append(contentsOf: samples)
        var blocks: [[Float]] = []
        while pending.count >= 960 { blocks.append(Array(pending.prefix(960))); pending.removeFirst(960) }
        lock.unlock()
        for b in blocks { onBlock?(b) }
    }

    static func line(_ samples: [Float]) -> String {
        var data = Data(capacity: samples.count * 4)
        for v in samples { var le = v.bitPattern.littleEndian; withUnsafeBytes(of: &le) { data.append(contentsOf: $0) } }
        return "VOICE " + data.base64EncodedString()
    }
}

// MARK: - View

struct TunerTab: View {
    @Bindable var e: Engine
    var t: Tuner { e.tuner }
    var body: some View {
        VStack(spacing: 10) {
            banner
            // Laid out like a KiwiSDR page: the wide waterfall across the top, the receiver's own audio below it,
            // and the control panel on the right.
            HStack(alignment: .top, spacing: 12) {
                VStack(spacing: 10) {
                    TunerWide(e: e, t: t).frame(minHeight: 300).layoutPriority(1)
                    TunerLive(e: e, t: t).frame(minHeight: 190, maxHeight: 250)
                    TunerListen(e: e, t: t)
                }
                ScrollView {
                    VStack(spacing: 12) {
                        TunerDial(e: e, t: t)
                        TunerModes(e: e, t: t)
                        TunerBands(e: e, t: t)
                        TunerScanner(e: e, t: t)
                        TunerMemories(e: e, t: t)
                        TunerHits(t: t)
                        TunerTalk(e: e, t: t)
                    }
                }
                .scrollIndicators(.never)
                .frame(width: 330)
            }
        }
    }
    var banner: some View {
        HStack(spacing: 10) {
            Image(systemName: "dial.medium").foregroundStyle(Theme.amber)
            if e.running && t.voiceArmed {
                Text("Tuner has the radio, voice armed.").fontWeight(.semibold)
                + Text(" Only push-to-talk can transmit, inside your phone privileges. WSJT-X stays locked out. Other tabs disarm voice and keep the frequency; Operate sets USB and tunes back to \(Tuner.mhz(t.savedHz ?? e.dial)) MHz for WSJT-X.")
            } else if e.running {
                Text("Tuner has the radio.").fontWeight(.semibold)
                + Text(" Transmit is locked and WSJT-X gets no audio. Logbook, Map, Tools and Settings keep this frequency; Operate sets USB and tunes back to WSJT-X's \(Tuner.mhz(t.savedHz ?? e.dial)) MHz.")
            } else {
                Text("Start the engine to tune the radio from here.").fontWeight(.semibold)
            }
            Spacer(minLength: 8)
            if e.running {
                Button("Back to Operate") { e.tab = .operate }.buttonStyle(.bordered).controlSize(.small)
            } else {
                Button("Start engine") { e.start() }.buttonStyle(.borderedProminent).tint(Theme.blue).controlSize(.small)
            }
        }
        .font(.system(size: 12.5))
        .foregroundStyle(Color(red: 1, green: 0.9, blue: 0.6))
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 9).fill(Theme.amber.opacity(0.12)))
        .overlay(RoundedRectangle(cornerRadius: 9).stroke(Theme.amber.opacity(0.45)))
    }
}

struct TunerDial: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Frequency", icon: "dial.medium", iconColor: Theme.cyan) {
            Button { t.entry = String(format: "%.6f", Double(e.dial) / 1e6); t.entering = true } label: {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(String(format: "%llu.%03llu", e.dial / 1_000_000, (e.dial / 1000) % 1000))
                        .font(.system(size: 36, weight: .semibold, design: .rounded).monospacedDigit())
                    Text(String(format: ".%03llu", e.dial % 1000)).font(.system(size: 24, design: .rounded).monospacedDigit()).foregroundStyle(Theme.text2)
                    Text("MHz").font(.system(size: 14, weight: .medium)).foregroundStyle(Theme.text2)
                    Spacer(minLength: 0)
                    Text(t.currentMode).font(.system(size: 13, weight: .bold)).padding(.horizontal, 8).padding(.vertical, 3)
                        .background(RoundedRectangle(cornerRadius: 6).fill(Theme.blue.opacity(0.3)))
                }
                .lineLimit(1).minimumScaleFactor(0.7)
                .padding(.horizontal, 10).padding(.vertical, 6)
                .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset))
            }
            .buttonStyle(.plain)
            .help("Click to type a frequency: MHz (7.185), kHz (7185) or Hz")
            .popover(isPresented: $t.entering) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Go to (MHz, kHz or Hz)").font(.headline)
                    TextField("10000 or 7.185", text: $t.entry).frame(width: 180).onSubmit { t.applyEntry() }
                    HStack { Spacer(); Button("Cancel") { t.entering = false }; Button("Tune") { t.applyEntry() }.keyboardShortcut(.defaultAction) }
                }
                .padding(14)
            }
            HStack(spacing: 8) {
                Button { t.nudge(-1) } label: { Image(systemName: "minus").frame(maxWidth: .infinity, minHeight: 30) }
                    .keyboardShortcut(.downArrow, modifiers: .command).help("Down one step (⌘↓)")
                Button { t.nudge(1) } label: { Image(systemName: "plus").frame(maxWidth: .infinity, minHeight: 30) }
                    .keyboardShortcut(.upArrow, modifiers: .command).help("Up one step (⌘↑)")
            }
            .buttonStyle(.bordered).disabled(!e.running)
            HStack(spacing: 4) {
                ForEach(Tuner.steps, id: \.self) { s in
                    let on = t.step == s
                    Button { t.step = s } label: {
                        Text(s >= 1000 ? "\(s / 1000)k" : "\(s)").font(.system(size: 11.5, weight: .semibold))
                            .frame(maxWidth: .infinity).padding(.vertical, 5)
                            .foregroundStyle(on ? Color.white : Theme.text2)
                            .background(RoundedRectangle(cornerRadius: 6).fill(on ? Theme.blue : Theme.inset))
                    }
                    .buttonStyle(.plain)
                }
            }
            .help("Tuning step in Hz (k = kHz)")
            if t.outsideModule {
                Label("Outside the 80–20 m module: unfiltered, expect weak signals and images", systemImage: "exclamationmark.triangle.fill")
                    .font(.system(size: 11)).foregroundStyle(Theme.amber).fixedSize(horizontal: false, vertical: true)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TunerBands: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    let cols = Array(repeating: GridItem(.flexible(), spacing: 5), count: 5)
    var body: some View {
        Panel(title: "Bands", icon: "square.grid.3x3", iconColor: Theme.cyan) {
            LazyVGrid(columns: cols, spacing: 5) {
                ForEach(Band.all) { b in
                    chip(b.name.replacingOccurrences(of: "m", with: ""), on: Band.of(e.dial) == b,
                         outside: !Tuner.moduleRange.contains(b.lowHz)) { t.band(b) }
                }
            }
            Text("Broadcast (AM)").font(.system(size: 11)).foregroundStyle(Theme.text3)
            LazyVGrid(columns: cols, spacing: 5) {
                ForEach(ListenBand.all) { b in
                    chip(b.name, on: (b.lowHz...b.highHz).contains(e.dial), outside: !Tuner.moduleRange.contains(b.lowHz)) { t.listen(b) }
                }
            }
            Text("Amber: outside your module's filters. Any 0.1–30 MHz frequency can be typed in.").font(.system(size: 10.5)).foregroundStyle(Theme.text3)
                .fixedSize(horizontal: false, vertical: true)
        }
        .fixedSize(horizontal: false, vertical: true)
        .disabled(!e.running)
    }
    func chip(_ text: String, on: Bool, outside: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(text).font(.system(size: 12, weight: .semibold)).frame(maxWidth: .infinity).padding(.vertical, 6)
                .foregroundStyle(on ? Color.white : (outside ? Theme.amber : Color.white.opacity(0.85)))
                .background(RoundedRectangle(cornerRadius: 6).fill(on ? Theme.blue : Theme.inset))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(on ? Theme.blue : (outside ? Theme.amber.opacity(0.5) : Theme.border),
                                                                  style: StrokeStyle(lineWidth: 1, dash: outside && !on ? [3, 2] : [])))
        }
        .buttonStyle(.plain)
    }
}

struct TunerModes: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Mode", icon: "waveform", iconColor: Theme.cyan) {
            HStack(spacing: 5) {
                ForEach(Tuner.modes, id: \.self) { m in
                    let on = t.currentMode == m
                    let no = t.refused.contains(m)
                    Button { t.setMode(m) } label: {
                        Text(m).font(.system(size: 12.5, weight: .semibold)).strikethrough(no).frame(maxWidth: .infinity).padding(.vertical, 7)
                            .foregroundStyle(on ? Color.white : (no ? Theme.text3 : Theme.text2))
                            .background(RoundedRectangle(cornerRadius: 7).fill(on ? Theme.blue : Theme.inset))
                            .overlay(RoundedRectangle(cornerRadius: 7).stroke(on ? Theme.blue : Theme.border))
                    }
                    .buttonStyle(.plain)
                    .help(no ? "The radio did not accept \(m) over USB; select it on the radio. Click to try again." : "Set \(m) on the radio")
                }
            }
            .disabled(!e.running)
            if !t.refused.isEmpty {
                Text("Not accepted over USB by this firmware: \(t.refused.sorted().joined(separator: ", ")). Select them on the radio's own menu.")
                    .font(.system(size: 10.5)).foregroundStyle(Theme.amber).fixedSize(horizontal: false, vertical: true)
            }
            Text(e.status?.modeUnconfirmed == true ? "Waiting for the radio to confirm the mode…" : "Set on the radio over USB and read back. Leaving the Tuner sets USB again.")
                .font(.system(size: 10.5)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TunerLive: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        VStack(spacing: 6) {
            HStack {
                Text("Live · 3.9 kHz above the dial").font(.system(size: 13.5, weight: .semibold))
                Spacer()
                Text("Click a signal to tune to it").font(.system(size: 11)).foregroundStyle(Theme.text3)
            }
            GeometryReader { g in
                VStack(spacing: 0) {
                    SpectrumCanvas(e: e).frame(height: max(90, g.size.height * 0.42))
                    FrequencyAxis(dial: e.dial).frame(height: 20).padding(.leading, Scope.gutter).padding(.trailing, Scope.trailing)
                    HStack(spacing: 0) {
                        TimeGutter(times: e.rowTimes).frame(width: Scope.gutter)
                        ZStack {
                            Rectangle().fill(Color(red: 0.02, green: 0.03, blue: 0.12))
                            if let img = e.waterfall { Image(decorative: img, scale: 1).resizable().interpolation(.medium) }
                        }
                        .clipShape(RoundedRectangle(cornerRadius: 4))
                        Color.clear.frame(width: Scope.trailing)
                    }
                }
                .contentShape(Rectangle())
                .onTapGesture { p in
                    let w = g.size.width - Scope.gutter - Scope.trailing
                    guard w > 0, p.x > Scope.gutter, p.x < g.size.width - Scope.trailing else { return }
                    t.clickTune(offsetHz: Double(p.x - Scope.gutter) / Double(w) * Engine.spanHz)
                }
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.border))
    }
}

struct TunerListen: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "", icon: nil) {
            HStack(spacing: 14) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Signal").font(.system(size: 12.5, weight: .semibold))
                        Spacer()
                        Text(t.snr.map { String(format: "%.0f dB over noise", $0) } ?? "—").font(.system(size: 11.5).monospacedDigit()).foregroundStyle(Theme.text2)
                    }
                    LevelMeter(dbfs: t.snr.map { $0 * 1.5 - 60 }).frame(height: 9)
                    Text("Relative to the noise, not calibrated S-units").font(.system(size: 10)).foregroundStyle(Theme.text3)
                }
                .frame(minWidth: 200)
                Toggle(isOn: $e.monitorOn) { Label("Speaker", systemImage: "speaker.wave.2.fill") }.toggleStyle(.checkbox)
                Slider(value: $e.monitorVolume, in: 0...1).controlSize(.mini).frame(width: 90).disabled(!e.monitorOn)
                Picker("", selection: Binding(get: { e.agcMode }, set: { e.setAGC($0) })) {
                    Text("Radio").tag(-1); Text("AGC off").tag(0); Text("On").tag(1); Text("DIGI").tag(2)
                }
                .pickerStyle(.segmented).labelsHidden().controlSize(.small).frame(width: 220)
                .help("Receive AGC. Off gives the sweep and the squelch the truest comparison between frequencies.")
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TunerScanner: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Scanner", icon: "scope", iconColor: Theme.cyan) {
            Picker("", selection: $t.kind) {
                Text("Range").tag(Tuner.Kind.range); Text("Memories").tag(Tuner.Kind.memories); Text("Band peaks").tag(Tuner.Kind.band)
            }
            .pickerStyle(.segmented).labelsHidden().disabled(t.scanning)
            if t.kind == .range {
                HStack(spacing: 8) {
                    field("From (MHz)", $t.fromMHz)
                    field("To (MHz)", $t.toMHz)
                }
                .disabled(t.scanning)
                LabeledSlider(label: "Step", value: $t.stepKHz, range: 0.5...25, step: 0.5) { String(format: "%.1f kHz", $0) }.disabled(t.scanning)
            } else if t.kind == .band {
                Text(t.sweep.isEmpty ? "Sweep the band first; the scanner then visits its peaks." : "\(t.peaks.count) peaks from the last sweep.")
                    .font(.system(size: 11)).foregroundStyle(Theme.text2)
            } else {
                Text("\(t.memories.count) memories, each in its own mode.").font(.system(size: 11)).foregroundStyle(Theme.text2)
            }
            LabeledSlider(label: "Squelch", value: $t.squelch, range: 3...40, step: 1) { String(format: "%.0f dB", $0) }
                .help("Stop when a signal is this far above the noise")
            LabeledSlider(label: "Listen", value: $t.dwell, range: 2...30, step: 1) { String(format: "%.0f s", $0) }
                .help("How long to stay on a signal before moving on")
            Text(t.scanStatus.isEmpty ? (t.scanning ? "Starting…" : "Idle") : t.scanStatus)
                .font(.system(size: 11.5).monospacedDigit()).foregroundStyle(t.stoppedOn != nil ? Theme.green : Theme.text2).lineLimit(1)
            HStack(spacing: 6) {
                if t.scanning {
                    Button(t.paused ? "Resume" : "Pause") { t.paused.toggle() }.buttonStyle(.borderedProminent).tint(Theme.blue)
                    Button("Skip") { t.skip() }
                    Button("Lock out") { t.lockOut() }.disabled(t.stoppedOn == nil)
                    Button("Stop") { t.stopAll() }
                } else {
                    Button("Start scan") { t.startScan() }.buttonStyle(.borderedProminent).tint(Theme.blue).disabled(!e.running || t.sweeping)
                    if !t.lockouts.isEmpty { Button("Clear \(t.lockouts.count) lockouts") { t.lockouts = [] } }
                }
            }
            .controlSize(.small)
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    func field(_ label: String, _ text: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(.system(size: 10.5)).foregroundStyle(Theme.text3)
            TextField("", text: text).textFieldStyle(.roundedBorder).font(Theme.mono)
        }
    }
}

struct TunerHits: View {
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Heard while scanning", icon: "list.bullet", iconColor: Theme.cyan,
              accessory: t.hits.isEmpty ? nil : AnyView(Button("Clear") { t.hits = [] }.buttonStyle(.link).font(.system(size: 11)))) {
            if t.hits.isEmpty {
                Text("Signals the scanner stops on are listed here.").font(.system(size: 11)).foregroundStyle(Theme.text3)
            } else {
                ForEach(t.hits.prefix(8)) { h in
                    Button { t.tune(h.hz) } label: {
                        HStack {
                            Text(h.time.formatted(date: .omitted, time: .shortened)).foregroundStyle(Theme.text2)
                            Text(Tuner.mhz(h.hz))
                            Spacer()
                            Text(h.mode).foregroundStyle(Theme.text2)
                            Text(String(format: "+%.0f dB", h.snr)).frame(width: 52, alignment: .trailing)
                        }
                        .font(.system(size: 11.5).monospacedDigit())
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TunerMemories: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Memories", icon: "bookmark", iconColor: Theme.cyan,
              accessory: AnyView(Button("Save current") { t.naming = true }.controlSize(.small).disabled(!e.running)
                .popover(isPresented: $t.naming) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Save \(Tuner.mhz(e.dial)) MHz \(t.currentMode)").font(.headline)
                        TextField("Name (optional)", text: $t.memoryName).frame(width: 200).onSubmit { t.saveCurrent() }
                        HStack { Spacer(); Button("Cancel") { t.naming = false }; Button("Save") { t.saveCurrent() }.keyboardShortcut(.defaultAction) }
                    }
                    .padding(14)
                })) {
            ForEach(t.memories) { m in
                HStack(spacing: 6) {
                    Button { t.recall(m) } label: {
                        HStack {
                            Text(m.name).lineLimit(1)
                            Spacer()
                            Text(Tuner.mhz(m.hz)).font(.system(size: 11.5).monospacedDigit()).foregroundStyle(Theme.text2)
                            Text(m.mode).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Theme.text3).frame(width: 30, alignment: .trailing)
                        }
                        .font(.system(size: 12))
                        .padding(.horizontal, 8).padding(.vertical, 5)
                        .background(RoundedRectangle(cornerRadius: 6).fill(e.dial == m.hz ? Theme.blue.opacity(0.3) : Theme.inset))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!e.running)
                    Button { t.memories.removeAll { $0.id == m.id } } label: { Image(systemName: "xmark").font(.system(size: 9)) }
                        .buttonStyle(.plain).foregroundStyle(Theme.text3).help("Delete this memory")
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TunerTalk: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var body: some View {
        Panel(title: "Talk", icon: "mic.fill", iconColor: t.onAir ? Theme.red : Theme.cyan) {
            if !t.voiceArmed {
                Text("Push-to-talk from the Mac's microphone, on SSB inside your licence's phone segments. Needs Enable TX (Operate tab).")
                    .font(.system(size: 11)).foregroundStyle(Theme.text2).fixedSize(horizontal: false, vertical: true)
                Button { t.armVoice() } label: { Label("Arm voice", systemImage: "mic.badge.plus").frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered).disabled(!e.running)
            } else {
                status
                pttButton
                Toggle("Latch: click to start, click to stop", isOn: $t.latch).toggleStyle(.checkbox).font(.system(size: 11))
                    .disabled(t.talking)
                HStack(spacing: 8) {
                    Text("Mic").font(.system(size: 11)).foregroundStyle(Theme.text2)
                    LevelMeter(dbfs: t.micLevel > 0 ? Double(20 * log10(t.micLevel)) : nil).frame(height: 8)
                }
                LabeledSlider(label: "Gain", value: $t.micGain, range: 0.25...4, step: 0.05) { String(format: "%+.0f dB", 20 * log10($0)) }
                Text("Hold the ` key (under Esc) to talk from the keyboard. Speak at a normal level: the meter should reach the yellow on peaks.")
                    .font(.system(size: 10.5)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
                Button("Disarm voice") { t.disarmVoice() }.buttonStyle(.link).font(.system(size: 11))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    @ViewBuilder var status: some View {
        if e.lockedOut {
            HStack {
                Label("Locked out after a safety trip", systemImage: "lock.fill").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(Theme.red)
                Spacer()
                Button("Re-arm") { e.rearm() }.buttonStyle(.borderedProminent).tint(Theme.red).controlSize(.small)
            }
        } else if t.onAir {
            TimelineView(.periodic(from: .now, by: 0.5)) { _ in
                let s = Int(Date().timeIntervalSince(t.talkSince ?? Date()))
                Label("ON AIR \(s / 60):\(String(format: "%02d", s % 60)) · limit \(e.maxTx) s", systemImage: "dot.radiowaves.left.and.right")
                    .font(.system(size: 12, weight: .bold).monospacedDigit()).foregroundStyle(Theme.red)
            }
        } else if t.talking {
            Label("Keying… (checking dial and mode)", systemImage: "hourglass").font(.system(size: 11.5)).foregroundStyle(Theme.amber)
        } else if let why = t.voiceBlock {
            Label("Not here: \(why)", systemImage: "exclamationmark.triangle.fill")
                .font(.system(size: 11)).foregroundStyle(Theme.amber).fixedSize(horizontal: false, vertical: true)
        } else if e.policy == "any_frequency" {
            Label("Any frequency (\(t.currentMode)): no band checks. You are the control operator for every emission.", systemImage: "exclamationmark.triangle.fill")
                .font(.system(size: 11)).foregroundStyle(Theme.red).fixedSize(horizontal: false, vertical: true)
        } else {
            Label("Inside your phone privileges (\(t.currentMode))", systemImage: "checkmark.circle.fill")
                .font(.system(size: 11)).foregroundStyle(Theme.green)
        }
    }
    var pttButton: some View {
        let blocked = t.voiceBlock != nil && !t.talking
        return Text(t.talking ? (t.latch ? "TALKING · click to stop" : "TALKING") : (t.latch ? "Click to talk" : "Hold to talk"))
            .font(.system(size: 15, weight: .bold))
            .frame(maxWidth: .infinity, minHeight: 54)
            .foregroundStyle(blocked ? Theme.text3 : Color.white)
            .background(RoundedRectangle(cornerRadius: 10).fill(t.talking ? Theme.red : (blocked ? Theme.inset : Theme.blue)))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(t.talking ? Color.white.opacity(0.6) : Theme.border))
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0)
                .onChanged { _ in if !t.latch && !t.talking && !blocked { t.talk(true) } }
                .onEnded { _ in
                    if t.latch { if t.talking { t.talk(false) } else if !blocked { t.talk(true) } }
                    else { t.talk(false) }
                })
            .accessibilityElement()
            .accessibilityLabel(t.talking ? "Stop talking" : "Push to talk")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { if t.talking { t.talk(false) } else if !blocked { t.talk(true) } }
            .help(blocked ? (t.voiceBlock ?? "") : "Transmit your voice while held, or hold the ` key (with Latch: click or press to start and stop)")
    }
}

// MARK: - Wide view (Kiwi-style)
//
// The Tuner's main picture, laid out like a KiwiSDR page: a frequency scale with the band plan and labels on top, a
// spectrum line, and a waterfall you click to tune, drag to pan, scroll to tune and ⌘-scroll (or +/−) to zoom.
// With a KiwiSDR source it is the Kiwi's own live wideband waterfall (zoom 0-14, as on its web page). The (tr)uSDX
// only hands over ~3.9 kHz of audio, so with the radio the same view shows the band sweep instead.

struct WfMsg: Decodable { let start: Double; let span: Double; let bins: String }

@Observable
final class WideScope {
    static let width = 1024
    static let height = 320
    /// Kiwi zoom: span = bandwidth / 2^zoom (0 = the whole 0-30 MHz, 14 ≈ 1.8 kHz).
    var zoom = 6
    var centerHz = 14_175_000.0
    var bandwidth = 30_000_000.0
    var spanHz: Double { bandwidth / pow(2, Double(zoom)) }
    var startHz: Double { centerHz - spanHz / 2 }
    /// What the image holds (it may lag a zoom or pan until the next rows arrive).
    var imageStart = 0.0
    var imageSpan = 0.0
    var image: CGImage?
    /// The latest line, 0...1 over the display range, for the spectrum trace.
    var trace: [Double] = []
    var lastRow: Date?
    // Pointer state for the view (kept here: the app's views hold no @State).
    @ObservationIgnored var hovering = false
    @ObservationIgnored var dragFrom: Double?
    @ObservationIgnored var scrollMonitor: Any?
    @ObservationIgnored var scrollAccum: CGFloat = 0
    @ObservationIgnored private var pixels = [UInt32](repeating: 0xFF14_0804, count: WideScope.width * WideScope.height)
    @ObservationIgnored private var floor: Double?

    /// One row from the Kiwi: levels are dBm + 255.
    func add(start: Double, span: Double, bins: [UInt8], palette: [(UInt8, UInt8, UInt8)]) {
        guard bins.count >= 16, span > 0 else { return }
        if abs(start - imageStart) > span / 2048 || abs(span - imageSpan) > span / 4096 {
            imageStart = start; imageSpan = span
            for i in 0..<pixels.count { pixels[i] = 0xFF14_0804 }
        }
        // Noise floor from the quieter part of the row, smoothed; 50 dB of range above it.
        let sorted = bins.sorted()
        let p = Double(sorted[sorted.count / 5])
        floor = floor.map { $0 * 0.85 + p * 0.15 } ?? p
        let lo = (floor ?? p) - 6, range = 56.0
        let w = WideScope.width
        // Scroll down one line, newest on top.
        pixels.withUnsafeMutableBufferPointer { buf in
            let base = buf.baseAddress!
            memmove(base + w, base, (WideScope.height - 1) * w * 4)
        }
        var t = [Double](repeating: 0, count: w)
        for x in 0..<w {
            let b = Double(bins[min(bins.count - 1, x * bins.count / w)])
            let v = max(0, min(1, (b - lo) / range))
            t[x] = v
            let c = palette[Int(v * 255)]
            pixels[x] = 0xFF00_0000 | UInt32(c.2) << 16 | UInt32(c.1) << 8 | UInt32(c.0)
        }
        trace = t
        lastRow = Date()
        image = pixels.withUnsafeMutableBytes { raw -> CGImage? in
            guard let ctx = CGContext(data: raw.baseAddress, width: w, height: WideScope.height, bitsPerComponent: 8, bytesPerRow: w * 4,
                                      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
            return ctx.makeImage()
        }
    }
    func clear() {
        image = nil; trace = []; lastRow = nil; floor = nil; imageSpan = 0
        for i in 0..<pixels.count { pixels[i] = 0xFF14_0804 }
    }
    /// The zoom that shows an amateur band whole (or about 120 kHz elsewhere).
    func fit(_ hz: UInt64) {
        if let b = Band.of(hz) {
            let width = Double(b.highHz - b.lowHz) * 1.08
            zoom = max(0, min(14, Int(Foundation.floor(log2(bandwidth / width)))))
            centerHz = Double(b.lowHz + b.highHz) / 2
        } else {
            zoom = 8; centerHz = Double(hz)
        }
    }
}

extension Tuner {
    /// The wide view shows the Kiwi's live waterfall (KiwiSDR source) or the sweep (the radio).
    var wideLive: Bool { e?.useKiwi == true }
    func wideRequest() {
        guard let e = e, e.running, e.useKiwi, active, e.tab == .tuner else { return }
        e.send("WF \(wide.zoom) \(Int(wide.centerHz.rounded()))")
    }
    func wideOff() {
        guard let e = e, e.running, e.useKiwi else { return }
        e.send("WF off")
        wide.clear()
    }
    func wideFit() { if let e = e { wide.fit(e.dial); wideRequest() } }
    func wideZoom(_ d: Int, around hz: Double? = nil) {
        let z = max(0, min(14, wide.zoom + d))
        guard z != wide.zoom else { return }
        // Keep the dial (or the point under the pointer) in view while zooming.
        let anchor = hz ?? Double(e?.dial ?? UInt64(wide.centerHz))
        let frac = (anchor - wide.startHz) / wide.spanHz
        wide.zoom = z
        wide.centerHz = frac.isFinite && (0...1).contains(frac) ? anchor - (frac - 0.5) * wide.spanHz : anchor
        clampWide()
        wideRequest()
    }
    func widePan(byHz d: Double) { wide.centerHz += d; clampWide(); wideRequest() }
    private func clampWide() {
        let half = wide.spanHz / 2
        wide.centerHz = max(half, min(wide.bandwidth - half, wide.centerHz))
    }
    /// After any tune: if the dial left the view, bring it back to the middle (as a Kiwi does).
    func wideFollow(_ hz: UInt64) {
        guard wideLive else { return }
        let x = (Double(hz) - wide.startHz) / wide.spanHz
        if !(0.04...0.96).contains(x) { wide.centerHz = Double(hz); clampWide(); wideRequest() }
    }
    /// Click in the wide view: put the signal there in the middle of the passband for the current mode.
    func tuneToSignal(_ hz: Double) {
        let dial: Double
        switch currentMode {
        case "LSB": dial = hz + 1_000
        case "USB": dial = hz - 1_000
        case "AM", "FM": dial = (hz / 1_000).rounded() * 1_000
        default: dial = hz          // CW: the radio's dial is the signal
        }
        tune(UInt64(max(100_000, (dial / 10).rounded() * 10)))
    }
    /// RF range the current mode hears, for the passband box.
    var passband: ClosedRange<Double> {
        let d = Double(e?.dial ?? 0)
        switch currentMode {
        case "LSB": return (d - 2_900)...(d - 100)
        case "CW": return (d - 250)...(d + 250)
        case "AM", "FM": return (d - 3_800)...(d + 3_800)
        default: return (d + 100)...(d + 2_900)
        }
    }
}

/// Labels for the scale: the digital-mode watering holes, your memories and the broadcast bands.
struct WideLabel: Hashable { let hz: Double; let text: String; let kind: Int }   // 0 digital, 1 memory, 2 broadcast

struct TunerWide: View {
    @Bindable var e: Engine
    @Bindable var t: Tuner
    var w: WideScope { t.wide }

    /// The view's range: the Kiwi request, or the sweep's extent.
    var range: (start: Double, span: Double) {
        if t.wideLive { return (w.startHz, w.spanHz) }
        if !t.sweep.isEmpty { return (Double(t.sweepLo), Double(t.sweep.count) * Double(t.sweepColHz)) }
        if let b = Band.of(e.dial) { return (Double(b.lowHz), Double(b.highHz - b.lowHz)) }
        return (Double(e.dial) - 50_000, 100_000)
    }

    var body: some View {
        VStack(spacing: 6) {
            header
            GeometryReader { g in
                let (start, span) = range
                let x: (Double) -> CGFloat = { hz in CGFloat((hz - start) / span) * g.size.width }
                VStack(spacing: 0) {
                    WideScale(start: start, span: span, dial: Double(e.dial), passband: t.passband, labels: labels(start, span))
                        .frame(height: 46)
                    ZStack(alignment: .topLeading) {
                        Rectangle().fill(Color(red: 0.03, green: 0.04, blue: 0.10))
                        if t.wideLive {
                            if let img = w.image, w.imageSpan > 0 {
                                let ix = x(w.imageStart), iw = CGFloat(w.imageSpan / span) * g.size.width
                                VStack(spacing: 0) {
                                    WideTrace(values: w.trace).frame(height: 70)
                                    Image(decorative: img, scale: 1).resizable().interpolation(.medium)
                                }
                                .frame(width: iw).offset(x: ix)
                            }
                        } else {
                            WideSweep(values: t.sweep)
                        }
                        // Passband box and dial line, as on a Kiwi.
                        let pb = t.passband
                        Rectangle().fill(Color.white.opacity(0.10))
                            .overlay(Rectangle().stroke(Color.yellow.opacity(0.65), lineWidth: 1))
                            .frame(width: max(2, x(pb.upperBound) - x(pb.lowerBound))).offset(x: x(pb.lowerBound))
                        Rectangle().fill(Color.yellow).frame(width: 1.5).offset(x: x(Double(e.dial)))
                        message
                    }
                    .clipped()
                }
                .contentShape(Rectangle())
                .onHover { w.hovering = $0 }
                .gesture(DragGesture(minimumDistance: 0)
                    .onChanged { v in
                        guard t.wideLive, abs(v.translation.width) > 3 else { return }
                        if w.dragFrom == nil { w.dragFrom = w.centerHz }
                        w.centerHz = (w.dragFrom ?? w.centerHz) - Double(v.translation.width / max(1, g.size.width)) * span
                    }
                    .onEnded { v in
                        if w.dragFrom != nil { w.dragFrom = nil; t.widePan(byHz: 0); return }
                        guard e.running, g.size.width > 0 else { return }
                        t.tuneToSignal(start + Double(v.location.x / g.size.width) * span)
                    })
            }
            .clipShape(RoundedRectangle(cornerRadius: 6))
            footer
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.border))
        .onAppear(perform: installScroll)
        .onDisappear(perform: removeScroll)
    }

    var header: some View {
        HStack(spacing: 8) {
            Image(systemName: t.wideLive ? "waveform.path.ecg.rectangle" : "chart.bar.xaxis").foregroundStyle(Theme.cyan)
            Text(t.wideLive ? "KiwiSDR waterfall\(e.kiwi.map { " · \($0.name)" } ?? "")" : "Band panorama")
                .font(.system(size: 13.5, weight: .semibold)).lineLimit(1)
            Spacer(minLength: 6)
            if t.wideLive {
                Text(spanText(range.span)).font(.system(size: 11.5).monospacedDigit()).foregroundStyle(Theme.text2)
                Button { t.wideZoom(-1) } label: { Image(systemName: "minus.magnifyingglass") }.help("Zoom out (⌘-scroll)").disabled(w.zoom == 0)
                Button { t.wideZoom(1) } label: { Image(systemName: "plus.magnifyingglass") }.help("Zoom in (⌘-scroll)").disabled(w.zoom == 14)
                Button("Band") { t.wideFit() }.help("Show the whole band the dial is in")
                Button("Dial") { w.centerHz = Double(e.dial); t.widePan(byHz: 0) }.help("Centre on the dial")
            } else if t.sweeping {
                ProgressView(value: t.sweepProgress).frame(width: 90).controlSize(.small)
                Button("Stop") { t.stopAll() }
            } else {
                if let d = t.lastSweep { Text("swept \(d.formatted(date: .omitted, time: .shortened))").font(.system(size: 11)).foregroundStyle(Theme.text3) }
                Button("Sweep band") { t.startSweep() }.disabled(!e.running || t.scanning)
            }
        }
        .controlSize(.small)
        .disabled(!e.running)
    }

    @ViewBuilder var message: some View {
        let text: String? = {
            if !e.running { return "Start the engine to see the band." }
            if t.wideLive {
                if let err = e.status?.wfError { return "The KiwiSDR's waterfall isn't available: \(err)" }
                if w.image == nil { return "Waiting for the KiwiSDR's waterfall…" }
                return nil
            }
            return t.sweep.isEmpty ? "The radio sends 3.9 kHz of audio at a time: Sweep band builds the whole band (about a minute for 20 m). A KiwiSDR source shows the band live." : nil
        }()
        if let text {
            Text(text).font(.system(size: 12)).foregroundStyle(Theme.text2).multilineTextAlignment(.center)
                .padding(10).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    var footer: some View {
        HStack(spacing: 10) {
            Text("Click to tune · drag to pan · scroll to step \(t.step >= 1000 ? "\(t.step / 1000) kHz" : "\(t.step) Hz") · ⌘-scroll to zoom")
            Spacer()
            if !t.wideLive {
                ForEach(Array(t.peaks.prefix(5)).sorted { $0.hz < $1.hz }, id: \.self) { p in
                    Button(Tuner.mhz(p.hz)) { t.tune(p.hz > 1_000 ? p.hz - 1_000 : p.hz) }.buttonStyle(.link).font(.system(size: 11).monospacedDigit())
                }
            }
        }
        .font(.system(size: 10.5)).foregroundStyle(Theme.text3)
    }

    func spanText(_ hz: Double) -> String { hz >= 1e6 ? String(format: "%.1f MHz wide", hz / 1e6) : String(format: "%.0f kHz wide", hz / 1e3) }

    func labels(_ start: Double, _ span: Double) -> [WideLabel] {
        var out: [WideLabel] = []
        let end = start + span
        for (mode, dials) in Modes.dials { for (_, hz) in dials where Double(hz) >= start && Double(hz) <= end { out.append(WideLabel(hz: Double(hz) + 1_500, text: mode, kind: 0)) } }
        for m in t.memories where Double(m.hz) >= start && Double(m.hz) <= end { out.append(WideLabel(hz: Double(m.hz), text: m.name, kind: 1)) }
        for b in ListenBand.all where Double(b.highHz) >= start && Double(b.lowHz) <= end { out.append(WideLabel(hz: max(start, Double(b.lowHz)) + 2_000, text: b.name, kind: 2)) }
        return out.sorted { $0.hz < $1.hz }
    }

    // Scroll wheel over the view: tune by the step; with ⌘ (or ⌥), zoom around the pointer's frequency.
    func installScroll() {
        guard w.scrollMonitor == nil else { return }
        let (w, t, e) = (self.w, self.t, self.e)
        w.scrollMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { ev in
            guard w.hovering, e.running else { return ev }
            let dy = ev.hasPreciseScrollingDeltas ? ev.scrollingDeltaY / 8 : ev.scrollingDeltaY
            w.scrollAccum += dy
            guard abs(w.scrollAccum) >= 1 else { return nil }
            let n = Int(w.scrollAccum); w.scrollAccum -= CGFloat(n)
            if !ev.modifierFlags.intersection([.command, .option]).isEmpty {
                if t.wideLive { t.wideZoom(n > 0 ? 1 : -1) }
            } else {
                t.nudge(n)
            }
            return nil
        }
    }
    func removeScroll() { if let m = w.scrollMonitor { NSEvent.removeMonitor(m) }; w.scrollMonitor = nil; w.hovering = false }
}

/// Frequency scale with the band plan strip, labels, and the passband marker, drawn like a KiwiSDR's.
struct WideScale: View {
    let start: Double, span: Double, dial: Double
    let passband: ClosedRange<Double>
    let labels: [WideLabel]
    var body: some View {
        Canvas { ctx, size in
            let x: (Double) -> CGFloat = { CGFloat(($0 - start) / span) * size.width }
            ctx.fill(Path(CGRect(origin: .zero, size: size)), with: .color(Color(red: 0.06, green: 0.07, blue: 0.12)))
            // Band plan: amateur bands (blue) and broadcast bands (grey) as a strip along the bottom.
            for b in Band.all where Double(b.highHz) > start && Double(b.lowHz) < start + span {
                let r = CGRect(x: x(Double(b.lowHz)), y: size.height - 7, width: max(2, x(Double(b.highHz)) - x(Double(b.lowHz))), height: 5)
                ctx.fill(Path(r), with: .color(Theme.blue.opacity(0.85)))
                ctx.draw(Text(b.name).font(.system(size: 9, weight: .bold)).foregroundStyle(Theme.blue), at: CGPoint(x: max(r.minX + 14, 14), y: size.height - 13))
            }
            for b in ListenBand.all where Double(b.highHz) > start && Double(b.lowHz) < start + span {
                let r = CGRect(x: x(Double(b.lowHz)), y: size.height - 7, width: max(2, x(Double(b.highHz)) - x(Double(b.lowHz))), height: 5)
                ctx.fill(Path(r), with: .color(Color.gray.opacity(0.6)))
            }
            // Ticks: a round step giving ~8-12 labels.
            let raw = span / 10
            let mag = pow(10, Foundation.floor(log10(raw)))
            let step = [1.0, 2, 2.5, 5, 10].map { $0 * mag }.first { $0 >= raw } ?? raw
            var f = (start / step).rounded(.up) * step
            while f <= start + span {
                let px = x(f)
                ctx.stroke(Path { p in p.move(to: CGPoint(x: px, y: size.height - 9)); p.addLine(to: CGPoint(x: px, y: size.height - 2)) }, with: .color(Theme.text3), lineWidth: 1)
                let label = step >= 1e6 ? String(format: "%.0f", f / 1e6) : (step >= 1e3 ? String(format: "%.0f", f / 1e3) : String(format: "%.1f", f / 1e3))
                ctx.draw(Text(label).font(.system(size: 9.5).monospacedDigit()).foregroundStyle(Theme.text2), at: CGPoint(x: px, y: size.height - 21))
                f += step
            }
            // Labels (Kiwi's DX labels): skipped where they would overlap.
            var lastX = -100.0
            for l in labels {
                let px = Double(x(l.hz)); guard px - lastX > 46 else { continue }
                lastX = px
                let color: Color = l.kind == 0 ? Theme.green : (l.kind == 1 ? Theme.amber : Color.gray)
                let text = Text(l.text).font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Color.black)
                let resolved = ctx.resolve(text)
                let sz = resolved.measure(in: CGSize(width: 140, height: 14))
                let r = CGRect(x: px - sz.width / 2 - 3, y: 2, width: sz.width + 6, height: 13)
                ctx.fill(Path(roundedRect: r, cornerRadius: 3), with: .color(color.opacity(0.9)))
                ctx.draw(resolved, at: CGPoint(x: px, y: 8.5))
                ctx.stroke(Path { p in p.move(to: CGPoint(x: px, y: 15)); p.addLine(to: CGPoint(x: px, y: 19)) }, with: .color(color), lineWidth: 1)
            }
            // Passband marker under the scale.
            let a = x(passband.lowerBound), b = x(passband.upperBound)
            ctx.fill(Path(CGRect(x: a, y: size.height - 3, width: max(2, b - a), height: 3)), with: .color(Color.yellow))
            let d = x(dial)
            ctx.fill(Path { p in p.move(to: CGPoint(x: d - 5, y: size.height - 11)); p.addLine(to: CGPoint(x: d + 5, y: size.height - 11)); p.addLine(to: CGPoint(x: d, y: size.height - 3)) }, with: .color(Color.yellow))
        }
    }
}

/// The latest waterfall line as a filled spectrum trace.
struct WideTrace: View {
    let values: [Double]
    var body: some View {
        Canvas { ctx, size in
            guard values.count > 1 else { return }
            var p = Path(); p.move(to: CGPoint(x: 0, y: size.height))
            for (i, v) in values.enumerated() { p.addLine(to: CGPoint(x: CGFloat(i) / CGFloat(values.count - 1) * size.width, y: size.height * (1 - CGFloat(v)))) }
            p.addLine(to: CGPoint(x: size.width, y: size.height)); p.closeSubpath()
            ctx.fill(p, with: .linearGradient(Gradient(colors: [Theme.cyan.opacity(0.55), Theme.blue.opacity(0.08)]), startPoint: .zero, endPoint: CGPoint(x: 0, y: size.height)))
            var line = Path()
            for (i, v) in values.enumerated() {
                let pt = CGPoint(x: CGFloat(i) / CGFloat(values.count - 1) * size.width, y: size.height * (1 - CGFloat(v)))
                if i == 0 { line.move(to: pt) } else { line.addLine(to: pt) }
            }
            ctx.stroke(line, with: .color(Theme.cyan), lineWidth: 1)
        }
        .background(Color(red: 0.03, green: 0.04, blue: 0.10))
    }
}

/// The band sweep (the radio's stitched-together panorama) as bars.
struct WideSweep: View {
    let values: [Double]
    var body: some View {
        Canvas { ctx, size in
            guard !values.isEmpty else { return }
            let finite = values.filter { $0.isFinite }.sorted()
            guard !finite.isEmpty else { return }
            let lo = finite[finite.count / 2] - 4, hi = max(lo + 30, finite.last ?? lo + 30)
            let w = size.width / CGFloat(values.count)
            for (i, v) in values.enumerated() where v.isFinite {
                let frac = max(0, min(1, (v - lo) / (hi - lo)))
                let h = max(1, size.height * CGFloat(frac))
                let color = frac > 0.7 ? Theme.cyan : (frac > 0.4 ? Theme.blue : Theme.blue.opacity(0.45))
                ctx.fill(Path(CGRect(x: CGFloat(i) * w, y: size.height - h, width: max(1, w - 0.5), height: h)), with: .color(color))
            }
        }
    }
}
