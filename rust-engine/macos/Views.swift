import SwiftUI
import AppKit
import MapKit

// MARK: - Theme and building blocks

enum Theme {
    static let bg = Color(red: 0.03, green: 0.045, blue: 0.08)
    static let panel = Color(red: 0.055, green: 0.08, blue: 0.135)
    static let inset = Color(red: 0.03, green: 0.05, blue: 0.09)
    static let border = Color.white.opacity(0.09)
    static let text2 = Color.white.opacity(0.6)
    static let text3 = Color.white.opacity(0.4)
    static let blue = Color(red: 0.16, green: 0.47, blue: 1.0)
    static let green = Color(red: 0.22, green: 0.86, blue: 0.38)
    static let amber = Color(red: 1.0, green: 0.72, blue: 0.18)
    static let red = Color(red: 1.0, green: 0.3, blue: 0.3)
    static let cyan = Color(red: 0.45, green: 0.88, blue: 1.0)
    static let purple = Color(red: 0.62, green: 0.4, blue: 1.0)
    static let mono = Font.system(size: 12, design: .monospaced)
}

struct Panel<Content: View>: View {
    let title: String
    var icon: String? = nil
    var iconColor: Color = Theme.text2
    var accessory: AnyView? = nil
    @ViewBuilder var content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !title.isEmpty {
                HStack(spacing: 7) {
                    if let icon = icon { Image(systemName: icon).foregroundStyle(iconColor) }
                    Text(title).font(.system(size: 13.5, weight: .semibold))
                    Spacer(minLength: 4)
                    if let a = accessory { a }
                }
            }
            content
        }
        .padding(11)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.border))
    }
}

struct Dot: View {
    let color: Color
    var size: CGFloat = 8
    var body: some View { Circle().fill(color).frame(width: size, height: size).shadow(color: color.opacity(0.6), radius: 3) }
}

struct Pill: View {
    let text: String
    let color: Color
    var filled = false
    var body: some View {
        HStack(spacing: 5) {
            if !filled { Dot(color: color, size: 6) }
            Text(text).font(.system(size: 11.5, weight: .semibold))
        }
        .padding(.horizontal, 8).padding(.vertical, 3)
        .foregroundStyle(filled ? Color.black : color)
        .background(Capsule().fill(filled ? color : color.opacity(0.12)))
        .overlay(Capsule().stroke(color.opacity(filled ? 0 : 0.45)))
    }
}

struct Check: View {
    let ok: Bool?
    let text: String
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: ok == true ? "checkmark.circle.fill" : (ok == false ? "exclamationmark.circle.fill" : "circle.dashed"))
                .foregroundStyle(ok == true ? Theme.green : (ok == false ? Theme.amber : Theme.text3))
            Text(text).font(.system(size: 12)).lineLimit(1)
        }
    }
}

struct LabeledSlider: View {
    let label: String
    @Binding var value: Double
    let range: ClosedRange<Double>
    var step: Double? = nil
    let format: (Double) -> String
    var body: some View {
        HStack(spacing: 6) {
            Text(label).font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 64, alignment: .leading)
            if let s = step { Slider(value: $value, in: range, step: s).controlSize(.mini) } else { Slider(value: $value, in: range).controlSize(.mini) }
            Text(format(value)).font(.system(size: 11).monospacedDigit()).frame(width: 50, alignment: .trailing)
        }
    }
}

/// Small line chart of recent values.
struct Sparkline: View {
    let values: [Double]
    var color: Color = Theme.green
    var body: some View {
        Canvas { ctx, size in
            guard values.count > 1, let lo = values.min(), let hi = values.max() else { return }
            let span = max(hi - lo, 1e-9)
            var p = Path()
            for (i, v) in values.enumerated() {
                let pt = CGPoint(x: size.width * Double(i) / Double(values.count - 1), y: size.height * (1 - (v - lo) / span) * 0.85 + size.height * 0.075)
                if i == 0 { p.move(to: pt) } else { p.addLine(to: pt) }
            }
            ctx.stroke(p, with: .color(color), lineWidth: 1.3)
        }
    }
}

/// Segmented LED-style level meter, -60..0 dBFS.
struct LevelMeter: View {
    let dbfs: Double?
    var segments = 34
    var body: some View {
        GeometryReader { g in
            let lit = dbfs.map { Int(((max(-60, min(0, $0)) + 60) / 60) * Double(segments)) } ?? 0
            HStack(spacing: 1.5) {
                ForEach(0..<segments, id: \.self) { i in
                    let frac = Double(i) / Double(segments)
                    let base = frac > 0.88 ? Theme.red : (frac > 0.72 ? Theme.amber : Theme.green)
                    RoundedRectangle(cornerRadius: 1).fill(i < lit ? base : base.opacity(0.13))
                }
            }
            .frame(width: g.size.width, height: g.size.height)
        }
    }
}

// MARK: - Top bar, status bar, banners

struct TopBar: View {
    @ObservedObject var e: Engine
    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "antenna.radiowaves.left.and.right").font(.system(size: 26, weight: .semibold))
                .foregroundStyle(LinearGradient(colors: [Theme.cyan, Theme.blue], startPoint: .top, endPoint: .bottom))
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("truSDX Digital Radio Engine v\(String(Engine.version.prefix(3)))").font(.system(size: 17, weight: .bold))
                    Text("Rust").font(.system(size: 10.5, weight: .bold)).padding(.horizontal, 6).padding(.vertical, 1.5)
                        .background(RoundedRectangle(cornerRadius: 4).fill(Color(red: 0.87, green: 0.33, blue: 0.13))).foregroundStyle(.white)
                }
                Text("TCI/CAT engine for (tr)uSDX · Receive / Transmit · FT8 · WSJT-X · JS8Call · WSPR")
                    .font(.system(size: 11)).foregroundStyle(Theme.text2)
            }
            .fixedSize()
            Spacer(minLength: 10)
            HStack(spacing: 4) {
                ForEach(Tab.allCases) { t in
                    Button { e.tab = t } label: {
                        VStack(spacing: 4) {
                            Image(systemName: t.icon).font(.system(size: 17))
                            Text(t.rawValue).font(.system(size: 12, weight: .medium))
                        }
                        .frame(width: 86, height: 50)
                        .foregroundStyle(e.tab == t ? Color.white : Theme.text2)
                        .background(RoundedRectangle(cornerRadius: 8).fill(e.tab == t ? Theme.blue.opacity(0.28) : Color.clear))
                        .overlay(RoundedRectangle(cornerRadius: 8).stroke(e.tab == t ? Theme.blue.opacity(0.8) : Color.clear))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            Spacer(minLength: 10)
            connection
            Text("(tr)uSDX nG").font(.system(size: 12)).foregroundStyle(Theme.text2)
            Button { e.running ? e.stop() : e.start() } label: {
                Label(e.running ? "Stop" : "Start", systemImage: e.running ? "stop.fill" : "play.fill").frame(width: 66)
            }
            .buttonStyle(.borderedProminent).tint(e.running ? Color.gray.opacity(0.5) : Theme.blue)
            .disabled(e.phase == .stopping)
            .keyboardShortcut("r", modifiers: .command)
        }
        .padding(.leading, 84).padding(.trailing, 14)
        .frame(height: 64)
    }
    @ViewBuilder var connection: some View {
        switch e.phase {
        case .stopped: Pill(text: "Stopped", color: Theme.text2)
        case .starting: Pill(text: "Starting…", color: Theme.amber)
        case .stopping: Pill(text: "Stopping…", color: Theme.amber)
        case .running:
            if e.transmitting { Pill(text: "TRANSMITTING", color: Theme.red, filled: true) }
            else if e.stale { Pill(text: "No status", color: Theme.amber) }
            else if e.receiving { Pill(text: e.status?.simulated == true ? "Simulated" : "Connected", color: Theme.green) }
            else { Pill(text: "No audio", color: Theme.amber) }
        }
    }
}

/// Shown only when something needs attention: transmit armed or active, a lockout, or lost status.
struct AlertStrip: View {
    @ObservedObject var e: Engine
    var body: some View {
        if let c = content {
            let color = c.2
            HStack(spacing: 8) {
                Image(systemName: c.0)
                Text(c.1).font(.system(size: 12, weight: .medium))
                Spacer()
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .foregroundStyle(color)
            .background(RoundedRectangle(cornerRadius: 8).fill(color.opacity(0.13)))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(color.opacity(0.5)))
        }
    }
    var content: (String, String, Color)? {
        if e.phase == .running {
            if e.txState == "TxUncertain" { return ("exclamationmark.octagon.fill", "Transmit state uncertain. Check the radio now and switch it off if it is still transmitting.", Theme.red) }
            if e.transmitting { return ("dot.radiowaves.up.forward", "TRANSMITTING at \(e.dial) Hz · HALT TX stops it", Theme.red) }
            if e.lockedOut { return ("lock.fill", "Transmit locked out after a safety trip (\(e.status?.txFault ?? "fault")). Check the radio, then restart the engine (Transmit tab).", Theme.red) }
            if e.stale { return ("questionmark.circle.fill", "No status from the engine for over 4 seconds. Check the radio.", Theme.amber) }
        }
        switch e.policy {
        case "any_frequency": return ("exclamationmark.triangle.fill", "Transmit enabled on ANY frequency: no band or segment checks. You are responsible for every emission. Limit \(e.maxTx) s.", Theme.red)
        case "receive_only": return nil
        default: return ("checkmark.shield.fill", "Transmit armed: Amateur Extra data segments only, \(e.maxTx) s limit. A safety trip locks transmit until restart. Not a hardware interlock.", Theme.amber)
        }
    }
}

