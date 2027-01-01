import Foundation
import AppKit
import AVFoundation
import Speech
import SQLite3
import UniformTypeIdentifiers
import Observation

// Station desk: manual logging (voice and CW contacts), offline country and US licence lookup, ADIF import,
// receive-audio recording, on-device speech transcription and the CW decoder's output. Everything here works
// without a network once the country file and the FCC database have been downloaded.

// MARK: - Country files (cty.dat)

struct DxEntity: Equatable {
    var name: String
    var prefix: String
    var cq: Int
    var itu: Int
    var continent: String
    /// Degrees, north and east positive.
    var lat: Double
    var lon: Double
}

/// AD1C's cty.dat (country-files.com): DXCC entities with their prefixes and exact calls. Read once into memory.
final class CountryFiles {
    static let url = URL(string: "https://www.country-files.com/cty/cty.dat")!
    private(set) var entities: [DxEntity] = []
    private var prefixes: [String: DxEntity] = [:]
    private var exact: [String: DxEntity] = [:]
    var count: Int { entities.count }

    /// Parse cty.dat text. Records end with ";": a header of eight ":"-terminated fields, then comma-separated
    /// prefixes and "="-marked exact calls, each with optional overrides (CQ) [ITU] <lat/lon> {continent} ~utc~.
    static func parse(_ text: String) -> CountryFiles? {
        let out = CountryFiles()
        for record in text.split(separator: ";") {
            let fields = record.split(separator: ":", maxSplits: 8, omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            guard fields.count == 9, let cq = Int(fields[1]), let itu = Int(fields[2]), let lat = Double(fields[4]), let lon = Double(fields[5]) else { continue }
            let entity = DxEntity(name: fields[0], prefix: fields[7].replacingOccurrences(of: "*", with: ""), cq: cq, itu: itu,
                                  continent: fields[3], lat: lat, lon: -lon)   // cty.dat gives longitude west-positive
            out.entities.append(entity)
            for raw in fields[8].split(separator: ",") {
                var token = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !token.isEmpty else { continue }
                let isExact = token.hasPrefix("=")
                if isExact { token.removeFirst() }
                var e = entity
                let callEnd = token.firstIndex(where: { "([<{~".contains($0) }) ?? token.endIndex
                let call = String(token[..<callEnd]).uppercased()
                let overrides = token[callEnd...]
                func between(_ open: Character, _ close: Character) -> String? {
                    guard let a = overrides.firstIndex(of: open), let b = overrides[a...].firstIndex(of: close) else { return nil }
                    return String(overrides[overrides.index(after: a)..<b])
                }
                if let v = between("(", ")").flatMap(Int.init) { e.cq = v }
                if let v = between("[", "]").flatMap(Int.init) { e.itu = v }
                if let v = between("{", "}") { e.continent = v }
                if let v = between("<", ">") {
                    let p = v.split(separator: "/").compactMap { Double($0) }
                    if p.count == 2 { e.lat = p[0]; e.lon = -p[1] }
                }
                guard !call.isEmpty else { continue }
                if isExact { out.exact[call] = e } else { out.prefixes[call] = e }
            }
        }
        return out.entities.isEmpty ? nil : out
    }

    /// The entity for a callsign: an exact-call entry first, then the longest matching prefix. Portable calls use
    /// the location part (VP2E/K0ABC, K0ABC/VP9); /P, /M, /QRP and call-area digits are ignored; /MM has no entity.
    func lookup(_ callsign: String) -> DxEntity? {
        let call = callsign.uppercased().trimmingCharacters(in: .whitespaces)
        guard !call.isEmpty else { return nil }
        if let e = exact[call] { return e }
        var parts = call.split(separator: "/").map(String.init)
        if parts.contains("MM") || parts.contains("AM") { return nil }
        parts.removeAll { ["P", "M", "QRP", "A", "R", "LH", "B", "J"].contains($0) || ($0.count == 1 && $0.first!.isNumber) }
        guard !parts.isEmpty else { return nil }
        let base: String
        if parts.count == 1 { base = parts[0] } else {
            if let e = exact[parts.max { $0.count < $1.count }!] { return e }
            base = parts.min { $0.count < $1.count }!
        }
        var n = base.count
        while n > 0 {
            if let e = prefixes[String(base.prefix(n))] { return e }
            n -= 1
        }
        return nil
    }
}

enum GreatCircle {
    /// Initial bearing (degrees true) and distance (km) between two points.
    static func path(from a: (lat: Double, lon: Double), to b: (lat: Double, lon: Double)) -> (bearing: Double, km: Double) {
        let r = Double.pi / 180
        let (p1, p2, dl) = (a.lat * r, b.lat * r, (b.lon - a.lon) * r)
        let y = sin(dl) * cos(p2)
        let x = cos(p1) * sin(p2) - sin(p1) * cos(p2) * cos(dl)
        let bearing = (atan2(y, x) / r + 360).truncatingRemainder(dividingBy: 360)
        let h = sin((p2 - p1) / 2) * sin((p2 - p1) / 2) + cos(p1) * cos(p2) * sin(dl / 2) * sin(dl / 2)
        return (bearing, 6371 * 2 * atan2(sqrt(h), sqrt(max(0, 1 - h))))
    }
}

// MARK: - FCC amateur licence database (offline)

/// The FCC's weekly ULS amateur file (l_amat.zip), reduced to one SQLite table of active licences.
final class FccDatabase {
    static let url = URL(string: "https://data.fcc.gov/download/pub/uls/complete/l_amat.zip")!
    private var db: OpaquePointer?
    private var query: OpaquePointer?
    private(set) var count = 0
    private(set) var built: Date?

