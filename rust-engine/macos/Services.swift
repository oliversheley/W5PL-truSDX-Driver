import Foundation
import AppKit
import AVFoundation
import CoreAudio
import AudioToolbox
import IOKit.ps
import Security
import UserNotifications

// Network and system services for the app. All use Apple frameworks only; every network call is optional,
// read-only unless the operator asks (QRZ/LoTW uploads), and rate-limited.

// MARK: - Keychain (QRZ logbook API key)

enum Keychain {
    static let service = "io.github.oliversheley.bierwave"
    /// Items saved before the rename to BierWave live under the old service name; they are copied across on first read.
    static let oldServices = ["io.github.oliversheley.beerwave", "io.github.oliversheley.airwave"]
    static func get(_ account: String) -> String? {
        if let v = read(service, account) { return v }
        for old in oldServices { if let v = read(old, account) { set(account, v); return v } }
        return nil
    }
    private static func read(_ service: String, _ account: String) -> String? {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
                                kSecAttrAccount as String: account, kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitOne]
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return String(data: d, encoding: .utf8)
    }
    @discardableResult static func set(_ account: String, _ value: String) -> Bool {
        let base: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
        SecItemDelete(base as CFDictionary)
        if value.isEmpty { return true }
        var add = base; add[kSecValueData as String] = Data(value.utf8)
        return SecItemAdd(add as CFDictionary, nil) == errSecSuccess
    }
}

// MARK: - PSK Reporter ("who hears me")

struct Spot: Identifiable, Hashable {
    var id: String { receiver + String(time) }
    let receiver: String
    let locator: String
    let frequency: UInt64
    let mode: String
    let snr: Int?
    let time: Int
}

enum PSKReporter {
    /// Reception reports of `call` from the last `seconds`. PSK Reporter asks clients to query at most every 5 minutes.
    static func fetch(call: String, seconds: Int = 3600) async throws -> [Spot] {
        var c = URLComponents(string: "https://retrieve.pskreporter.info/query")!
        c.queryItems = [URLQueryItem(name: "senderCallsign", value: call), URLQueryItem(name: "flowStartSeconds", value: String(-seconds)),
                        URLQueryItem(name: "rronly", value: "1"), URLQueryItem(name: "noactive", value: "1"),
                        URLQueryItem(name: "appcontact", value: "BierWave-macOS")]
        var req = URLRequest(url: c.url!); req.timeoutInterval = 20
        let (data, resp) = try await URLSession.shared.data(for: req)
        guard (resp as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        return parse(data)
    }
    static func parse(_ data: Data) -> [Spot] {
        final class P: NSObject, XMLParserDelegate {
            var spots: [Spot] = []
            func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?, qualifiedName: String?, attributes a: [String: String] = [:]) {
                guard name == "receptionReport", let rx = a["receiverCallsign"], let loc = a["receiverLocator"] else { return }
                spots.append(Spot(receiver: rx, locator: loc, frequency: UInt64(a["frequency"] ?? "") ?? 0, mode: a["mode"] ?? "",
                                  snr: Int(a["sNR"] ?? ""), time: Int(a["flowStartSeconds"] ?? "") ?? 0))
            }
        }
        let p = P(); let x = XMLParser(data: data); x.delegate = p; x.parse()
        return p.spots
    }
}

// MARK: - Solar and band conditions (hamqsl.com, N0NBH)

struct Solar: Equatable {
    var flux = "", sunspots = "", aIndex = "", kIndex = "", xray = "", geomag = "", updated = ""
    var bands: [String: (day: String, night: String)] = [:]
    static func == (a: Solar, b: Solar) -> Bool { a.updated == b.updated && a.flux == b.flux }
}