struct StatusBar: View {
    @ObservedObject var e: Engine
    var body: some View {
        HStack(spacing: 18) {
            HStack(spacing: 6) {
                Dot(color: e.receiving ? Theme.green : (e.running ? Theme.amber : Theme.text3))
                Text(radioText).font(.system(size: 12, weight: .semibold)).foregroundStyle(e.receiving ? Theme.green : Theme.text2)
                Text(e.simulate ? "simulated" : (e.port.isEmpty ? "no device" : e.port)).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2)
            }
            item(e.status?.client == true, "TCI: " + (e.status?.client == true ? "client connected" : "listening :\(e.status?.tciPort ?? e.listenPort)"))
            item(e.status?.radioDialHz != nil, "CAT: TS-480 (nG)")
            item(e.status.map { $0.fresh && $0.observedHz != nil }, "Audio: 48 kHz " + (e.status?.observedHz != nil ? "(locked)" : "(waiting)"))
            item(e.wsjtxLive, "WSJT-X: " + (e.wsjtxLive ? (e.wsjtxVersion.isEmpty ? "heard" : "v\(e.wsjtxVersion)") : (e.wsjtxEnabled ? "waiting" : "off")))
            item(e.status != nil, "Drift: " + (e.status.map { String(format: "%+d ppm", $0.rateTrimPpm) } ?? "—"))
            Spacer()
            Text(String(format: "RX: %.1f kB/s", e.rxBps / 1000)).font(.system(size: 12).monospacedDigit())
            Text(String(format: "TX: %.0f B/s", e.txBps)).font(.system(size: 12).monospacedDigit()).foregroundStyle(e.txBps > 0 ? Theme.red : Color.white)
            Sparkline(values: e.queueHistory, color: Theme.green).frame(width: 90, height: 16)
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                Text(Self.utc.string(from: ctx.date) + " UTC").font(.system(size: 12).monospacedDigit())
            }
        }
        .padding(.horizontal, 16)
        .frame(height: 30)
        .background(Theme.panel.opacity(0.7))
        .overlay(Rectangle().fill(Theme.border).frame(height: 1), alignment: .top)
    }
    var radioText: String {
        if e.phase != .running { return e.phase == .stopped ? "Engine stopped" : "Engine starting" }
        return e.status?.simulated == true ? "Simulated (tr)uSDX" : ((e.status?.connected ?? false) ? "(tr)uSDX Connected" : "(tr)uSDX not connected")
    }
    func item(_ ok: Bool?, _ text: String) -> some View {
        HStack(spacing: 6) {
            Dot(color: ok == true ? Theme.green : (ok == false ? Theme.amber : Theme.text3), size: 7)
            Text(text).font(.system(size: 12)).lineLimit(1)
        }
    }
    static let utc: DateFormatter = { let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd HH:mm:ss"; f.timeZone = TimeZone(identifier: "UTC"); return f }()
}

// MARK: - Radio row 1

struct FrequencyCard: View {
    @ObservedObject var e: Engine
    @State private var editing = false
    @State private var entry = ""
    @State private var step: UInt64 = 100
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Button { entry = String(format: "%.6f", Double(e.dial) / 1e6); editing = true } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(mhz).font(.system(size: 38, weight: .medium, design: .rounded).monospacedDigit())
                        Text(hz).font(.system(size: 30, weight: .regular, design: .rounded).monospacedDigit()).foregroundStyle(Color.white.opacity(0.85))
                        Text("MHz").font(.system(size: 18, weight: .medium)).foregroundStyle(Theme.text2)
                    }
                    .foregroundStyle(e.transmitting ? Theme.red : Color.white)
                }
                .buttonStyle(.plain)
                .help("Click to type a frequency")
                .popover(isPresented: $editing) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Tune to (MHz)").font(.headline)
                        TextField("14.074000", text: $entry).frame(width: 160).onSubmit(apply)
                        HStack { Spacer(); Button("Cancel") { editing = false }; Button("Tune", action: apply).keyboardShortcut(.defaultAction) }
                    }
                    .padding(14)
                }
                Spacer(minLength: 0)
                VStack(spacing: 2) {
                    Button { e.tune(e.dial + step) } label: { Image(systemName: "chevron.up").frame(width: 22, height: 16) }
                    Button { e.tune(e.dial > step ? e.dial - step : e.dial) } label: { Image(systemName: "chevron.down").frame(width: 22, height: 16) }
                }
                .buttonStyle(.bordered).controlSize(.small)
                .disabled(e.transmitting)
            }
            .padding(.horizontal, 12).padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset))
            HStack {
                Text(Band.of(e.dial)?.label ?? "Out of band").font(.system(size: 12.5))
                Spacer()
                Picker("", selection: $step) {
                    Text("10 Hz").tag(UInt64(10)); Text("100 Hz").tag(UInt64(100)); Text("1 kHz").tag(UInt64(1000)); Text("10 kHz").tag(UInt64(10000))
                }
                .labelsHidden().frame(width: 84).controlSize(.small)
                .help("Tuning step")
                Text("USB").font(.system(size: 12.5, weight: .semibold))
                    .help("The engine assumes upper sideband, as the digital modes use")
            }
            .padding(.horizontal, 12).padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset))
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.border))
    }
    var mhz: String { let d = e.dial; return String(format: "%llu.%03llu", d / 1_000_000, (d / 1000) % 1000) }
    var hz: String { String(format: "%03llu", e.dial % 1000) }
    func apply() {
        editing = false
        let t = entry.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
        guard let v = Double(t) else { e.flash("Not a frequency"); return }
        e.tune(UInt64((v < 100 ? v * 1e6 : (v < 100_000 ? v * 1e3 : v)).rounded()))
    }
}

struct SignalCard: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "Signal") {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    GeometryReader { g in
                        let v = min(60, max(0, e.signalOverNoise?.peak ?? 0))
                        ZStack(alignment: .leading) {
                            Capsule().fill(Theme.inset)
                            Capsule().fill(LinearGradient(colors: [Theme.green, Color(red: 0.6, green: 1, blue: 0.3), Theme.amber], startPoint: .leading, endPoint: .trailing))
                                .frame(width: max(6, g.size.width * v / 60))
                        }
                    }
                    .frame(height: 13)
                    HStack {
                        ForEach([0, 10, 20, 30, 40, 50, 60], id: \.self) { t in
                            Text("\(t)").font(.system(size: 10).monospacedDigit()).foregroundStyle(Theme.text2)
                            if t < 60 { Spacer(minLength: 0) }
                        }
                    }
                    Text("Strongest signal, dB above the noise floor (from receive audio)").font(.system(size: 10)).foregroundStyle(Theme.text3).lineLimit(1)
                }
                VStack(spacing: 2) {
                    Text("Peak").font(.system(size: 11)).foregroundStyle(Theme.text2)
                    Text(e.signalOverNoise.map { String(format: "+%.1f dB", $0.peak) } ?? "—")
                        .font(.system(size: 18, weight: .semibold).monospacedDigit()).foregroundStyle(Theme.green)
                    Text(e.signalOverNoise.map { String(format: "floor %.0f dBFS", $0.floor) } ?? "")
                        .font(.system(size: 9.5)).foregroundStyle(Theme.text3)
                }
                .frame(width: 92, height: 62)
                .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset))
            }
        }
    }
}