    init?(path: URL) {
        guard FileManager.default.fileExists(atPath: path.path),
              sqlite3_open_v2(path.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else { return nil }
        guard sqlite3_prepare_v2(db, "SELECT name, class, city, state, expires FROM lic WHERE call = ?", -1, &query, nil) == SQLITE_OK else {
            sqlite3_close(db); return nil
        }
        var s: OpaquePointer?
        if sqlite3_prepare_v2(db, "SELECT COUNT(*) FROM lic", -1, &s, nil) == SQLITE_OK, sqlite3_step(s) == SQLITE_ROW { count = Int(sqlite3_column_int64(s, 0)) }
        sqlite3_finalize(s)
        built = (try? FileManager.default.attributesOfItem(atPath: path.path))?[.modificationDate] as? Date
    }
    deinit { sqlite3_finalize(query); sqlite3_close(db) }

    static let classes = ["E": "Extra", "A": "Advanced", "G": "General", "T": "Technician", "N": "Novice", "P": "Technician Plus"]

    func lookup(_ callsign: String) -> CallInfo? {
        let parts = callsign.uppercased().split(separator: "/").map(String.init)
        guard let call = parts.max(by: { $0.count < $1.count }) else { return nil }
        sqlite3_reset(query)
        sqlite3_bind_text(query, 1, call, -1, unsafeBitCast(-1, to: sqlite3_destructor_type.self))
        guard sqlite3_step(query) == SQLITE_ROW else { return nil }
        func col(_ i: Int32) -> String { sqlite3_column_text(query, i).map { String(cString: $0) } ?? "" }
        let place = [col(2).capitalized, col(3)].filter { !$0.isEmpty }.joined(separator: ", ")
        return CallInfo(name: col(0), location: place, grid: "", licence: Self.classes[col(1)] ?? col(1))
    }

    /// Build the database from the FCC's EN (names), HD (status) and AM (class) files. Runs for a minute or two.
    static func build(from dir: URL, into path: URL, progress: @escaping (String) -> Void) throws -> Int {
        // usi -> licence class, and the usi of every active licence.
        var cls: [String: String] = [:]
        var active: [String: String] = [:]   // usi -> expiry date
        progress("Reading licence classes…")
        try LineReader.each(dir.appendingPathComponent("AM.dat")) { f in
            if f.count > 5, f[0] == "AM" { cls[String(f[1])] = String(f[5]) }
        }
        progress("Reading licence status…")
        try LineReader.each(dir.appendingPathComponent("HD.dat")) { f in
            if f.count > 8, f[0] == "HD", f[5] == "A" { active[String(f[1])] = String(f[8]) }
        }
        let tmp = path.appendingPathExtension("building")
        try? FileManager.default.removeItem(at: tmp)
        var db: OpaquePointer?
        guard sqlite3_open(tmp.path, &db) == SQLITE_OK else { throw NSError(domain: "FCC", code: 1, userInfo: [NSLocalizedDescriptionKey: "Can't create the database"]) }
        defer { sqlite3_close(db) }
        sqlite3_exec(db, "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; CREATE TABLE lic(call TEXT PRIMARY KEY, name TEXT, class TEXT, city TEXT, state TEXT, expires TEXT) WITHOUT ROWID; BEGIN;", nil, nil, nil)
        var ins: OpaquePointer?
        sqlite3_prepare_v2(db, "INSERT OR REPLACE INTO lic VALUES (?,?,?,?,?,?)", -1, &ins, nil)
        defer { sqlite3_finalize(ins) }
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        var n = 0
        progress("Writing licences…")
        try LineReader.each(dir.appendingPathComponent("EN.dat")) { f in
            guard f.count > 17, f[0] == "EN", let expires = active[String(f[1])], !f[4].isEmpty else { return }
            let person = [f[8], f[9], f[10], f[11]].filter { !$0.isEmpty }.joined(separator: " ")
            let name = (person.isEmpty ? String(f[7]) : person).capitalized
            let values = [String(f[4]), name, cls[String(f[1])] ?? "", String(f[16]), String(f[17]), expires]
            sqlite3_reset(ins)
            for (i, v) in values.enumerated() { sqlite3_bind_text(ins, Int32(i + 1), v, -1, transient) }
            if sqlite3_step(ins) == SQLITE_DONE { n += 1 }
            if n % 200_000 == 0 { progress("Writing licences… \(n / 1000)k") }
        }
        sqlite3_exec(db, "COMMIT;", nil, nil, nil)
        sqlite3_close(db); db = nil
        guard n > 0 else { throw NSError(domain: "FCC", code: 2, userInfo: [NSLocalizedDescriptionKey: "No active licences found in the FCC file"]) }
        try? FileManager.default.removeItem(at: path)
        try FileManager.default.moveItem(at: tmp, to: path)
        return n
    }
}

/// Reads a large "|"-delimited text file a chunk at a time and hands over each line's fields.
enum LineReader {
    static func each(_ url: URL, _ body: ([Substring]) -> Void) throws {
        let h = try FileHandle(forReadingFrom: url)
        defer { try? h.close() }
        var carry = Data()
        while true {
            let chunk = h.readData(ofLength: 4 << 20)
            if chunk.isEmpty { break }
            carry.append(chunk)
            guard let last = carry.lastIndex(of: 0x0A) else { continue }
            let text = String(decoding: carry[carry.startIndex..<last], as: UTF8.self)
            carry = Data(carry[carry.index(after: last)...])
            // The FCC files end lines with CR LF, which Swift reads as one Character: split on any newline.
            for line in text.split(whereSeparator: \.isNewline) {
                body(line.split(separator: "|", omittingEmptySubsequences: false))
            }
        }
        if !carry.isEmpty {
            let line = String(decoding: carry, as: UTF8.self).trimmingCharacters(in: .newlines)
            if !line.isEmpty { body(line.split(separator: "|", omittingEmptySubsequences: false)) }
        }
    }
}

// MARK: - ADIF import

enum Adif {
    /// Parse ADIF text into field dictionaries, one per record. Field lengths count bytes, as the format defines.
    static func records(_ data: Data) -> [[String: String]] {
        let b = [UInt8](data)
        var i = 0
        // Skip the header if there is one (a file starting with "<" has none).
        if b.first != UInt8(ascii: "<") {
            if let r = find(b, "<EOH>", from: 0) { i = r + 5 } else { return [] }
        }
        var out: [[String: String]] = []
        var cur: [String: String] = [:]
        while i < b.count {
            guard let lt = b[i...].firstIndex(of: UInt8(ascii: "<")), let gt = b[lt...].firstIndex(of: UInt8(ascii: ">")) else { break }
            let spec = String(decoding: b[(lt + 1)..<gt], as: UTF8.self)
            let parts = spec.split(separator: ":")
            let name = parts.first.map { $0.uppercased() } ?? ""
            i = gt + 1
            if name == "EOR" { if !cur.isEmpty { out.append(cur) }; cur = [:]; continue }
            if name == "EOH" { cur = [:]; continue }
            guard parts.count >= 2, let len = Int(parts[1]), len >= 0, i + len <= b.count else { continue }
            cur[name] = String(decoding: b[i..<(i + len)], as: UTF8.self)
            i += len
        }
        return out
    }
    private static func find(_ b: [UInt8], _ s: String, from: Int) -> Int? {
        let t = Array(s.utf8)
        guard b.count >= t.count else { return nil }
        var i = from
        while i <= b.count - t.count {
            if b[i..<(i + t.count)].elementsEqual(t, by: { $0 & 0xDF == $1 & 0xDF }) { return i }
            i += 1
        }
        return nil
    }