enum SolarService {
    static func fetch() async throws -> Solar {
        var req = URLRequest(url: URL(string: "https://www.hamqsl.com/solarxml.php")!); req.timeoutInterval = 20
        let (data, _) = try await URLSession.shared.data(for: req)
        final class P: NSObject, XMLParserDelegate {
            var s = Solar(); var text = ""; var band: (String, String)?
            func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?, qualifiedName: String?, attributes a: [String: String] = [:]) {
                text = ""
                if name == "band", let n = a["name"], let t = a["time"] { band = (n, t) } else { band = nil }
            }
            func parser(_ parser: XMLParser, foundCharacters string: String) { text += string }
            func parser(_ parser: XMLParser, didEndElement name: String, namespaceURI: String?, qualifiedName: String?) {
                let v = text.trimmingCharacters(in: .whitespacesAndNewlines)
                switch name {
                case "solarflux": s.flux = v
                case "sunspots": s.sunspots = v
                case "aindex": s.aIndex = v
                case "kindex": s.kIndex = v
                case "xray": s.xray = v
                case "geomagfield": s.geomag = v
                case "updated": s.updated = v
                case "band":
                    if let b = band {
                        var e = s.bands[b.0] ?? (day: "", night: "")
                        if b.1 == "day" { e.day = v } else { e.night = v }
                        s.bands[b.0] = e
                    }
                default: break
                }
            }
        }
        let p = P(); let x = XMLParser(data: data); x.delegate = p; x.parse()
        return p.s
    }
}

// MARK: - Callsign lookup (callook.info: US licences, no account needed)

struct CallInfo: Equatable { var name: String; var location: String; var grid: String; var licence: String }

enum Lookup {
    static func callook(_ call: String) async -> CallInfo? {
        // For portable calls (W5XYZ/P, VE3/W5XYZ) use the longest part, which is the licensed call.
        let parts: [String] = call.components(separatedBy: "/")
        let base: String = parts.max(by: { (a: String, b: String) -> Bool in a.count < b.count }) ?? call
        guard let url = URL(string: "https://callook.info/\(base.uppercased())/json") else { return nil }
        var req = URLRequest(url: url)
        req.timeoutInterval = 10
        guard let (data, _) = try? await URLSession.shared.data(for: req) else { return nil }
        guard let object = try? JSONSerialization.jsonObject(with: data), let j = object as? [String: Any] else { return nil }
        guard let status = j["status"] as? String, status == "VALID" else { return nil }
        let addr: [String: Any] = j["address"] as? [String: Any] ?? [:]
        let loc: [String: Any] = j["location"] as? [String: Any] ?? [:]
        let cur: [String: Any] = j["current"] as? [String: Any] ?? [:]
        let name: String = (j["name"] as? String) ?? ""
        let line2: String = (addr["line2"] as? String) ?? ""
        let grid: String = (loc["gridsquare"] as? String) ?? ""
        let licence: String = (cur["operClass"] as? String) ?? ""
        return CallInfo(name: name.capitalized, location: line2, grid: grid, licence: licence.capitalized)
    }
}

// MARK: - Logbook uploads

enum QRZLogbook {
    /// Insert one ADIF record. Returns the QRZ log id.
    static func insert(key: String, adif: String) async throws -> String {
        var req = URLRequest(url: URL(string: "https://logbook.qrz.com/api")!)
        req.httpMethod = "POST"; req.timeoutInterval = 20
        req.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        req.setValue("BierWave-macOS/\(Engine.version)", forHTTPHeaderField: "User-Agent")
        var allowed = CharacterSet.alphanumerics; allowed.insert(charactersIn: "-._~")
        func enc(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: allowed) ?? "" }
        req.httpBody = Data("KEY=\(enc(key))&ACTION=INSERT&ADIF=\(enc(adif))".utf8)
        let (data, _) = try await URLSession.shared.data(for: req)
        let text = String(decoding: data, as: UTF8.self)
        var fields: [String: String] = [:]
        for pair in text.split(separator: "&") { let kv = pair.split(separator: "=", maxSplits: 1); if kv.count == 2 { fields[String(kv[0])] = String(kv[1]).removingPercentEncoding ?? String(kv[1]) } }
        guard fields["RESULT"] == "OK" || fields["RESULT"] == "REPLACE", let id = fields["LOGID"] else {
            throw NSError(domain: "QRZ", code: 1, userInfo: [NSLocalizedDescriptionKey: fields["REASON"] ?? "upload failed"])
        }
        return id
    }
}