struct AudioTimingCard: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "Audio & Timing") {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 5) {
                    row(e.status != nil, "Sample rate: ", "48,000 Hz (TCI)")
                    row(e.status?.observedHz != nil, "Radio clock: ", clock)
                    row(bufferOK, "Buffer: ", buffer)
                }
                Sparkline(values: e.queueHistory, color: Theme.green)
                    .frame(maxWidth: 150, maxHeight: 48)
                    .padding(4)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
                    .help("TCI audio buffer over the last 90 s")
            }
        }
    }
    func row(_ ok: Bool?, _ k: String, _ v: String) -> some View {
        HStack(spacing: 6) {
            Dot(color: ok == true ? Theme.green : (ok == false ? Theme.amber : Theme.text3), size: 7)
            Text(k).font(.system(size: 12)).foregroundColor(Theme.text2) + Text(v).font(.system(size: 12).monospacedDigit())
        }
        .lineLimit(1)
    }
    var clock: String {
        guard let hz = e.status?.observedHz else { return e.running ? "measuring…" : "—" }
        return String(format: "%.1f Hz (%+.3f%%)", hz, (hz / 7812.5 - 1) * 100)
    }
    var bufferOK: Bool? { e.status.map { $0.dropped == 0 && $0.missing == 0 } }
    var buffer: String {
        guard let s = e.status else { return "—" }
        if !s.streaming { return "idle (no TCI stream)" }
        return "\(s.queue / 48) ms " + (s.dropped == 0 && s.missing == 0 ? "(stable)" : "(\(s.dropped + s.missing) lost)")
    }
}

struct HealthCard: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "System Health") {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 4) {
                    Check(ok: e.status.map { $0.client }, text: "TCI: " + (e.status?.client == true ? "client connected" : "listening :\(e.status?.tciPort ?? e.listenPort)"))
                    Check(ok: e.status.map { $0.radioDialHz != nil }, text: "CAT: " + (e.status?.radioDialHz != nil ? "ready (TS-480 / nG)" : "waiting"))
                    Check(ok: e.status.map { $0.fresh && $0.observedHz != nil }, text: "Audio: " + (e.status?.observedHz != nil ? "locked" : (e.status?.fresh == true ? "measuring" : "no audio")))
                    Check(ok: e.status.map { _ in !e.lockedOut }, text: "Safety: " + safety)
                }
                Spacer(minLength: 0)
                VStack(alignment: .trailing, spacing: 5) {
                    metric("CPU", e.cpu.map { String(format: "%.1f%%", $0) } ?? "—")
                    metric("Mem", e.memMB.map { String(format: "%.0f MB", $0) } ?? "—")
                    metric("Up", e.status.map { duration($0.uptimeS) } ?? "—")
                }
            }
        }
    }
    var safety: String {
        if e.lockedOut { return "LOCKED OUT" }
        switch e.policy { case "receive_only": return "receive only"; case "any_frequency": return "armed · any freq"; default: return "armed · segments" }
    }
    func metric(_ k: String, _ v: String) -> some View {
        HStack(spacing: 6) {
            Text(k).font(.system(size: 11)).foregroundStyle(Theme.text2)
            Text(v).font(.system(size: 11.5).monospacedDigit()).frame(width: 62, alignment: .trailing)
                .padding(.horizontal, 5).padding(.vertical, 2).background(RoundedRectangle(cornerRadius: 4).fill(Theme.inset))
        }
    }
    func duration(_ s: Double) -> String { let t = Int(s); return t >= 3600 ? String(format: "%dh%02dm", t / 3600, (t / 60) % 60) : String(format: "%dm%02ds", t / 60, t % 60) }
}

// MARK: - Spectrum and waterfall

struct SpectrumWaterfall: View {
    @ObservedObject var e: Engine
    var spectrumHeight: CGFloat = 120
    static let gutter: CGFloat = 62
    var body: some View {
        VStack(spacing: 0) {
            SpectrumCanvas(e: e).frame(height: spectrumHeight)
            FrequencyAxis(dial: e.dial).frame(height: 18).padding(.leading, Self.gutter)
            HStack(spacing: 0) {
                TimeGutter(times: e.rowTimes).frame(width: Self.gutter)
                ZStack {
                    Rectangle().fill(Color(red: 0.02, green: 0.03, blue: 0.12))
                    if let img = e.waterfall {
                        Image(decorative: img, scale: 1).resizable().interpolation(.medium)
                    } else {
                        Text(e.running ? "Waiting for receive audio…" : "Start the engine to see the band").foregroundStyle(Theme.text2)
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: 4))
            }
        }
        .padding(8)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.inset))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.border))
    }
}

struct SpectrumCanvas: View {
    @ObservedObject var e: Engine
    var body: some View {
        let trace = e.trace, peak = e.peak, lv = e.levels
        let tags = e.signalLabels ? labels() : []
        let rx = e.wsjtxLive ? e.wsjtx?.rxDf : nil
        let tx = e.wsjtxLive ? e.wsjtx?.txDf : nil
        Canvas { ctx, size in
            let g = SpectrumWaterfall.gutter
            let w = size.width - g, h = size.height
            let top: CGFloat = 22
            func x(_ hz: Double) -> CGFloat { g + w * hz / Engine.spanHz }
            func y(_ db: Double) -> CGFloat { top + (h - top) * (1 - (db - lv.lo) / max(1, lv.hi - lv.lo)) }
            // grid and dB scale
            var db = ceil(lv.lo / 20) * 20
            while db <= lv.hi {
                let yy = y(db)
                ctx.stroke(Path { p in p.move(to: CGPoint(x: g, y: yy)); p.addLine(to: CGPoint(x: size.width, y: yy)) }, with: .color(.white.opacity(0.07)), lineWidth: 1)
                ctx.draw(Text(String(format: "%.0f dB", db)).font(.system(size: 10).monospacedDigit()).foregroundColor(.white.opacity(0.6)), at: CGPoint(x: g - 6, y: yy), anchor: .trailing)
                db += 20
            }
            var f = 500.0
            while f < Engine.spanHz {
                ctx.stroke(Path { p in p.move(to: CGPoint(x: x(f), y: top)); p.addLine(to: CGPoint(x: x(f), y: h)) }, with: .color(.white.opacity(0.05)), lineWidth: 1)
                f += 500
            }
            // WSJT-X receive (green) and transmit (red) offsets, one FT8 signal wide
            if let rx = rx {
                ctx.fill(Path(CGRect(x: x(Double(rx)), y: top, width: max(2, x(Double(rx) + 50) - x(Double(rx))), height: h - top)), with: .color(Theme.green.opacity(0.22)))
            }
            if let tx = tx {
                ctx.stroke(Path { p in p.move(to: CGPoint(x: x(Double(tx)), y: top)); p.addLine(to: CGPoint(x: x(Double(tx)), y: h)) }, with: .color(Theme.red.opacity(0.8)), style: StrokeStyle(lineWidth: 1, dash: [3, 3]))
            }
            guard trace.count > 1 else { return }
            var line = Path()
            for (i, v) in trace.enumerated() {
                let pt = CGPoint(x: g + w * Double(i) / Double(trace.count - 1), y: min(h, max(top, y(v))))
                if i == 0 { line.move(to: pt) } else { line.addLine(to: pt) }
            }
            var fill = line
            fill.addLine(to: CGPoint(x: size.width, y: h)); fill.addLine(to: CGPoint(x: g, y: h)); fill.closeSubpath()
            ctx.fill(fill, with: .linearGradient(Gradient(colors: [Theme.blue.opacity(0.55), Theme.blue.opacity(0.05)]), startPoint: CGPoint(x: 0, y: top), endPoint: CGPoint(x: 0, y: h)))
            ctx.stroke(line, with: .color(Color(red: 0.75, green: 0.9, blue: 1)), lineWidth: 1.1)
            if peak.count == trace.count {
                var pk = Path()
                for (i, v) in peak.enumerated() {
                    let pt = CGPoint(x: g + w * Double(i) / Double(peak.count - 1), y: min(h, max(top, y(v))))
                    if i == 0 { pk.move(to: pt) } else { pk.addLine(to: pt) }
                }
                ctx.stroke(pk, with: .color(Theme.amber.opacity(0.7)), lineWidth: 0.8)
            }
            // decode tags: callsign at the signal's audio offset
            var used: [ClosedRange<CGFloat>] = []   // one row of labels keeps the trace readable
            for t in tags {
                let cx = x(Double(t.df) + 25)
                guard cx > g, cx < size.width else { continue }
                let width = CGFloat(t.text.count) * 6.6 + 12
                let r = (cx - width / 2)...(cx + width / 2)
                if used.contains(where: { $0.overlaps(r) }) { continue }
                used.append(r)
                let ty: CGFloat = 9
                ctx.stroke(Path { p in p.move(to: CGPoint(x: cx, y: ty + 8)); p.addLine(to: CGPoint(x: cx, y: h)) }, with: .color(t.color.opacity(0.55)), lineWidth: 1)
                let rect = CGRect(x: cx - width / 2, y: ty - 8, width: width, height: 16)
                ctx.fill(Path(roundedRect: rect, cornerRadius: 4), with: .color(t.color.opacity(0.9)))
                ctx.draw(Text(t.text).font(.system(size: 10.5, weight: .bold)).foregroundColor(.white), at: CGPoint(x: cx, y: ty))
            }
        }
    }
    struct Tag { let df: Int; let text: String; let color: Color }
    func labels() -> [Tag] {
        let cutoff = Date().addingTimeInterval(-e.period * 2 - 3)
        var seen = Set<String>(); var out: [Tag] = []
        for d in e.decodes.reversed() where d.received > cutoff {
            guard let s = d.sender, !seen.contains(s.call) else { continue }
            seen.insert(s.call)
            let color = d.addressedTo(e.myCall) ? Theme.red : (d.isCQ ? Color(red: 0.1, green: 0.6, blue: 0.25) : Color(red: 0.2, green: 0.35, blue: 0.75))
            out.append(Tag(df: d.df, text: s.call, color: color))
        }
        return out.sorted { $0.text.count > $1.text.count }
    }
}