    static func qso(_ r: [String: String], myCall: String, myGrid: String) -> QSO? {
        guard let call = r["CALL"]?.uppercased(), !call.isEmpty, let date = r["QSO_DATE"], let on = time(date, r["TIME_ON"] ?? "0000") else { return nil }
        let off = time(r["QSO_DATE_OFF"] ?? date, r["TIME_OFF"] ?? "") ?? on
        var hz: UInt64 = 0
        if let f = r["FREQ"].flatMap(Double.init) { hz = UInt64((f * 1e6).rounded()) }
        else if let band = r["BAND"]?.lowercased(), let b = Band.all.first(where: { $0.name == band }) { hz = b.lowHz }
        var mode = r["MODE"]?.uppercased() ?? ""
        if let sub = r["SUBMODE"]?.uppercased(), !sub.isEmpty, mode == "MFSK" { mode = sub }
        var q = QSO(timeOn: on, timeOff: max(off, on), call: call, grid: r["GRIDSQUARE"] ?? "", freqHz: hz, mode: mode,
                    rstSent: r["RST_SENT"] ?? "", rstRcvd: r["RST_RCVD"] ?? "", txPower: r["TX_PWR"] ?? "", name: r["NAME"] ?? "",
                    comments: r["COMMENT"] ?? r["NOTES"] ?? "", myCall: r["STATION_CALLSIGN"] ?? r["OPERATOR"] ?? myCall,
                    myGrid: r["MY_GRIDSQUARE"] ?? myGrid)
        q.qth = r["QTH"]
        if r["LOTW_QSL_SENT"]?.uppercased() == "Y" { q.lotwSent = true }
        if let id = r["QRZCOM_QSO_UPLOAD_STATUS"], id.uppercased() == "Y" { q.qrzLogId = "imported" }
        return q
    }
    private static func time(_ date: String, _ hhmm: String) -> Date? {
        let t = hhmm.count == 4 ? hhmm + "00" : hhmm
        guard date.count == 8, t.count == 6 else { return nil }
        let f = DateFormatter(); f.dateFormat = "yyyyMMddHHmmss"; f.timeZone = TimeZone(identifier: "UTC"); f.locale = Locale(identifier: "en_US_POSIX")
        return f.date(from: date + t)
    }
}

// MARK: - Recording

/// Writes the radio's receive audio as it arrives: unsigned 8-bit mono WAV at the radio's rate, which is exactly
/// what the radio sends, so nothing is converted or lost.
final class WavRecorder {
    let url: URL
    let started = Date()
    private let handle: FileHandle
    private(set) var bytes = 0
    static let rate: UInt32 = 7812