enum LoTW {
    static let tqsl = URL(fileURLWithPath: "/Applications/TrustedQSL/tqsl.app/Contents/MacOS/tqsl")
    static var installed: Bool { FileManager.default.isExecutableFile(atPath: tqsl.path) }
    /// Sign and upload with ARRL's TQSL (which holds your LoTW certificate). Returns TQSL's exit status and output.
    static func upload(adif: String) async -> (Int32, String) {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("bierwave-lotw-\(Int(Date().timeIntervalSince1970)).adi")
        do { try adif.write(to: file, atomically: true, encoding: .utf8) } catch { return (-1, error.localizedDescription) }
        return await withCheckedContinuation { cont in
            let p = Process(); let out = Pipe()
            p.executableURL = tqsl
            p.arguments = ["-d", "-u", "-a", "compliant", "-x", file.path]   // no dialogs, upload, skip duplicates, exit
            p.standardOutput = out; p.standardError = out
            p.terminationHandler = { t in
                let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                try? FileManager.default.removeItem(at: file)
                cont.resume(returning: (t.terminationStatus, text))
            }
            do { try p.run() } catch { cont.resume(returning: (-1, error.localizedDescription)) }
        }
    }
}

// MARK: - Notifications

enum Notify {
    static func authorize() { UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in } }
    static func post(_ title: String, _ body: String) {
        let c = UNMutableNotificationContent(); c.title = title; c.body = body; c.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil))
    }
}

// MARK: - Power (field mode)

enum Power {
    static var onBattery: Bool {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let type = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() as String? else { return false }
        return type == kIOPSBatteryPowerValue
    }
}

// MARK: - Monitor audio: the radio's own 7812.5 Hz receive stream on the Mac's speakers

final class Monitor {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 7812.5, channels: 1, interleaved: false)!
    private var running = false
    var volume: Float = 0.6 { didSet { player.volume = volume } }

    func start() {
        guard !running else { return }
        engine.attach(player)
        engine.connect(player, to: engine.mainMixerNode, format: format)
        do { try engine.start(); player.play(); player.volume = volume; running = true } catch { running = false }
    }
    func stop() { guard running else { return }; player.stop(); engine.stop(); running = false }
    /// Unsigned 8-bit samples from the radio.
    func play(_ bytes: [UInt8]) {
        guard running, !bytes.isEmpty, let buf = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(bytes.count)) else { return }
        buf.frameLength = AVAudioFrameCount(bytes.count)
        let p = buf.floatChannelData![0]
        for (i, b) in bytes.enumerated() { p[i] = (Float(b) - 128) / 128 }
        player.scheduleBuffer(buf, completionHandler: nil)
    }
}

// MARK: - Sound-device link (BierWave Audio driver)

/// Connects BierWave to the "BierWave RX" and "BierWave TX" virtual sound devices, so a sound-card program
/// (JS8Call, fldigi, a modem) works unchanged: receive audio is played into BierWave RX (the program records from
/// it), and whatever the program plays into BierWave TX is captured and sent to the engine. Keying comes from the
/// program over the Hamlib port; the engine checks every over like WSJT-X's.
final class SoundLink {
    static let rxUID = "io.github.oliversheley.bierwave.audio.rx"
    static let txUID = "io.github.oliversheley.bierwave.audio.tx"
    static let rate = 48000.0

    // Audio queues addressed by device UID (the same path any recording app uses; proven against the driver).
    private var outQ: AudioQueueRef?
    private var inQ: AudioQueueRef?
    private let queue = DispatchQueue(label: "bierwave.soundlink", qos: .userInteractive)
    private let lock = NSLock()
    // Receive ring at 48 kHz (radio audio, upsampled from 7812.5 by linear interpolation).
    private var ring = [Float](repeating: 0, count: 48000)
    private var wr = 0, rd = 0
    private var primed = false
    private var prev: Float = 0, pos = 0.0
    private let step = 7812.5 / 48000.0
    private var pending: [Float] = []
    private var lastSound = 0.0
    private(set) var running = false
    /// Receive samples delivered into BierWave RX since start (a health counter for the panel).
    private(set) var fed = 0
    /// One TXAUDIO line (~20 ms) of transmit audio, on the capture queue.
    var onLine: ((String) -> Void)?
    /// Peak level of the captured transmit audio, for the meter.
    var onLevel: ((Float) -> Void)?