struct FrequencyAxis: View {
    let dial: UInt64
    var body: some View {
        GeometryReader { g in
            ForEach(Array(stride(from: 0, through: 3500, by: 500)), id: \.self) { f in
                let x = g.size.width * Double(f) / Engine.spanHz
                Text(String(format: "%.4f", Double(dial + UInt64(f)) / 1e6))
                    .font(.system(size: 10.5, weight: f == 0 ? .bold : .regular).monospacedDigit())
                    .foregroundStyle(f == 0 ? Color.white : Theme.text2)
                    .padding(.horizontal, f == 0 ? 5 : 0).padding(.vertical, 1)
                    .background(RoundedRectangle(cornerRadius: 4).fill(f == 0 ? Theme.blue : Color.clear))
                    .position(x: f == 0 ? 30 : x, y: 9)
            }
        }
        .help("Dial (blue) and the frequencies above it; the radio sends 0–3.9 kHz of upper-sideband audio")
    }
}

struct TimeGutter: View {
    let times: [Date]
    var body: some View {
        Canvas { ctx, size in
            guard !times.isEmpty else { return }
            let rowH = size.height / Double(Engine.rowsShown)
            let every = max(1, Int((42 / rowH).rounded(.up)))
            for i in stride(from: 0, to: times.count, by: every) {
                let y = (Double(i) + 0.5) * rowH
                guard y > 6, y < size.height - 6 else { continue }
                ctx.draw(Text(StatusBar.utcTime.string(from: times[i])).font(.system(size: 10).monospacedDigit()).foregroundColor(.white.opacity(0.6)),
                         at: CGPoint(x: size.width - 6, y: y), anchor: .trailing)
            }
        }
    }
}

extension StatusBar {
    static let utcTime: DateFormatter = { let f = DateFormatter(); f.dateFormat = "HH:mm:ss"; f.timeZone = TimeZone(identifier: "UTC"); return f }()
}

struct DisplayControls: View {
    @ObservedObject var e: Engine
    var body: some View {
        VStack(spacing: 10) {
            Panel(title: "Spectrum", icon: "waveform.path", iconColor: Theme.cyan) {
                LabeledSlider(label: "Range", value: $e.specRange, range: 40...120, step: 10) { String(format: "%.0f dB", $0) }
                LabeledSlider(label: "Ref level", value: $e.specRef, range: -100...0, step: 5) { String(format: "%.0f dBFS", $0) }
                    .disabled(e.autoScale).opacity(e.autoScale ? 0.45 : 1)
                LabeledSlider(label: "Average", value: $e.averaging, range: 0...0.95) { $0 < 0.05 ? "Off" : ($0 < 0.5 ? "Fast" : ($0 < 0.8 ? "Medium" : "Slow")) }
                LabeledSlider(label: "Smoothing", value: $e.smoothing, range: 1...9, step: 2) { $0 < 1.5 ? "Off" : String(format: "%.0f bins", $0) }
                HStack {
                    Toggle("Auto scale", isOn: $e.autoScale)
                    Toggle("Peak hold", isOn: $e.peakHold)
                }
                .toggleStyle(.checkbox).font(.system(size: 11.5))
                Toggle("Signal labels (WSJT-X decodes)", isOn: $e.signalLabels).toggleStyle(.checkbox).font(.system(size: 11.5))
            }
            .fixedSize(horizontal: false, vertical: true)
            Panel(title: "Waterfall", icon: "square.stack.3d.down.forward", iconColor: Theme.cyan) {
                RoundedRectangle(cornerRadius: 4).fill(LinearGradient(gradient: Engine.gradient(e.palette), startPoint: .leading, endPoint: .trailing)).frame(height: 12)
                HStack {
                    Text("Palette").font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 64, alignment: .leading)
                    Picker("", selection: $e.palette) { ForEach(0..<Engine.paletteNames.count, id: \.self) { Text(Engine.paletteNames[$0]).tag($0) } }
                        .labelsHidden().controlSize(.small)
                }
                HStack {
                    Text("Speed").font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 64, alignment: .leading)
                    Picker("", selection: $e.speed) { Text("Fast (1 min)").tag(0); Text("Normal (3 min)").tag(1); Text("Slow (6 min)").tag(2) }
                        .labelsHidden().controlSize(.small)
                }
                LabeledSlider(label: "Contrast", value: $e.contrast, range: 0.5...2.5) { String(format: "%.0f%%", $0 * 100) }
                LabeledSlider(label: "Brightness", value: $e.brightness, range: -0.4...0.4) { String(format: "%+.0f%%", $0 * 100) }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
    }
}

// MARK: - Decodes, timing, map, band activity

struct DecodePanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "Decode (\(e.currentMode))", icon: e.wsjtxLive ? "checkmark.circle.fill" : "circle.dashed", iconColor: e.wsjtxLive ? Theme.green : Theme.text3,
              accessory: AnyView(header)) {
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    col("UTC", 64); col("dB", 36, .trailing); col("DT", 38, .trailing); col("Freq", 48, .trailing)
                    Text("Message").frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 14)
                }
                .font(.system(size: 11)).foregroundStyle(Theme.text2).padding(.vertical, 3)
                Divider().overlay(Theme.border)
                if e.decodes.isEmpty {
                    Text(e.wsjtxEnabled ? "Waiting for WSJT-X decodes on UDP :\(e.wsjtxPort).\nIn WSJT-X: Settings → Reporting → UDP Server 127.0.0.1 port \(e.wsjtxPort), and enable Accept UDP requests."
                         : "WSJT-X UDP is off (Settings).")
                        .font(.system(size: 11.5)).foregroundStyle(Theme.text2).padding(.top, 10).frame(maxWidth: .infinity, alignment: .leading)
                    Spacer(minLength: 0)
                } else {
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(spacing: 0) {
                                ForEach(e.decodes) { d in row(d).id(d.id) }
                            }
                        }
                        .onAppear { if let l = e.decodes.last { proxy.scrollTo(l.id, anchor: .bottom) } }
                        .onChange(of: e.decodes.last?.id) { id in if let id = id { proxy.scrollTo(id, anchor: .bottom) } }
                    }
                }
            }
        }
    }
    var header: some View {
        TimelineView(.periodic(from: .now, by: 0.5)) { ctx in
            let p = e.period
            let left = p - ctx.date.timeIntervalSince1970.truncatingRemainder(dividingBy: p)
            let cutoff = ctx.date.addingTimeInterval(-p - 2)
            let recent = e.decodes.filter { $0.received > cutoff }.count
            HStack(spacing: 12) {
                Text(String(format: "%.1f s", left)).foregroundStyle(Theme.green)
                Text("\(recent) this cycle").foregroundStyle(Theme.text2)
                Text(String(format: "%.1f%% lost", e.audioLossPercent)).foregroundStyle(e.audioLossPercent > 0.5 ? Theme.amber : Theme.text2)
            }
            .font(.system(size: 11.5).monospacedDigit())
        }
    }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
    func row(_ d: Decode) -> some View {
        let mine = d.addressedTo(e.myCall)
        let bg: Color = mine ? Theme.red.opacity(0.25) : (d.isCQ ? Theme.green.opacity(0.14) : Color.clear)
        return HStack(spacing: 0) {
            Text(d.utc).frame(width: 64, alignment: .leading)
            Text("\(d.snr)").frame(width: 36, alignment: .trailing)
            Text(String(format: "%.1f", d.dt)).frame(width: 38, alignment: .trailing)
            Text("\(d.df)").frame(width: 48, alignment: .trailing)
            Text(d.message).frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 14)
                .foregroundStyle(mine ? Theme.red : (d.isCQ ? Theme.green : Color.white))
                .opacity(d.lowConfidence ? 0.6 : 1)
        }
        .font(Theme.mono)
        .padding(.vertical, 2.5)
        .background(bg)
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { e.reply(to: d) }
        .help(d.wspr ? "WSPR spot" : "Double-click to call this station (Reply to WSJT-X; needs transmit enabled)")
    }
}