    init(url: URL) throws {
        self.url = url
        FileManager.default.createFile(atPath: url.path, contents: Self.header(dataBytes: 0))
        handle = try FileHandle(forWritingTo: url)
        handle.seekToEndOfFile()
    }
    func append(_ samples: [UInt8]) {
        guard !samples.isEmpty, bytes < 1_500_000_000 else { return }
        handle.write(Data(samples)); bytes += samples.count
    }
    var seconds: Double { Double(bytes) / Double(Self.rate) }
    func finish() {
        handle.seek(toFileOffset: 0)
        handle.write(Self.header(dataBytes: bytes))
        try? handle.close()
    }
    static func header(dataBytes: Int) -> Data {
        var d = Data()
        func u32(_ v: UInt32) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        func u16(_ v: UInt16) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        d.append(contentsOf: Array("RIFF".utf8)); u32(UInt32(36 + dataBytes)); d.append(contentsOf: Array("WAVE".utf8))
        d.append(contentsOf: Array("fmt ".utf8)); u32(16); u16(1); u16(1); u32(rate); u32(rate); u16(1); u16(8)
        d.append(contentsOf: Array("data".utf8)); u32(UInt32(dataBytes))
        return d
    }
}

// MARK: - Speech transcription (Apple's on-device recogniser)

/// Turns receive audio into text with macOS's on-device speech recogniser: no audio leaves the Mac. The
/// recogniser was trained on clean speech; on HF it does well with strong signals and poorly near the noise.
final class Transcriber {
    var onResult: (_ text: String, _ final: Bool) -> Void = { _, _ in }
    var onState: (_ message: String) -> Void = { _ in }
    private let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US"))
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var started: Date?
    private let input = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 7812.5, channels: 1, interleaved: false)!
    private let output = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16000, channels: 1, interleaved: false)!
    private lazy var converter = AVAudioConverter(from: input, to: output)
    private(set) var running = false

    func start() {
        SFSpeechRecognizer.requestAuthorization { status in
            DispatchQueue.main.async {
                guard status == .authorized else { self.onState("Speech recognition isn't allowed: System Settings → Privacy & Security → Speech Recognition"); return }
                guard let r = self.recognizer, r.isAvailable else { self.onState("The speech recogniser isn't available"); return }
                guard r.supportsOnDeviceRecognition else { self.onState("On-device speech isn't available: turn on Dictation in System Settings → Keyboard so macOS downloads it"); return }
                self.running = true
                self.begin()
                self.onState("Listening (on this Mac only)")
            }
        }
    }
    func stop() {
        running = false
        request?.endAudio(); task?.cancel()
        request = nil; task = nil
    }
    /// The recogniser works on segments of up to about a minute; start a new one before that.
    private func begin() {
        guard running, let r = recognizer else { return }
        task?.cancel()
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.requiresOnDeviceRecognition = true
        req.shouldReportPartialResults = true
        req.taskHint = .dictation
        req.contextualStrings = Phonetics.words.map { $0.capitalized } + ["CQ", "QSL", "QRZ", "five nine", "copy", "seventy three"]
        if #available(macOS 13.0, *) { req.addsPunctuation = false }
        request = req; started = Date()
        task = r.recognitionTask(with: req) { [weak self] result, error in
            DispatchQueue.main.async {
                guard let self = self else { return }
                if let result = result {
                    self.onResult(result.bestTranscription.formattedString, result.isFinal)
                    if result.isFinal { self.begin() }
                } else if error != nil, self.running, self.request === req {
                    // No speech in this segment, or the segment ran out: carry on with a new one.
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { if self.request === req { self.begin() } }
                }
            }
        }
    }
    /// Unsigned 8-bit samples from the radio.
    func feed(_ bytes: [UInt8]) {
        guard running, let req = request, let conv = converter, !bytes.isEmpty,
              let buf = AVAudioPCMBuffer(pcmFormat: input, frameCapacity: AVAudioFrameCount(bytes.count)) else { return }
        buf.frameLength = AVAudioFrameCount(bytes.count)
        let p = buf.floatChannelData![0]
        for (i, b) in bytes.enumerated() { p[i] = (Float(b) - 128) / 128 }
        let cap = AVAudioFrameCount(Double(bytes.count) * 16000 / 7812.5) + 64
        guard let out = AVAudioPCMBuffer(pcmFormat: output, frameCapacity: cap) else { return }
        var given = false
        conv.convert(to: out, error: nil) { _, status in
            if given { status.pointee = .noDataNow; return nil }
            given = true; status.pointee = .haveData; return buf
        }
        if out.frameLength > 0 { req.append(out) }
        if let s = started, Date().timeIntervalSince(s) > 50 { req.endAudio() }   // final result arrives, then begin()
    }
}