    /// The device id for a BierWave Audio device, or nil when the driver isn't installed.
    static func device(_ uid: String) -> AudioDeviceID? {
        var cf = uid as CFString
        var id = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
                                              mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        let st = withUnsafeMutablePointer(to: &cf) { q in
            AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr,
                                       UInt32(MemoryLayout<CFString>.size), q, &size, &id)
        }
        return st == noErr && id != 0 ? id : nil
    }
    static var installed: Bool { device(rxUID) != nil && device(txUID) != nil }

    /// Microphone permission: macOS asks before any app records from a sound input, virtual ones included.
    static func requestCapture(_ done: @escaping (Bool) -> Void) {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: done(true)
        case .notDetermined: AVCaptureDevice.requestAccess(for: .audio) { ok in DispatchQueue.main.async { done(ok) } }
        default: done(false)
        }
    }

    private static func fail(_ what: String, _ st: OSStatus) -> NSError {
        NSError(domain: "BierWave", code: Int(st), userInfo: [NSLocalizedDescriptionKey: "\(what) (error \(st))"])
    }
    private static func use(_ q: AudioQueueRef, _ uid: String) -> OSStatus {
        var cf = uid as CFString
        return withUnsafePointer(to: &cf) { AudioQueueSetProperty(q, kAudioQueueProperty_CurrentDevice, $0, UInt32(MemoryLayout<CFString>.size)) }
    }

    func start() throws {
        guard !running else { return }
        guard Self.installed else {
            throw NSError(domain: "BierWave", code: 2, userInfo: [NSLocalizedDescriptionKey: "The BierWave Audio driver isn't installed"])
        }
        lock.lock(); wr = 0; rd = 0; primed = false; prev = 0; pos = 0; fed = 0; lock.unlock()
        pending.removeAll()
        // Receive: radio audio into BierWave RX (48 kHz stereo float).
        var of = AudioStreamBasicDescription(mSampleRate: Self.rate, mFormatID: kAudioFormatLinearPCM,
                                             mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
                                             mBytesPerPacket: 8, mFramesPerPacket: 1, mBytesPerFrame: 8,
                                             mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0)
        var oq: AudioQueueRef?
        var st = AudioQueueNewOutputWithDispatchQueue(&oq, &of, 0, queue) { [weak self] q, b in self?.fill(q, b) }
        guard st == noErr, let o = oq else { throw Self.fail("Couldn't open an audio output", st) }
        st = Self.use(o, Self.rxUID)
        guard st == noErr else { AudioQueueDispose(o, true); throw Self.fail("Couldn't open BierWave RX", st) }
        for _ in 0..<3 {
            var b: AudioQueueBufferRef?
            if AudioQueueAllocateBuffer(o, 1024 * 8, &b) == noErr, let b = b { fill(o, b) }
        }
        st = AudioQueueStart(o, nil)
        guard st == noErr else { AudioQueueDispose(o, true); throw Self.fail("Couldn't start BierWave RX", st) }
        outQ = o
        // Transmit: capture BierWave TX (48 kHz mono float), 960 frames (one TXAUDIO line) a buffer.
        var inf = AudioStreamBasicDescription(mSampleRate: Self.rate, mFormatID: kAudioFormatLinearPCM,
                                              mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
                                              mBytesPerPacket: 4, mFramesPerPacket: 1, mBytesPerFrame: 4,
                                              mChannelsPerFrame: 1, mBitsPerChannel: 32, mReserved: 0)
        var iq: AudioQueueRef?
        st = AudioQueueNewInputWithDispatchQueue(&iq, &inf, 0, queue) { [weak self] q, b, _, _, _ in
            self?.capture(b); AudioQueueEnqueueBuffer(q, b, 0, nil)
        }
        guard st == noErr, let i = iq else { stop(); throw Self.fail("Couldn't open an audio input", st) }
        inQ = i
        st = Self.use(i, Self.txUID)
        guard st == noErr else { stop(); throw Self.fail("Couldn't open BierWave TX", st) }
        for _ in 0..<4 {
            var b: AudioQueueBufferRef?
            if AudioQueueAllocateBuffer(i, 960 * 4, &b) == noErr, let b = b { AudioQueueEnqueueBuffer(i, b, 0, nil) }
        }
        st = AudioQueueStart(i, nil)
        guard st == noErr else { stop(); throw Self.fail("Couldn't start capturing BierWave TX", st) }
        running = true
    }
    func stop() {
        if let q = outQ { AudioQueueStop(q, true); AudioQueueDispose(q, true) }
        if let q = inQ { AudioQueueStop(q, true); AudioQueueDispose(q, true) }
        outQ = nil; inQ = nil; running = false
    }

    /// Unsigned 8-bit receive samples from the radio, at 7812.5 per second.
    func play(_ bytes: [UInt8]) {
        guard running, !bytes.isEmpty else { return }
        lock.lock(); defer { lock.unlock() }
        let n = ring.count
        for b in bytes {
            let x = (Float(b) - 128) / 128
            while pos < 1 { ring[wr % n] = prev + (x - prev) * Float(pos); wr += 1; pos += step }
            pos -= 1; prev = x
        }
        if wr - rd > n / 2 { rd = wr - 4800 }   // more than 0.5 s behind (a stall): skip to the newest 100 ms
    }
    private func fill(_ q: AudioQueueRef, _ b: AudioQueueBufferRef) {
        let frames = Int(b.pointee.mAudioDataBytesCapacity) / 8
        let p = b.pointee.mAudioData.assumingMemoryBound(to: Float.self)
        lock.lock()
        let n = ring.count
        if !primed && wr - rd >= 4800 { primed = true }   // 100 ms cushion against network jitter
        for i in 0..<frames {
            var v: Float = 0
            if primed && rd < wr { v = ring[rd % n]; rd += 1 }
            p[2 * i] = v; p[2 * i + 1] = v
        }
        if primed { fed += frames }
        if rd >= wr { primed = false }
        lock.unlock()
        b.pointee.mAudioDataByteSize = UInt32(frames * 8)
        AudioQueueEnqueueBuffer(q, b, 0, nil)
    }

    private func capture(_ b: AudioQueueBufferRef) {
        let n = Int(b.pointee.mAudioDataByteSize) / 4
        guard n > 0 else { return }
        let ch = b.pointee.mAudioData.assumingMemoryBound(to: Float.self)
        var peak: Float = 0
        for i in 0..<n { peak = max(peak, abs(ch[i])) }
        onLevel?(peak)
        // A program plays silence between overs: only send while it is actually playing (and a moment after).
        let now = ProcessInfo.processInfo.systemUptime
        if peak > 0.0005 { lastSound = now }
        guard now - lastSound < 0.5 else { pending.removeAll(); return }
        pending.append(contentsOf: UnsafeBufferPointer(start: ch, count: n))
        while pending.count >= 960 {
            let block = pending.prefix(960); pending.removeFirst(960)
            var data = Data(capacity: 960 * 4)
            for v in block { var le = v.bitPattern.littleEndian; withUnsafeBytes(of: &le) { data.append(contentsOf: $0) } }
            onLine?("TXAUDIO " + data.base64EncodedString())
        }
    }
}

// MARK: - Grey line (day/night terminator)

enum GreyLine {
    /// Subsolar point for a date (accurate to a fraction of a degree; enough for a map shading).
    static func subsolar(_ date: Date) -> (lat: Double, lon: Double) {
        let d = date.timeIntervalSince1970 / 86400 + 2440587.5 - 2451545.0
        let g = (357.529 + 0.98560028 * d) * .pi / 180
        let q = 280.459 + 0.98564736 * d
        let l = (q + 1.915 * sin(g) + 0.020 * sin(2 * g)) * .pi / 180
        let e = (23.439 - 0.00000036 * d) * .pi / 180
        let dec = asin(sin(e) * sin(l))
        let ra = atan2(cos(e) * sin(l), cos(l)) * 180 / .pi
        let gmst = (280.46061837 + 360.98564736629 * d).truncatingRemainder(dividingBy: 360)
        var lon = ra - gmst
        lon = (lon + 540).truncatingRemainder(dividingBy: 360) - 180
        return (dec * 180 / .pi, lon)
    }
}