struct TimingPanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        let recent = recentDecodes
        let dts = recent.map(\.dt)
        let mean = dts.isEmpty ? nil : dts.reduce(0, +) / Double(dts.count)
        let spread = dts.count > 1 ? sqrt(dts.map { pow($0 - (mean ?? 0), 2) }.reduce(0, +) / Double(dts.count - 1)) : nil
        let snrs = recent.map(\.snr).sorted()
        Panel(title: "Timing (DT)", icon: "clock.arrow.2.circlepath", iconColor: Theme.cyan) {
            HStack(spacing: 10) {
                Histogram(values: dts).frame(minWidth: 150).background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
                VStack(alignment: .leading, spacing: 5) {
                    Text("Signal metrics").font(.system(size: 11.5, weight: .semibold))
                    metric("Decodes (2 cycles)", "\(recent.count)")
                    metric("Median SNR", snrs.isEmpty ? "—" : "\(snrs[snrs.count / 2]) dB")
                    metric("Mean DT", mean.map { String(format: "%+.2f s", $0) } ?? "—")
                    metric("DT spread", spread.map { String(format: "%.2f s", $0) } ?? "—")
                    clock(mean, count: dts.count)
                }
                .frame(width: 168)
            }
        }
    }
    var recentDecodes: [Decode] {
        let cutoff = Date().addingTimeInterval(-e.period * 2 - 3)
        return e.decodes.filter { $0.received > cutoff && !$0.wspr }
    }
    func metric(_ k: String, _ v: String) -> some View {
        HStack { Text(k).foregroundStyle(Theme.text2); Spacer(); Text(v).monospacedDigit() }.font(.system(size: 11.5))
    }
    @ViewBuilder func clock(_ mean: Double?, count: Int) -> some View {
        if let m = mean, count >= 3 {
            let a = abs(m)
            Pill(text: a < 0.3 ? "Clock in sync" : (a < 1 ? "Check clock sync" : "Clock is off"), color: a < 0.3 ? Theme.green : (a < 1 ? Theme.amber : Theme.red))
        } else {
            Pill(text: "Need decodes", color: Theme.text3)
        }
    }
}

struct Histogram: View {
    let values: [Double]
    var body: some View {
        Canvas { ctx, size in
            let lo = -2.0, hi = 2.0, n = 20
            var counts = [Int](repeating: 0, count: n)
            for v in values { counts[max(0, min(n - 1, Int((v - lo) / (hi - lo) * Double(n))))] += 1 }
            let maxC = max(1, counts.max() ?? 1)
            let pad: CGFloat = 16
            let bw = size.width / Double(n), hh = size.height - pad - 6
            // ±0.5 s band and zero line
            let x0 = size.width * (0 - lo) / (hi - lo), xb = size.width * 0.5 / (hi - lo)
            ctx.fill(Path(CGRect(x: x0 - xb, y: 4, width: 2 * xb, height: hh)), with: .color(Theme.green.opacity(0.08)))
            ctx.stroke(Path { p in p.move(to: CGPoint(x: x0, y: 4)); p.addLine(to: CGPoint(x: x0, y: 4 + hh)) }, with: .color(.white.opacity(0.3)), style: StrokeStyle(lineWidth: 1, dash: [2, 3]))
            for (i, c) in counts.enumerated() where c > 0 {
                let h = hh * Double(c) / Double(maxC)
                ctx.fill(Path(roundedRect: CGRect(x: Double(i) * bw + 1.5, y: 4 + hh - h, width: bw - 3, height: h), cornerRadius: 2),
                         with: .linearGradient(Gradient(colors: [Theme.cyan, Theme.blue]), startPoint: CGPoint(x: 0, y: 4 + hh - h), endPoint: CGPoint(x: 0, y: 4 + hh)))
            }
            for t in [-2.0, -1.0, 0.0, 1.0, 2.0] {
                let x = min(size.width - 10, max(10, size.width * (t - lo) / (hi - lo)))
                ctx.draw(Text(String(format: "%+.0f s", t)).font(.system(size: 9.5)).foregroundColor(.white.opacity(0.5)), at: CGPoint(x: x, y: size.height - 7))
            }
            if values.isEmpty {
                ctx.draw(Text("DT of recent decodes").font(.system(size: 11)).foregroundColor(.white.opacity(0.4)), at: CGPoint(x: size.width / 2, y: size.height / 2 - 6))
            }
        }
    }
}

struct Pin: Identifiable {
    let id: String
    let coordinate: CLLocationCoordinate2D
    let snr: Int
    let isHome: Bool
}

struct ActivityMap: View {
    @ObservedObject var e: Engine
    var body: some View {
        let pins = makePins()
        let home = Maidenhead.coordinate(e.myGrid).map { CLLocationCoordinate2D(latitude: $0.lat, longitude: $0.lon) }
        Panel(title: "Activity (\(Band.of(e.dial)?.name ?? "—"))", icon: "dot.radiowaves.left.and.right", iconColor: Theme.green,
              accessory: AnyView(Text("\(pins.count) stations · 30 min").font(.system(size: 11)).foregroundStyle(Theme.text2))) {
            Group {
                if #available(macOS 14.0, *) {
                    Map(initialPosition: .rect(MKMapRect.world)) {
                        if let h = home {
                            ForEach(pins) { p in
                                MapPolyline(coordinates: [h, p.coordinate]).stroke(Theme.amber.opacity(0.35), lineWidth: 1)
                            }
                            Annotation("", coordinate: h) { Image(systemName: "house.fill").font(.system(size: 10)).foregroundStyle(Theme.amber) }
                        }
                        ForEach(pins) { p in
                            Annotation("", coordinate: p.coordinate) { Dot(color: color(p.snr), size: 7) }
                        }
                    }
                    .mapStyle(.standard(emphasis: .muted))
                } else {
                    Map(coordinateRegion: .constant(MKCoordinateRegion(center: CLLocationCoordinate2D(latitude: 20, longitude: -40),
                                                                         span: MKCoordinateSpan(latitudeDelta: 140, longitudeDelta: 330))),
                        annotationItems: pins) { p in MapAnnotation(coordinate: p.coordinate) { Dot(color: color(p.snr), size: 7) } }
                }
            }
            .environment(\.colorScheme, .dark)
            .clipShape(RoundedRectangle(cornerRadius: 6))
        }
    }
    func makePins() -> [Pin] {
        e.stations.values.compactMap { s in
            guard let g = s.grid, let c = Maidenhead.coordinate(g) else { return nil }
            return Pin(id: s.call, coordinate: CLLocationCoordinate2D(latitude: c.lat, longitude: c.lon), snr: s.snr, isHome: false)
        }
    }
    func color(_ snr: Int) -> Color { snr >= -5 ? Theme.green : (snr >= -15 ? Theme.amber : Theme.red) }
}

struct BandActivity: View {
    @ObservedObject var e: Engine
    var body: some View {
        let list = e.stations.values.sorted { $0.last > $1.last }
        Panel(title: "Band Activity", icon: "dot.radiowaves.left.and.right", iconColor: Theme.green) {
            VStack(spacing: 0) {
                HStack(spacing: 0) { col("Callsign", 86); col("Grid", 50); col("dB", 34, .trailing); col("Freq", 46, .trailing); col("Mode", 46, .trailing); col("km", 52, .trailing) }
                    .font(.system(size: 11)).foregroundStyle(Theme.text2).padding(.vertical, 3)
                Divider().overlay(Theme.border)
                ScrollView {
                    LazyVStack(spacing: 0) {
                        ForEach(list) { s in
                            HStack(spacing: 0) {
                                Text(s.call).frame(width: 86, alignment: .leading)
                                Text(s.grid ?? "").frame(width: 50, alignment: .leading)
                                Text("\(s.snr)").frame(width: 34, alignment: .trailing)
                                Text("\(s.df)").frame(width: 46, alignment: .trailing)
                                Text(s.mode).frame(width: 46, alignment: .trailing)
                                Text(s.grid.flatMap { Maidenhead.distanceKm(e.myGrid, $0) }.map { String(format: "%.0f", $0) } ?? "").frame(width: 52, alignment: .trailing)
                            }
                            .font(Theme.mono).padding(.vertical, 2.5)
                        }
                    }
                }
            }
        }
    }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
}

// MARK: - Radio row 4