/// Finds callsigns in spoken or decoded text: phonetic alphabet ("Kilo Zero Alpha Bravo Charlie"), spelled letters
/// and digits, or a callsign written out. Candidates are suggestions for the operator, never logged by themselves.
enum Phonetics {
    static let letters: [String: Character] = [
        "alpha": "A", "alfa": "A", "bravo": "B", "charlie": "C", "delta": "D", "echo": "E", "foxtrot": "F", "fox": "F", "golf": "G",
        "hotel": "H", "india": "I", "juliet": "J", "juliett": "J", "kilo": "K", "lima": "L", "mike": "M", "november": "N",
        "oscar": "O", "papa": "P", "quebec": "Q", "romeo": "R", "sierra": "S", "tango": "T", "uniform": "U", "victor": "V",
        "whiskey": "W", "whisky": "W", "xray": "X", "x-ray": "X", "yankee": "Y", "zulu": "Z",
    ]
    static let digits: [String: Character] = [
        "zero": "0", "oh": "0", "one": "1", "two": "2", "three": "3", "four": "4", "five": "5", "six": "6",
        "seven": "7", "eight": "8", "nine": "9", "niner": "9",
    ]
    static var words: [String] { Array(letters.keys.filter { !$0.contains("-") && $0 != "fox" }) + ["zero", "niner"] }
    private static let pattern = try! NSRegularExpression(pattern: "^([A-Z]{1,2}|[A-Z][0-9]|[0-9][A-Z])[0-9]{1,2}[A-Z]{1,4}$")
    static func isCall(_ s: String) -> Bool { pattern.firstMatch(in: s, range: NSRange(s.startIndex..., in: s)) != nil }

    struct Candidate: Equatable, Identifiable { var id: String { call }; let call: String; let phonetic: Bool }

    static func candidates(in text: String) -> [Candidate] {
        var out: [Candidate] = []
        func add(_ c: String, _ phonetic: Bool) { if isCall(c), !out.contains(where: { $0.call == c }) { out.append(Candidate(call: c, phonetic: phonetic)) } }
        // Words, with "x ray" joined.
        var words = text.lowercased().replacingOccurrences(of: "x ray", with: "xray")
            .components(separatedBy: CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-/")).inverted).filter { !$0.isEmpty }
        words = words.map { $0 == "x-ray" ? "xray" : $0 }
        // Symbols: each word becomes letters/digits or breaks the run.
        var runs: [[(Character, Bool)]] = [[]]
        for w in words {
            if let c = letters[w] { runs[runs.count - 1].append((c, true)) }
            else if let d = digits[w] { runs[runs.count - 1].append((d, true)) }
            else if w.count == 1, let c = w.uppercased().first, c.isLetter || c.isNumber { runs[runs.count - 1].append((c, false)) }
            else if w.allSatisfy({ $0.isNumber }) && w.count <= 2 { for c in w { runs[runs.count - 1].append((c, false)) } }
            else {
                let up = w.uppercased()
                if isCall(up) { add(up, false) }
                // A word like "k0" followed by spelled letters still joins up.
                if up.count <= 3, up.allSatisfy({ $0.isLetter || $0.isNumber }), up.contains(where: { $0.isNumber }) {
                    for c in up { runs[runs.count - 1].append((c, false)) }
                } else { runs.append([]) }
            }
        }
        // Longest callsign-shaped stretch in each run.
        for run in runs where run.count >= 3 {
            var best: (String, Bool)?
            for i in 0..<run.count {
                for j in stride(from: min(run.count, i + 8), to: i + 2, by: -1) {
                    let s = String(run[i..<j].map { $0.0 })
                    if isCall(s), s.count > (best?.0.count ?? 0) { best = (s, run[i..<j].contains { $0.1 }) }
                }
            }
            if let b = best { add(b.0, b.1) }
        }
        return out
    }
}

// MARK: - Desk state

struct TranscriptLine: Identifiable { let id = UUID(); let time: Date; let dialHz: UInt64; let text: String }

@Observable
final class LogDesk {
    @ObservationIgnored weak var e: Engine?