struct TxControlPanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "") {
            HStack(spacing: 0) {
                seg("Receive", on: !e.transmitting, color: Theme.blue)
                seg("Transmit", on: e.transmitting, color: Theme.red)
            }
            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
            HStack(spacing: 12) {
                Button { e.halt() } label: {
                    Text("HALT TX").font(.system(size: 15, weight: .heavy)).frame(width: 112, height: 40)
                        .foregroundStyle(hot ? Color.white : Theme.text2)
                        .background(RoundedRectangle(cornerRadius: 8).fill(hot ? Theme.red : Theme.inset))
                        .overlay(RoundedRectangle(cornerRadius: 8).stroke(hot ? Theme.red : Theme.border, lineWidth: 1.5))
                }
                .buttonStyle(.plain)
                .keyboardShortcut(.escape, modifiers: [])
                .help("Stop any transmission now (Esc). Also tells WSJT-X to halt.")
                VStack(alignment: .leading, spacing: 4) {
                    Text(state).font(.system(size: 12, weight: .semibold)).foregroundStyle(stateColor)
                    Text("Limit \(e.status?.maxTxS ?? e.maxTx) s · \(e.status?.txCount ?? 0) transmissions").font(.system(size: 11)).foregroundStyle(Theme.text2)
                    Text("WSJT-X Enable Tx: " + (e.wsjtxLive ? ((e.wsjtx?.txEnabled ?? false) ? "on" : "off") : "—")).font(.system(size: 11)).foregroundStyle(Theme.text2)
                }
                Spacer(minLength: 0)
            }
            VStack(spacing: 5) {
                meter("RX Audio", e.status?.rxLevelDbfs)
                meter("TX Audio", e.status?.txLevelDbfs)
            }
        }
    }
    var hot: Bool { e.transmitting || (e.wsjtxLive && (e.wsjtx?.txEnabled ?? false)) }
    var state: String {
        if e.transmitting { return "TRANSMITTING" }
        if e.lockedOut { return "Transmit locked out" }
        switch e.policy { case "receive_only": return "Transmit off (receive only)"; case "any_frequency": return "Armed · any frequency"; default: return "Armed · Extra data segments" }
    }
    var stateColor: Color { e.transmitting || e.lockedOut ? Theme.red : (e.policy == "receive_only" ? Theme.text2 : Theme.amber) }
    func seg(_ t: String, on: Bool, color: Color) -> some View {
        Text(t).font(.system(size: 12.5, weight: .semibold)).frame(maxWidth: .infinity).padding(.vertical, 5)
            .foregroundStyle(on ? Color.white : Theme.text2)
            .background(RoundedRectangle(cornerRadius: 6).fill(on ? color : Color.clear))
    }
    func meter(_ label: String, _ v: Double?) -> some View {
        HStack(spacing: 8) {
            Text(label).font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 60, alignment: .leading)
            LevelMeter(dbfs: v).frame(height: 9)
            Text(v.map { String(format: "%.0f dBFS", $0) } ?? "— dBFS").font(.system(size: 10.5).monospacedDigit()).foregroundStyle(Theme.text2).frame(width: 58, alignment: .trailing)
        }
    }
}

struct ModeBandPanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "") {
            HStack(alignment: .bottom, spacing: 10) {
                field("Frequency plan") {
                    Picker("", selection: $e.plan) { ForEach(Modes.plans, id: \.self) { Text($0).tag($0) } }.labelsHidden()
                }
                field("Band") {
                    Picker("", selection: Binding(get: { Band.of(e.dial)?.name ?? "" }, set: { n in if let b = Band.all.first(where: { $0.name == n }) { e.tune(band: b) } })) {
                        if Band.of(e.dial) == nil { Text("—").tag("") }
                        ForEach(Band.all.filter { Modes.dials[e.plan]?[$0.name] != nil }) { Text($0.name).tag($0.name) }
                    }
                    .labelsHidden()
                    .disabled(e.transmitting)
                }
                Button("Tune") { if let b = Band.of(e.dial) { e.tune(band: b) } }
                    .disabled(e.transmitting || Band.of(e.dial) == nil)
                    .help("Tune to the \(e.plan) frequency on this band")
            }
            HStack(spacing: 14) {
                Label("Passband 0–3.9 kHz USB", systemImage: "slider.horizontal.below.rectangle").font(.system(size: 11.5)).foregroundStyle(Theme.text2)
            }
            HStack(spacing: 14) {
                Check(ok: e.policy == "receive_only" ? Optional<Bool>.none : Optional(e.policy == "extra"), text: e.policy == "any_frequency" ? "TX lockout OFF (any freq)" : "TX lockout (safe)")
                Check(ok: true, text: "Time limit \(e.status?.maxTxS ?? e.maxTx) s")
            }
        }
    }
    func field<C: View>(_ label: String, @ViewBuilder _ c: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 3) { Text(label).font(.system(size: 11)).foregroundStyle(Theme.text2); c() }
    }
}

struct CyclePanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "") {
            HStack(spacing: 2) {
                ForEach(["FT8", "FT4", "WSPR", "JS8"], id: \.self) { m in
                    Text(m).font(.system(size: 12, weight: .semibold)).frame(maxWidth: .infinity).padding(.vertical, 5)
                        .foregroundStyle(e.currentMode == m ? Color.white : Theme.text2)
                        .background(RoundedRectangle(cornerRadius: 6).fill(e.currentMode == m ? Theme.blue : Color.clear))
                }
            }
            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
            Text(summary).font(.system(size: 12)).lineLimit(1)
            TimelineView(.periodic(from: .now, by: 0.1)) { ctx in
                let p = e.period
                let t = ctx.date.timeIntervalSince1970.truncatingRemainder(dividingBy: p)
                VStack(spacing: 4) {
                    HStack {
                        Text("Period").foregroundStyle(Theme.text2)
                        Spacer()
                        Text(String(format: "%.1f s / %.1f s", t, p)).monospacedDigit()
                    }
                    .font(.system(size: 11.5))
                    GeometryReader { g in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Theme.inset)
                            Capsule().fill(e.wsjtx?.transmitting == true ? Theme.red : Theme.green).frame(width: g.size.width * t / p)
                        }
                    }
                    .frame(height: 8)
                }
            }
        }
    }
    var summary: String {
        let mode = e.currentMode
        var s = "\(mode) • \(e.period.truncatingRemainder(dividingBy: 1) == 0 ? String(Int(e.period)) : String(e.period)) s T/R"
        if e.wsjtxLive, let w = e.wsjtx { s += " • Rx \(w.rxDf) Hz • Tx \(w.txDf) Hz" + (w.transmitting ? " • TX" : (w.decoding ? " • decoding" : "")) }
        else { s += " • WSJT-X not heard" }
        return s
    }
}

struct MessagePanel: View {
    @ObservedObject var e: Engine
    @State private var macrosShown = false
    var body: some View {
        Panel(title: "") {
            HStack(spacing: 2) {
                seg("Message", !macrosShown) { macrosShown = false }
                seg("Macros", macrosShown) { macrosShown = true }
                Spacer()
            }
            if macrosShown {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(e.macros, id: \.self) { m in
                            Button(e.expand(m).isEmpty ? m : e.expand(m)) { e.message = e.expand(m); macrosShown = false }
                                .controlSize(.small)
                        }
                    }
                }
                Text("Edit macros in Settings. {MYCALL} {MYGRID} {DXCALL} are filled in.").font(.system(size: 10.5)).foregroundStyle(Theme.text3)
            } else {
                HStack(spacing: 6) {
                    TextField("CQ \(e.myCall.isEmpty ? "CALL" : e.myCall) \(e.myGrid.isEmpty ? "GRID" : String(e.myGrid.prefix(4)))", text: $e.message)
                        .textFieldStyle(.roundedBorder).font(.system(size: 13, design: .monospaced))
                        .onSubmit { e.freeText(e.message, send: false) }
                    Button("Set") { e.freeText(e.message, send: false) }.help("Put this in WSJT-X's free-text message (Tx5)")
                    Button { e.freeText(e.message, send: true) } label: { Image(systemName: "play.fill") }
                        .help("Queue it in WSJT-X for the next transmit period (WSJT-X's Enable Tx still applies)")
                }
                Text("Next TX: " + ((e.wsjtxLive ? e.wsjtx?.txMessage : nil).flatMap { $0.isEmpty ? nil : $0 } ?? "—"))
                    .font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Theme.text2).lineLimit(1)
            }
        }
    }
    func seg(_ t: String, _ on: Bool, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(t).font(.system(size: 12, weight: .semibold)).padding(.horizontal, 14).padding(.vertical, 5)
                .foregroundStyle(on ? Color.white : Theme.text2)
                .background(RoundedRectangle(cornerRadius: 6).fill(on ? Theme.blue : Theme.inset))
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Tabs

struct RadioTab: View {
    @ObservedObject var e: Engine
    var body: some View {
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                FrequencyCard(e: e).frame(width: 380)
                SignalCard(e: e)
                AudioTimingCard(e: e)
                HealthCard(e: e).frame(width: 330)
            }
            .frame(height: 116)
            HStack(spacing: 10) {
                SpectrumWaterfall(e: e)
                DisplayControls(e: e).frame(width: 236)
            }
            .frame(minHeight: 300, maxHeight: .infinity)
            HStack(spacing: 10) {
                DecodePanel(e: e).frame(width: 440)
                TimingPanel(e: e).frame(width: 360)
                ActivityMap(e: e)
                BandActivity(e: e).frame(width: 330)
            }
            .frame(height: 206)
            HStack(spacing: 10) {
                TxControlPanel(e: e).frame(width: 400)
                ModeBandPanel(e: e).frame(width: 330)
                CyclePanel(e: e)
                MessagePanel(e: e).frame(width: 400)
            }
            .frame(height: 132)
        }
    }
}