    // Quick entry
    var call = "" { didSet { callChanged(oldValue) } }
    var rstSent = ""
    var rstRcvd = ""
    var name = ""
    var comments = ""
    var power = ""
    var startedAt: Date?
    var search = ""
    var editing: QSO?

    // Reference data
    var cty: CountryFiles?
    var fcc: FccDatabase?
    var ctyStatus = ""
    var fccStatus = ""
    var fccBusy = false
    var ctyBusy = false

    // Listening
    var recorder: WavRecorder?
    var recordSeconds: Double = 0
    var transcribing = false
    var transcriptStatus = ""
    var partial = ""
    var transcript: [TranscriptLine] = []
    var transcriptSearch = ""
    var cwOn = false
    var cwTone = 0          // 0 = find it
    var cwText = ""
    var cwWpm: Double = 0
    var cwHz: Double = 0
    var cwLocked = false
    var candidates: [Phonetics.Candidate] = []
    var dismissed: Set<String> = []
    @ObservationIgnored private let transcriber = Transcriber()

    var needsAudio: Bool { recorder != nil || transcribing }

    static var supportDir: URL {
        let d = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("BierWave", isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d
    }
    static var recordingsDir: URL {
        let d = FileManager.default.urls(for: .musicDirectory, in: .userDomainMask)[0].appendingPathComponent("BierWave Recordings", isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d
    }
    private var ctyURL: URL { Self.supportDir.appendingPathComponent("cty.dat") }
    private var fccURL: URL { Self.supportDir.appendingPathComponent("fcc-amateur.sqlite") }
    private var transcriptDir: URL { let d = Self.supportDir.appendingPathComponent("Transcripts", isDirectory: true); try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true); return d }

    init() {
        loadCty(); fcc = FccDatabase(path: fccURL); describeFcc()
        transcriber.onResult = { [weak self] text, final in self?.heard(text, final: final) }
        transcriber.onState = { [weak self] s in
            self?.transcriptStatus = s
            if s.hasPrefix("Speech") || s.hasPrefix("The speech") || s.hasPrefix("On-device") { self?.transcribing = false; self?.e?.applyMonitor() }
        }
    }

    // MARK: quick entry

    private func callChanged(_ old: String) {
        let up = call.uppercased().replacingOccurrences(of: " ", with: "")
        if up != call { call = up }   // no re-entry: a property's own didSet doesn't fire again
        if old.isEmpty && !call.isEmpty { startedAt = Date(); defaultReports() }
        if call.isEmpty { startedAt = nil }
        // Offline data at once; the online lookup only once typing has paused.
        guard Callsign.looksLike(call), let e = e else { return }
        if let info = fcc?.lookup(call) { e.lookups[call] = info; return }
        let typed = call
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.2) { [weak self] in if self?.call == typed { e.lookup(typed) } }
    }
    /// Mode for the log, from the radio: SSB for either sideband.
    var radioMode: String {
        switch e?.status?.radioMode ?? "USB" {
        case "USB", "LSB": return "SSB"
        case let m: return m
        }
    }
    var isPhone: Bool { ["SSB", "AM", "FM"].contains(radioMode) }
    private func defaultReports() {
        if rstSent.isEmpty { rstSent = isPhone ? "59" : "599" }
        if rstRcvd.isEmpty { rstRcvd = isPhone ? "59" : "599" }
    }
    func entity(_ call: String) -> DxEntity? { cty?.lookup(call) }
    /// Bearing and distance to the station: its grid if known, else the centre of its country.
    func path(_ call: String, grid: String = "") -> (bearing: Double, km: Double)? {
        guard let me = e.flatMap({ Maidenhead.coordinate($0.myGrid) }) else { return nil }
        if let g = Maidenhead.coordinate(grid) { return GreatCircle.path(from: me, to: g) }
        guard let x = entity(call) else { return nil }
        return GreatCircle.path(from: me, to: (x.lat, x.lon))
    }

    func logEntry() {
        guard let e = e else { return }
        guard Callsign.looksLike(call) else { e.flash("Enter the other station's callsign"); return }
        let now = Date()
        let info = e.lookups[call]
        var q = QSO(timeOn: startedAt ?? now, timeOff: now, call: call, grid: info?.grid ?? "", freqHz: e.dial, mode: radioMode,
                    rstSent: rstSent, rstRcvd: rstRcvd, txPower: power, name: name.isEmpty ? (info?.name ?? "") : name,
                    comments: comments, myCall: e.myCall, myGrid: e.myGrid)
        if let r = recorder { q.recording = r.url.path }
        let heard = transcript.filter { $0.time >= (startedAt ?? now).addingTimeInterval(-300) && $0.text.uppercased().contains(call) }
        if !heard.isEmpty { q.transcript = heard.map { "\(StatusBar.utcTime.string(from: $0.time))Z \($0.text)" }.joined(separator: "\n") }
        e.addQso(q)
        dismissed.insert(call)
        clearEntry()
    }
    func clearEntry() { call = ""; rstSent = ""; rstRcvd = ""; name = ""; comments = ""; startedAt = nil }
    func use(_ c: Phonetics.Candidate) { call = c.call; candidates.removeAll { $0.call == c.call } }
    func dismiss(_ c: Phonetics.Candidate) { dismissed.insert(c.call); candidates.removeAll { $0.call == c.call } }

    var filteredQsos: [QSO] {
        guard let e = e else { return [] }
        let s = search.trimmingCharacters(in: .whitespaces).uppercased()
        guard !s.isEmpty else { return e.qsos }
        return e.qsos.filter { q in
            [q.call, q.mode, q.name.uppercased(), q.comments.uppercased(), q.grid, Band.of(q.freqHz)?.name.uppercased() ?? "",
             entity(q.call)?.name.uppercased() ?? ""].contains { $0.contains(s) }
        }
    }

    // MARK: edit

    func edit(_ q: QSO) { editing = q }
    func saveEdit() {
        guard var q = editing, let e = e else { return }
        q.call = q.call.uppercased().trimmingCharacters(in: .whitespaces)
        q.grid = q.grid.uppercased()
        if q.timeOff < q.timeOn { q.timeOff = q.timeOn }
        e.updateQso(q); editing = nil
    }
    var editFreqMHz: String {
        get { editing.map { String(format: "%.6f", Double($0.freqHz) / 1e6) } ?? "" }
        set { if let v = Double(newValue.trimmingCharacters(in: .whitespaces)), v > 0, v < 500 { editing?.freqHz = UInt64((v * 1e6).rounded()) } }
    }

    // MARK: ADIF import

    func importAdif() {
        guard let e = e else { return }
        let panel = NSOpenPanel()
        panel.title = "Import ADIF"; panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [UTType(filenameExtension: "adi"), UTType(filenameExtension: "adif"), .plainText].compactMap { $0 }
        guard panel.runModal() == .OK, let url = panel.url, let data = try? Data(contentsOf: url) else { return }
        let found = Adif.records(data).compactMap { Adif.qso($0, myCall: e.myCall, myGrid: e.myGrid) }
        let added = e.importQsos(found)
        e.flash("Imported \(added) of \(found.count) QSOs" + (found.count > added ? " (\(found.count - added) already in the log)" : ""))
    }

    // MARK: reference data

    private func loadCty() {
        if let text = (try? String(contentsOf: ctyURL, encoding: .utf8)) ?? (try? String(contentsOf: ctyURL, encoding: .isoLatin1)), let c = CountryFiles.parse(text) {
            cty = c
            let date = (try? FileManager.default.attributesOfItem(atPath: ctyURL.path))?[.modificationDate] as? Date
            ctyStatus = "\(c.count) entities" + (date.map { " · updated \(Self.day.string(from: $0))" } ?? "")
        } else { ctyStatus = "Not downloaded yet" }
    }
    private func describeFcc() {
        if let f = fcc { fccStatus = "\(f.count.formatted()) active US licences" + (f.built.map { " · built \(Self.day.string(from: $0))" } ?? "") }
        else { fccStatus = "Not downloaded yet" }
    }
    static let day: DateFormatter = { let f = DateFormatter(); f.dateStyle = .medium; f.timeStyle = .none; return f }()

    func updateCty() {
        guard !ctyBusy else { return }
        ctyBusy = true; ctyStatus = "Downloading…"
        Task { @MainActor in
            defer { ctyBusy = false }
            do {
                let (data, resp) = try await URLSession.shared.data(from: CountryFiles.url)
                guard (resp as? HTTPURLResponse)?.statusCode == 200 else { ctyStatus = "Download failed"; return }
                let text = String(decoding: data, as: UTF8.self)
                guard CountryFiles.parse(text) != nil else { ctyStatus = "The downloaded file isn't a cty.dat"; return }
                try data.write(to: ctyURL, options: .atomic)
                loadCty()
            } catch { ctyStatus = "Download failed: \(error.localizedDescription)" }
        }
    }

    func updateFcc() {
        guard !fccBusy else { return }
        fccBusy = true; fccStatus = "Downloading the FCC amateur file (about 170 MB)…"
        let dest = fccURL
        Task { @MainActor in
            defer { fccBusy = false }
            do {
                let (zip, resp) = try await URLSession.shared.download(from: FccDatabase.url)
                guard (resp as? HTTPURLResponse)?.statusCode == 200 else { fccStatus = "Download failed"; return }
                let work = FileManager.default.temporaryDirectory.appendingPathComponent("bierwave-fcc-\(UUID().uuidString)")
                try FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
                let zipURL = work.appendingPathComponent("l_amat.zip")
                try FileManager.default.moveItem(at: zip, to: zipURL)
                fccStatus = "Unpacking…"
                let n: Int = try await Task.detached(priority: .utility) {
                    let p = Process()
                    p.executableURL = URL(fileURLWithPath: "/usr/bin/unzip")
                    p.arguments = ["-o", "-q", zipURL.path, "EN.dat", "HD.dat", "AM.dat", "-d", work.path]
                    try p.run(); p.waitUntilExit()
                    guard p.terminationStatus == 0 else { throw NSError(domain: "FCC", code: 3, userInfo: [NSLocalizedDescriptionKey: "Couldn't unpack the FCC file"]) }
                    defer { try? FileManager.default.removeItem(at: work) }
                    return try FccDatabase.build(from: work, into: dest) { s in DispatchQueue.main.async { self.fccStatus = s } }
                }.value
                fcc = nil
                fcc = FccDatabase(path: dest)
                describeFcc()
                e?.lookups = [:]
                e?.flash("FCC database ready: \(n.formatted()) licences")
            } catch { fccStatus = "Failed: \(error.localizedDescription)" }
        }
    }