struct WaterfallTab: View {
    @ObservedObject var e: Engine
    var body: some View {
        HStack(spacing: 10) {
            VStack(spacing: 10) {
                HStack(spacing: 10) { FrequencyCard(e: e).frame(width: 380); SignalCard(e: e); AudioTimingCard(e: e) }.frame(height: 116)
                SpectrumWaterfall(e: e, spectrumHeight: 200)
            }
            DisplayControls(e: e).frame(width: 250)
        }
    }
}

struct DecodeTab: View {
    @ObservedObject var e: Engine
    var body: some View {
        HStack(spacing: 10) {
            DecodePanel(e: e).frame(minWidth: 560)
            VStack(spacing: 10) {
                ActivityMap(e: e)
                HStack(spacing: 10) { BandActivity(e: e); TimingPanel(e: e).frame(width: 360) }.frame(height: 300)
            }
        }
    }
}

struct LogbookTab: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "Logbook", icon: "book.closed", iconColor: Theme.cyan, accessory: AnyView(HStack {
            Text("\(e.qsos.count) QSOs · logged by WSJT-X over UDP").font(.system(size: 11.5)).foregroundStyle(Theme.text2)
            Button("Export ADIF…") { e.exportAdif() }.disabled(e.qsos.isEmpty)
        })) {
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    col("Date (UTC)", 96); col("On", 70); col("Off", 70); col("Call", 100); col("Grid", 64); col("Band", 56); col("Freq MHz", 96)
                    col("Mode", 60); col("Sent", 52); col("Rcvd", 52); col("km", 64, .trailing); Text("Name / comments").frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 14)
                }
                .font(.system(size: 11)).foregroundStyle(Theme.text2).padding(.vertical, 4)
                Divider().overlay(Theme.border)
                if e.qsos.isEmpty {
                    Text("No QSOs yet. When you log a contact in WSJT-X it appears here and is kept on this Mac.").font(.system(size: 12)).foregroundStyle(Theme.text2).padding(.top, 12)
                    Spacer()
                } else {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(e.qsos) { q in
                                HStack(spacing: 0) {
                                    Text(Self.date.string(from: q.timeOn)).frame(width: 96, alignment: .leading)
                                    Text(StatusBar.utcTime.string(from: q.timeOn)).frame(width: 70, alignment: .leading)
                                    Text(StatusBar.utcTime.string(from: q.timeOff)).frame(width: 70, alignment: .leading)
                                    Text(q.call).fontWeight(.semibold).frame(width: 100, alignment: .leading)
                                    Text(q.grid).frame(width: 64, alignment: .leading)
                                    Text(Band.of(q.freqHz)?.name ?? "").frame(width: 56, alignment: .leading)
                                    Text(String(format: "%.6f", Double(q.freqHz) / 1e6)).frame(width: 96, alignment: .leading)
                                    Text(q.mode).frame(width: 60, alignment: .leading)
                                    Text(q.rstSent).frame(width: 52, alignment: .leading)
                                    Text(q.rstRcvd).frame(width: 52, alignment: .leading)
                                    Text(Maidenhead.distanceKm(q.myGrid, q.grid).map { String(format: "%.0f", $0) } ?? "").frame(width: 64, alignment: .trailing)
                                    Text([q.name, q.comments].filter { !$0.isEmpty }.joined(separator: " · ")).frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 14)
                                }
                                .font(Theme.mono).padding(.vertical, 3)
                                .contextMenu { Button("Delete QSO", role: .destructive) { e.deleteQso(q) } }
                            }
                        }
                    }
                }
            }
        }
    }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
    static let date: DateFormatter = { let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd"; f.timeZone = TimeZone(identifier: "UTC"); return f }()
}

struct TransmitTab: View {
    @ObservedObject var e: Engine
    @State private var confirmAny = false
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Panel(title: "Transmit settings", icon: "dot.radiowaves.up.forward", iconColor: Theme.amber) {
                VStack(alignment: .leading, spacing: 12) {
                    Toggle("Enable transmit (WSJT-X keys the radio through TCI)", isOn: $e.txEnabled)
                    Picker("Licence", selection: .constant("extra")) { Text("Amateur Extra (US)").tag("extra") }.frame(maxWidth: 320)
                    Picker("Allowed frequencies", selection: modeBinding) {
                        Text("Data segments for my licence").tag(TxMode.segments)
                        Text("Any frequency — I am responsible").tag(TxMode.anyFrequency)
                    }
                    .pickerStyle(.radioGroup)
                    Text(e.txMode == .segments
                         ? "Keys only inside: 160 m 1.800–2.000 · 80 m 3.500–3.600 · 40 m 7.000–7.125 · 30 m 10.100–10.150 · 20 m 14.000–14.150 · 17 m 18.068–18.110 · 15 m 21.000–21.200 · 12 m 24.890–24.930 · 10 m 28.000–28.300 MHz. 60 m is excluded. The dial is re-read from the radio before every transmission."
                         : "No band or segment check, for emergencies and deliberate operation outside the data segments. Every emission is the control operator's responsibility. The time limit and safety lockout still apply.")
                        .font(.system(size: 11.5)).foregroundStyle(Theme.text2).fixedSize(horizontal: false, vertical: true)
                    Stepper("Maximum single transmission: \(e.maxTx) s", value: $e.maxTx, in: 1...300)
                    Text("FT8 transmits ~13 s, WSPR ~111 s. Reaching the limit, losing the TCI client, or a transport error un-keys the radio and locks transmit until the engine restarts.")
                        .font(.system(size: 11.5)).foregroundStyle(Theme.text2).fixedSize(horizontal: false, vertical: true)
                    if e.running { Label("Stop the engine to change transmit settings.", systemImage: "info.circle").font(.system(size: 12)).foregroundStyle(Theme.amber) }
                }
                .disabled(e.running)
            }
            .frame(width: 560)
            VStack(spacing: 10) {
                Panel(title: "Live transmit state", icon: "waveform", iconColor: Theme.cyan) {
                    let s = e.status
                    Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 6) {
                        row("State", s?.txState ?? "—"); row("Keyed", s.map { $0.txKeyed ? "YES" : "no" } ?? "—"); row("Policy", s?.txPolicy ?? "—")
                        row("Transmissions", s.map { "\($0.txCount)" } ?? "—"); row("Last refusal", s?.txRefused ?? "none"); row("Safety trip", s?.txFault ?? "none")
                        row("Bytes sent", s.map { "\($0.txSentBytes)" } ?? "—"); row("Underrun / dropped", s.map { "\($0.txUnderrunBytes) / \($0.txDroppedBytes) bytes" } ?? "—")
                    }
                    HStack {
                        Button { e.halt() } label: { Label("HALT TX", systemImage: "stop.circle.fill") }.buttonStyle(.borderedProminent).tint(Theme.red)
                        if e.lockedOut && e.running {
                            Button { e.restart() } label: { Label("Restart engine to clear the lockout", systemImage: "arrow.counterclockwise") }
                        }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                TxControlPanel(e: e).frame(height: 150)
                Spacer()
            }
        }
        .alert("Transmit on any frequency?", isPresented: $confirmAny) {
            Button("Allow any frequency", role: .destructive) { e.txMode = .anyFrequency }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The engine will key the radio wherever it is tuned, with no band, segment or mode check. You accept responsibility, as control operator, for every emission.")
        }
    }
    var modeBinding: Binding<TxMode> {
        Binding(get: { e.txMode }, set: { new in if new == .anyFrequency && e.txMode != .anyFrequency { confirmAny = true } else { e.txMode = new } })
    }
    @ViewBuilder func row(_ k: String, _ v: String) -> some View {
        GridRow { Text(k).foregroundStyle(Theme.text2); Text(v).font(.system(size: 12.5).monospacedDigit()).textSelection(.enabled) }
    }
}