    // MARK: audio: recording, transcription, CW

    func toggleRecording() {
        if let r = recorder {
            r.finish(); recorder = nil
            e?.flash("Saved \(r.url.lastPathComponent)")
        } else {
            let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd HHmm'Z'"; f.timeZone = TimeZone(identifier: "UTC")
            let mhz = String(format: "%.3f", Double(e?.dial ?? 0) / 1e6)
            let label = call.isEmpty ? "" : " \(call)"
            let url = Self.recordingsDir.appendingPathComponent("\(f.string(from: Date())) \(mhz) MHz \(e?.status?.radioMode ?? "")\(label).wav")
            do { recorder = try WavRecorder(url: url); recordSeconds = 0 } catch { e?.flash("Can't record: \(error.localizedDescription)") }
        }
        e?.applyMonitor()
    }
    func toggleTranscription() {
        transcribing.toggle()
        if transcribing { transcriptStatus = "Starting…"; transcriber.start() } else { transcriber.stop(); transcriptStatus = ""; finishPartial() }
        e?.applyMonitor()
    }
    func toggleCW() {
        cwOn.toggle()
        applyCW()
        if !cwOn { cwLocked = false }
    }
    func applyCW() {
        guard let e = e, e.running else { return }
        e.send(cwOn ? "CW \(cwTone == 0 ? "auto" : String(cwTone))" : "CW 0")
    }
    /// The engine (re)started: it forgets the CW decoder.
    func engineStarted() { if cwOn { applyCW() } }
    func engineStopped() {
        if let r = recorder { r.finish(); recorder = nil }
        cwLocked = false
    }

    /// Receive audio from the engine (unsigned 8-bit, ~7812 Hz).
    func audio(_ bytes: [UInt8]) {
        if let r = recorder { r.append(bytes); recordSeconds = r.seconds }
        if transcribing { transcriber.feed(bytes) }
    }

    func cw(_ m: CwMsg) {
        cwWpm = m.wpm; cwHz = m.hz; cwLocked = m.locked
        guard !m.text.isEmpty else { return }
        cwText += m.text
        if cwText.count > 4000 { cwText = String(cwText.suffix(3000)) }
        for c in Phonetics.candidates(in: String(cwText.suffix(200))) { offer(c) }
    }

    private func heard(_ text: String, final: Bool) {
        partial = text
        for c in Phonetics.candidates(in: text) { offer(c) }
        if final { finishPartial() }
    }
    private func finishPartial() {
        let t = partial.trimmingCharacters(in: .whitespacesAndNewlines)
        partial = ""
        guard !t.isEmpty else { return }
        let line = TranscriptLine(time: Date(), dialHz: e?.dial ?? 0, text: t)
        transcript.append(line)
        if transcript.count > 2000 { transcript.removeFirst(transcript.count - 2000) }
        // Kept on this Mac as plain text, one file per UTC day.
        let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd"; f.timeZone = TimeZone(identifier: "UTC")
        let url = transcriptDir.appendingPathComponent("\(f.string(from: line.time)).txt")
        let entry = "\(StatusBar.utcTime.string(from: line.time))Z \(String(format: "%.3f", Double(line.dialHz) / 1e6)) MHz  \(t)\n"
        if let h = try? FileHandle(forWritingTo: url) { h.seekToEndOfFile(); h.write(Data(entry.utf8)); try? h.close() }
        else { try? Data(entry.utf8).write(to: url) }
    }
    var filteredTranscript: [TranscriptLine] {
        let s = transcriptSearch.trimmingCharacters(in: .whitespaces).lowercased()
        return s.isEmpty ? transcript : transcript.filter { $0.text.lowercased().contains(s) }
    }
    func openTranscripts() { NSWorkspace.shared.open(transcriptDir) }
    func openRecordings() { NSWorkspace.shared.open(Self.recordingsDir) }

    private func offer(_ c: Phonetics.Candidate) {
        guard !dismissed.contains(c.call), c.call != e?.myCall.uppercased(), !candidates.contains(where: { $0.call == c.call }) else { return }
        candidates.insert(c, at: 0)
        if candidates.count > 6 { candidates.removeLast() }
        e?.lookup(c.call)
    }
}

struct CwMsg: Decodable { var text: String; var hz: Double; var wpm: Double; var locked: Bool }