struct SettingsTab: View {
    @ObservedObject var e: Engine
    @State private var macroText = ""
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            VStack(spacing: 10) {
                Panel(title: "Radio", icon: "dot.radiowaves.left.and.right", iconColor: Theme.cyan) {
                    Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 9) {
                        GridRow {
                            Text("Connection").foregroundStyle(Theme.text2)
                            Picker("", selection: $e.simulate) { Text("Simulated radio").tag(true); Text("Physical radio").tag(false) }.pickerStyle(.segmented).labelsHidden()
                        }
                        GridRow {
                            Text("Serial device").foregroundStyle(Theme.text2)
                            HStack {
                                Picker("", selection: $e.port) {
                                    Text("Choose…").tag("")
                                    ForEach(portChoices, id: \.self) { Text($0).tag($0) }
                                }
                                .labelsHidden()
                                Button { e.refreshPorts() } label: { Image(systemName: "arrow.clockwise") }.help("Rescan")
                            }
                            .disabled(e.simulate)
                        }
                        GridRow {
                            Text("Start dial").foregroundStyle(Theme.text2)
                            HStack { TextField("", value: $e.dialHz, format: .number.grouping(.never)).frame(width: 110); Text("Hz").foregroundStyle(Theme.text2) }
                        }
                        GridRow {
                            Text("RX sample rate").foregroundStyle(Theme.text2)
                            HStack { TextField("", value: $e.rxRate, format: .number.grouping(.never)).frame(width: 70); Text("Hz (nG: 7812)").foregroundStyle(Theme.text2) }
                        }
                        GridRow { Text("Framing").foregroundStyle(Theme.text2); Toggle("Strict US framing", isOn: $e.strict).toggleStyle(.checkbox) }
                    }
                    .disabled(e.running)
                    Text("Opening the port resets the radio (DTR is wired to its reset). If one CH340 shows two devices, use cu.wchusbserial.")
                        .font(.system(size: 11)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
                }
                .fixedSize(horizontal: false, vertical: true)
                Panel(title: "Network", icon: "arrow.left.arrow.right", iconColor: Theme.cyan) {
                    Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 9) {
                        GridRow {
                            Text("TCI server").foregroundStyle(Theme.text2)
                            HStack {
                                TextField("", value: $e.listenPort, format: .number.grouping(.never)).frame(width: 70).disabled(e.running)
                                Text(e.endpoint).font(.system(size: 12, design: .monospaced))
                                Button { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(e.endpoint, forType: .string) } label: { Image(systemName: "doc.on.doc") }
                            }
                        }
                        GridRow {
                            Text("WSJT-X UDP").foregroundStyle(Theme.text2)
                            HStack {
                                Toggle("Listen on 127.0.0.1 port", isOn: $e.wsjtxEnabled).toggleStyle(.checkbox)
                                TextField("", value: $e.wsjtxPort, format: .number.grouping(.never)).frame(width: 70)
                            }
                            .disabled(e.running)
                        }
                    }
                    Text("WSJT-X: Settings → Radio: Rig “TCI Client”, Network Server 127.0.0.1:\(e.status?.tciPort ?? e.listenPort). Settings → Reporting: UDP Server 127.0.0.1, port \(e.wsjtxPort), tick Accept UDP requests (for Reply, Halt Tx and free text). Only one program can use the UDP port at a time.")
                        .font(.system(size: 11)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
                }
                .fixedSize(horizontal: false, vertical: true)
                Panel(title: "Station", icon: "person.crop.circle", iconColor: Theme.cyan) {
                    HStack {
                        Text("Callsign").foregroundStyle(Theme.text2); TextField("", text: $e.myCall).frame(width: 110)
                        Text("Grid").foregroundStyle(Theme.text2); TextField("", text: $e.myGrid).frame(width: 80)
                        if !e.myGrid.isEmpty && !Maidenhead.valid(e.myGrid) { Text("not a grid").foregroundStyle(Theme.amber).font(.system(size: 11)) }
                    }
                    Text("Used for macros, highlighting calls to you, distances and the map. Filled from WSJT-X if empty.").font(.system(size: 11)).foregroundStyle(Theme.text3)
                }
                .fixedSize(horizontal: false, vertical: true)
                Panel(title: "Capture & Replay", icon: "cylinder", iconColor: Theme.cyan) {
                    HStack {
                        Toggle("Capture raw RX stream on next start", isOn: $e.captureEnabled).toggleStyle(.checkbox).disabled(e.running || e.simulate)
                        Button("Capture to…") { e.chooseCapture() }.disabled(e.running || e.simulate)
                        Button("Replay: Open…") { e.openReplay() }.disabled(e.replayRunning)
                        if e.replayRunning { ProgressView().controlSize(.small) }
                    }
                    Text(e.captureURL?.path ?? (e.simulate ? "Captures record a physical radio." : "No capture file chosen.")).font(.system(size: 11, design: .monospaced)).foregroundStyle(Theme.text3).lineLimit(1).truncationMode(.middle)
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .frame(width: 600)
            VStack(spacing: 10) {
                HStack(alignment: .top, spacing: 10) {
                    Panel(title: "Macros", icon: "text.bubble", iconColor: Theme.cyan) {
                        TextEditor(text: $macroText).font(.system(size: 12, design: .monospaced)).frame(height: 110).scrollContentBackground(.hidden)
                            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
                        HStack {
                            Text("One per line · {MYCALL} {MYGRID} {DXCALL}").font(.system(size: 11)).foregroundStyle(Theme.text3)
                            Spacer()
                            Button("Save") { e.macros = macroText.split(separator: "\n").map { String($0).trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty } }
                        }
                    }
                    Panel(title: "Diagnostics", icon: "stethoscope", iconColor: Theme.cyan) {
                        if let s = e.status {
                            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 3) {
                                pair("Input samples", "\(s.inputSamples)"); pair("Idle samples", "\(s.idleSamples)"); pair("Queue", "\(s.queue) (\(s.queue / 48) ms)")
                                pair("Dropped / gaps", "\(s.dropped) / \(s.missing)"); pair("Malformed", "\(s.malformed)"); pair("Resample clips", "\(s.resampleClips)")
                                pair("Prefill silence", "\(s.prefillSilence)"); pair("Drift trim", "\(s.rateTrimPpm) ppm")
                            }
                            .font(.system(size: 11.5).monospacedDigit())
                        } else { Text("Engine stopped").foregroundStyle(Theme.text2) }
                        HStack {
                            Button("Copy status JSON") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(e.rawStatus, forType: .string) }.disabled(e.rawStatus.isEmpty)
                            Button("Copy engine command") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString((["trusdx-engine"] + e.arguments()).joined(separator: " "), forType: .string) }
                        }
                        .controlSize(.small)
                    }
                }
                .frame(height: 200)
                LogPanel(e: e)
            }
        }
        .onAppear { macroText = e.macros.joined(separator: "\n"); if e.ports.isEmpty { e.refreshPorts() } }
    }
    var portChoices: [String] { var p = e.ports; if !e.port.isEmpty && !p.contains(e.port) { p.insert(e.port, at: 0) }; return p }
    @ViewBuilder func pair(_ k: String, _ v: String) -> some View { GridRow { Text(k).foregroundStyle(Theme.text2); Text(v) } }
}

struct LogPanel: View {
    @ObservedObject var e: Engine
    var body: some View {
        Panel(title: "Log", icon: "doc.text", iconColor: Theme.cyan, accessory: AnyView(HStack {
            Button("Copy") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(e.log.map { "[\(StatusBar.utcTime.string(from: $0.time))] \($0.text)" }.joined(separator: "\n"), forType: .string) }
            Button("Clear") { e.log.removeAll() }
        }.controlSize(.small))) {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        ForEach(e.log) { l in
                            (Text("[\(StatusBar.utcTime.string(from: l.time))]  ").foregroundColor(Theme.text3) + Text(l.text).foregroundColor(color(l.kind)))
                                .font(.system(size: 11.5, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading).id(l.id)
                        }
                    }
                    .textSelection(.enabled)
                }
                .onChange(of: e.log.last?.id) { id in if let id = id { proxy.scrollTo(id, anchor: .bottom) } }
            }
        }
    }
    func color(_ k: LogLine.Kind) -> Color { switch k { case .info: return .white; case .warning: return Theme.amber; case .error: return Theme.red; case .app: return Theme.cyan } }
}

// MARK: - Window

struct ContentView: View {
    @ObservedObject var e: Engine
    var body: some View {
        VStack(spacing: 0) {
            TopBar(e: e)
            VStack(spacing: 8) {
                AlertStrip(e: e)
                Group {
                    switch e.tab {
                    case .radio: RadioTab(e: e)
                    case .waterfall: WaterfallTab(e: e)
                    case .decode: DecodeTab(e: e)
                    case .logbook: LogbookTab(e: e)
                    case .transmit: TransmitTab(e: e)
                    case .settings: SettingsTab(e: e)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .padding(.horizontal, 10).padding(.bottom, 8)
            StatusBar(e: e)
        }
        .background(Theme.bg)
        .foregroundStyle(Color.white)
        .environment(\.colorScheme, .dark)
        .overlay(alignment: .top) {
            if let t = e.toast {
                Text(t).font(.system(size: 12.5, weight: .medium)).padding(.horizontal, 14).padding(.vertical, 8)
                    .background(Capsule().fill(Color(red: 0.15, green: 0.18, blue: 0.26)))
                    .overlay(Capsule().stroke(Theme.amber.opacity(0.6)))
                    .padding(.top, 70)
                    .transition(.opacity)
            }
        }
        .ignoresSafeArea(.container, edges: .top)
    }
}
