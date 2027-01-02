import SwiftUI
import AppKit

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
            Text(text).font(.system(size: 11.5, weight: .semibold)).lineLimit(1)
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
    var segments: Int = 34
    var lit: Int {
        guard let v = dbfs else { return 0 }
        let clamped: Double = max(-60.0, min(0.0, v))
        return Int((clamped + 60.0) / 60.0 * Double(segments))
    }
    func color(_ i: Int) -> Color {
        let frac: Double = Double(i) / Double(segments)
        let base: Color = frac > 0.88 ? Theme.red : (frac > 0.72 ? Theme.amber : Theme.green)
        return i < lit ? base : base.opacity(0.13)
    }
    var body: some View {
        HStack(spacing: 1.5) {
            ForEach(0..<segments, id: \.self) { (i: Int) in
                RoundedRectangle(cornerRadius: 1).fill(color(i))
            }
        }
    }
}



struct SpectrumCanvas: View {
    @Bindable var e: Engine
    var body: some View {
        let trace = e.trace, peak = e.peak, lv = e.levels
        let tags = e.signalLabels ? labels() : []
        let rx = e.wsjtxLive ? e.wsjtx?.rxDf : nil
        let tx = e.wsjtxLive ? e.wsjtx?.txDf : nil
        let activity = inView()
        GeometryReader { geo in
        let placed = Self.place(tags, size: geo.size)
        ZStack(alignment: .topLeading) {
        Canvas { ctx, size in
            let g = Scope.gutter
            let w = size.width - g - Scope.trailing, h = size.height
            let top: CGFloat = 22
            func x(_ hz: Double) -> CGFloat { g + w * hz / Engine.spanHz }
            func y(_ db: Double) -> CGFloat { top + (h - top) * (1 - (db - lv.lo) / max(1, lv.hi - lv.lo)) }
            // grid and dB scale
            var db = ceil(lv.lo / 20) * 20
            while db <= lv.hi {
                let yy = y(db)
                ctx.stroke(Path { p in p.move(to: CGPoint(x: g, y: yy)); p.addLine(to: CGPoint(x: g + w, y: yy)) }, with: .color(.white.opacity(0.07)), lineWidth: 1)
                if yy > top + 4 && yy < h - 7 {   // keep labels clear of the frequency axis
                    ctx.draw(Text(String(format: "%.0f dB", db)).font(.system(size: 10).monospacedDigit()).foregroundColor(.white.opacity(0.6)), at: CGPoint(x: g - 6, y: yy), anchor: .trailing)
                }
                db += 20
            }
            var f = 500.0
            while f < Engine.spanHz {
                ctx.stroke(Path { p in p.move(to: CGPoint(x: x(f), y: top)); p.addLine(to: CGPoint(x: x(f), y: h)) }, with: .color(.white.opacity(0.05)), lineWidth: 1)
                f += 500
            }
            // known activity inside this 3.9 kHz view, at its real offset (WSPR's 200 Hz window, beacons, PSK31)
            for a in activity {
                let x0 = x(a.lo), x1 = max(x0 + 2, x(a.hi))
                guard x1 > g, x0 < g + w else { continue }
                ctx.fill(Path(CGRect(x: x0, y: top, width: x1 - x0, height: h - top)), with: .color(a.color.opacity(0.10)))
                ctx.stroke(Path { p in p.move(to: CGPoint(x: x0, y: top + 6)); p.addLine(to: CGPoint(x: x0, y: top)); p.addLine(to: CGPoint(x: x1, y: top)); p.addLine(to: CGPoint(x: x1, y: top + 6)) },
                           with: .color(a.color), lineWidth: 1.5)
                ctx.draw(Text(a.label).font(.system(size: 10, weight: .semibold)).foregroundColor(a.color), at: CGPoint(x: x1 + 4, y: top + 4), anchor: .leading)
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
                let pt = CGPoint(x: g + w * (Double(i) + 0.5) / Double(trace.count), y: min(h, max(top, y(v))))
                if i == 0 { line.move(to: pt) } else { line.addLine(to: pt) }
            }
            var fill = line
            fill.addLine(to: CGPoint(x: g + w, y: h)); fill.addLine(to: CGPoint(x: g, y: h)); fill.closeSubpath()
            ctx.fill(fill, with: .linearGradient(Gradient(colors: [Theme.blue.opacity(0.55), Theme.blue.opacity(0.05)]), startPoint: CGPoint(x: 0, y: top), endPoint: CGPoint(x: 0, y: h)))
            ctx.stroke(line, with: .color(Color(red: 0.75, green: 0.9, blue: 1)), lineWidth: 1.1)
            if peak.count == trace.count {
                var pk = Path()
                for (i, v) in peak.enumerated() {
                    let pt = CGPoint(x: g + w * (Double(i) + 0.5) / Double(peak.count), y: min(h, max(top, y(v))))
                    if i == 0 { pk.move(to: pt) } else { pk.addLine(to: pt) }
                }
                ctx.stroke(pk, with: .color(Theme.amber.opacity(0.7)), lineWidth: 0.8)
            }
            // decode tags: callsign at the signal's audio offset (the blocks themselves are buttons, drawn below)
            for t in placed {
                ctx.stroke(Path { p in p.move(to: CGPoint(x: t.x, y: 17)); p.addLine(to: CGPoint(x: t.x, y: h)) }, with: .color(t.tag.color.opacity(0.55)), lineWidth: 1)
            }
        }
        ForEach(placed, id: \.tag.id) { t in
            Button { e.selected = t.tag.id } label: {
                Text(t.tag.text).font(.system(size: 10.5, weight: .bold)).foregroundStyle(.white)
                    .frame(width: t.width, height: 16)
                    .background(RoundedRectangle(cornerRadius: 4).fill(t.tag.color.opacity(e.selected == t.tag.id ? 1 : 0.9)))
                    .overlay(RoundedRectangle(cornerRadius: 4).stroke(Color.white.opacity(e.selected == t.tag.id ? 0.9 : 0)))
            }
            .buttonStyle(.plain)
            .help("\(t.tag.text) at \(t.tag.df) Hz — click for details, double-click a decode to answer")
            .position(x: t.x, y: 9)
        }
        }
        }
    }
    struct Placed { let tag: Tag; let x: CGFloat; let width: CGFloat }
    /// One row of tags keeps the trace readable: longer calls first, skip any that would overlap.
    static func place(_ tags: [Tag], size: CGSize) -> [Placed] {
        let g = Scope.gutter, w = size.width - g - Scope.trailing
        var used: [ClosedRange<CGFloat>] = []; var out: [Placed] = []
        for t in tags {
            let cx: CGFloat = g + w * CGFloat((Double(t.df) + 25) / Engine.spanHz)
            guard cx > g, cx < g + w else { continue }
            let width = CGFloat(t.text.count) * 6.6 + 12
            let r = (cx - width / 2)...(cx + width / 2)
            if used.contains(where: { $0.overlaps(r) }) { continue }
            used.append(r); out.append(Placed(tag: t, x: cx, width: width))
        }
        return out
    }
    struct Activity { let lo: Double; let hi: Double; let label: String; let color: Color }
    /// Band-plan activity that falls inside the radio's passband, as audio offsets from the dial.
    func inView() -> [Activity] {
        guard let band = Band.of(e.dial) else { return [] }
        let dial = Double(e.dial)
        var out: [Activity] = []
        for m in BandMarker.on(band) {
            let off = Double(m.hz) - dial
            if m.label == "WSPR" {
                // WSPR signals sit 1400-1600 Hz above the WSPR dial frequency.
                let lo = off + 1400, hi = off + 1600
                if hi > 0 && lo < Engine.spanHz { out.append(Activity(lo: lo, hi: hi, label: "WSPR", color: BandMap.color(m.kind))) }
            } else if m.mode == nil, off > 50, off < Engine.spanHz - 50 {
                out.append(Activity(lo: off - 10, hi: off + 10, label: m.label, color: BandMap.color(m.kind)))
            }
        }
        return out
    }
    struct Tag { let id: UUID; let df: Int; let text: String; let color: Color }
    func labels() -> [Tag] {
        let cutoff = Date().addingTimeInterval(-e.period * 2 - 3)
        var seen = Set<String>(); var out: [Tag] = []
        for d in e.decodes.reversed() where d.received > cutoff {
            guard let s = d.sender, !seen.contains(s.call) else { continue }
            seen.insert(s.call)
            let color = d.addressedTo(e.myCall) ? Theme.red : (d.isCQ ? Color(red: 0.1, green: 0.6, blue: 0.25) : Color(red: 0.2, green: 0.35, blue: 0.75))
            out.append(Tag(id: d.id, df: d.df, text: s.call, color: color))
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


struct LogPanel: View {
    @Bindable var e: Engine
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
                .onChange(of: e.log.last?.id) { _, id in if let id = id { proxy.scrollTo(id, anchor: .bottom) } }
            }
        }
    }
    func color(_ k: LogLine.Kind) -> Color { switch k { case .info: return .white; case .warning: return Theme.amber; case .error: return Theme.red; case .app: return Theme.cyan } }
}


// MARK: - Top bar and status bar

/// The BierWave mark ("Foam Peak"): a spectrum trace whose signal peak is a glass of beer with a head of foam.
/// Drawn as vectors on a 100 x 100 grid, so it is sharp at any size; the app icon is the same drawing.
struct BierWaveLogo: View {
    var body: some View {
        Canvas { ctx, size in
            let k = min(size.width, size.height) / 100
            func p(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: x * k, y: y * k) }
            let tile = Path(roundedRect: CGRect(x: 0, y: 0, width: 100 * k, height: 100 * k), cornerRadius: 22.5 * k, style: .continuous)
            ctx.fill(tile, with: .linearGradient(Gradient(colors: [Color(red: 0.04, green: 0.07, blue: 0.19), Color(red: 0.11, green: 0.31, blue: 0.69)]),
                                                 startPoint: p(50, 0), endPoint: p(50, 100)))
            var trace = Path()
            let pts: [(Double, Double)] = [(10, 76), (22, 76), (25, 72), (28, 76), (33, 74), (39, 40), (61, 40), (67, 74), (72, 76), (75, 71), (78, 76), (90, 76)]
            trace.move(to: p(pts[0].0, pts[0].1)); for q in pts.dropFirst() { trace.addLine(to: p(q.0, q.1)) }
            ctx.stroke(trace, with: .color(Theme.cyan), style: StrokeStyle(lineWidth: 3.5 * k, lineCap: .round, lineJoin: .round))
            var glass = Path(); glass.move(to: p(39, 40)); glass.addLine(to: p(61, 40)); glass.addLine(to: p(67, 76)); glass.addLine(to: p(33, 76)); glass.closeSubpath()
            ctx.fill(glass, with: .linearGradient(Gradient(colors: [Color(red: 1, green: 0.79, blue: 0.30), Color(red: 0.91, green: 0.51, blue: 0.05)]),
                                                  startPoint: p(50, 40), endPoint: p(50, 76)))
            let foam = Color(red: 1, green: 0.97, blue: 0.90)
            for (x, y, r) in [(42.0, 38.0, 7.0), (50.5, 33.0, 8.5), (59.0, 38.0, 7.0)] {
                ctx.fill(Path(ellipseIn: CGRect(x: (x - r) * k, y: (y - r) * k, width: 2 * r * k, height: 2 * r * k)), with: .color(foam))
            }
            ctx.fill(Path(roundedRect: CGRect(x: 36 * k, y: 37 * k, width: 28 * k, height: 7 * k), cornerRadius: 3.5 * k), with: .color(foam))
        }
        .accessibilityLabel("BierWave")
    }
}

struct TopBar: View {
    @Bindable var e: Engine
    /// In a narrow window, or with more to show while connected, it gives up the tagline, then your grid and some width per tab.
    var body: some View {
        ViewThatFits(in: .horizontal) { bar(tagline: true, tab: 74); bar(tagline: false, tab: 74); bar(tagline: false, tab: 62) }
            .frame(height: 66)
    }
    func bar(tagline: Bool, tab width: CGFloat) -> some View {
        HStack(spacing: 12) {
            BierWaveLogo().frame(width: 38, height: 38)
            VStack(alignment: .leading, spacing: 2) {
                (Text("Bier").foregroundColor(.white) + Text("Wave").foregroundColor(Theme.amber)
                 + Text("  v\(String(Engine.version.prefix(3)))").font(.system(size: 12, weight: .medium)).foregroundColor(Theme.text2))
                    .font(.system(size: 18, weight: .bold))
                if tagline { Text("for (tr)uSDX / nG  ·  FT8  ·  WSPR  ·  CW  ·  JS8Call").font(.system(size: 11)).foregroundStyle(Theme.text2) }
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
                        .frame(width: t == .cw ? 98 : width, height: 50)
                        .foregroundStyle(e.tab == t ? Color.white : Theme.text2)
                        .background(RoundedRectangle(cornerRadius: 9).fill(e.tab == t ? Theme.blue.opacity(0.3) : Color.clear))
                        .overlay(RoundedRectangle(cornerRadius: 9).stroke(e.tab == t ? Theme.blue.opacity(0.85) : Color.clear))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            Spacer(minLength: 10)
            connection
            firmwarePill
            if e.tuner.active && e.running {
                if e.tuner.voiceArmed { Pill(text: e.tuner.onAir ? "ON AIR" : "Voice armed", color: e.tuner.onAir ? Theme.red : Theme.amber).help("Push-to-talk from the Tuner tab; WSJT-X is locked out") }
                else { Pill(text: "RX only", color: Theme.amber).help("The Tuner has the radio: transmit is locked and the frequency stays put until you open Operate") }
            }
            station(showGrid: width > 62)
            Button { e.running ? e.stop() : e.start() } label: {
                Label(e.running ? "Stop" : "Start", systemImage: e.running ? "stop.fill" : "play.fill").frame(width: 66)
            }
            .buttonStyle(.borderedProminent).tint(e.running ? Color.gray.opacity(0.5) : Theme.blue)
            .disabled(e.phase == .stopping)
            .keyboardShortcut("r", modifiers: .command)
        }
        .padding(.leading, 84).padding(.trailing, 14)
    }
    /// Your station at a glance; click to set callsign, grid and licence. Amber until a callsign is set.
    func station(showGrid: Bool) -> some View {
        let call = e.myCall.trimmingCharacters(in: .whitespaces).uppercased()
        let grid = e.myGrid.trimmingCharacters(in: .whitespaces)
        return Button { e.stationEditing.toggle() } label: {
            HStack(spacing: 6) {
                Image(systemName: call.isEmpty ? "person.crop.circle.badge.exclamationmark" : "person.crop.circle")
                if call.isEmpty { Text("Set callsign") }
                else {
                    Text(verbatim: call).font(.system(size: 12.5, weight: .semibold, design: .monospaced)).lineLimit(1).fixedSize()
                    if !grid.isEmpty, showGrid { Text(verbatim: String(grid.prefix(6)).uppercased()).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2).lineLimit(1).fixedSize() }
                    Text(e.license.short).font(.system(size: 10.5, weight: .medium)).foregroundStyle(Theme.text3).lineLimit(1).fixedSize()
                }
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(call.isEmpty ? Theme.amber : Color.white)
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(Capsule().fill(Color.white.opacity(0.05)))
            .overlay(Capsule().stroke(call.isEmpty ? Theme.amber.opacity(0.7) : Theme.border))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help("Your callsign, grid and licence class")
        .popover(isPresented: $e.stationEditing, arrowEdge: .bottom) { StationEditor(e: e) }
    }
    /// Radio firmware measured from its receive sample rate (BierWave transmits on nG only).
    @ViewBuilder var firmwarePill: some View {
        if e.status?.kiwi != nil {
            Pill(text: "Kiwi", color: Theme.cyan).help("Receiving from a KiwiSDR: receive only, transmit is off")
        } else if let f = e.firmware {
            switch f {
            case "nG" where e.status?.fwTrusted == true:
                Pill(text: "nG*", color: Theme.amber).help("Emergency fast start: this radio was confirmed as nG before, so transmit is allowed now. The receive-rate check is still running and blocks transmit if it disagrees.")
            case "nG": Pill(text: "nG", color: Theme.green).help("Firmware nG, measured from the radio's 7812.5 Hz receive rate")
            case "checking": Pill(text: "nG?", color: Theme.text2).help("Measuring the receive rate to confirm nG firmware: about a minute of receiving. Transmit waits until it is confirmed.")
            default: Pill(text: f, color: Theme.red).help(e.status?.firmwareTxBlock ?? "Not nG firmware: transmit is off")
            }
        }
    }
    @ViewBuilder var connection: some View {
        switch e.phase {
        case .stopped: Pill(text: "Stopped", color: Theme.text2)
        case .starting: Pill(text: "Starting…", color: Theme.amber)
        case .stopping: Pill(text: "Stopping…", color: Theme.amber)
        case .running:
            if e.transmitting { Pill(text: "TRANSMITTING", color: Theme.red, filled: true) }
            else if e.kiwiTrouble?.ended == true { Pill(text: "Receiver unavailable", color: Theme.amber) }
            else if e.status?.reconnecting == true { Pill(text: "Reconnecting…", color: Theme.amber) }
            else if e.stale { Pill(text: "No status", color: Theme.amber) }
            else if e.receiving { Pill(text: e.status?.simulated == true ? "Simulated" : "Connected", color: Theme.green, filled: true) }
            else { Pill(text: "No audio", color: Theme.amber) }
        }
    }
}

/// Shown only when something needs attention: transmit armed or active, a lockout, a lost radio, a bad clock.
struct AlertStrip: View {
    @Bindable var e: Engine
    var body: some View {
        if let c = content {
            let color = c.2
            HStack(spacing: 8) {
                Image(systemName: c.0)
                Text(c.1).font(.system(size: 12, weight: .medium))
                Spacer()
                if e.lockedOut && e.phase == .running && !e.transmitting {
                    Button("Re-arm transmit") { e.rearm() }.buttonStyle(.borderedProminent).tint(Theme.red).controlSize(.small)
                        .help("Unlocks transmit without restarting, once the radio is streaming receive audio")
                }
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
            if e.transmitting { return ("dot.radiowaves.up.forward", "TRANSMITTING at \(e.dial) Hz · HALT TX (Esc) stops it", Theme.red) }
            if e.lockedOut { return ("lock.fill", "Transmit locked out after a safety trip (\(e.status?.txFault ?? "fault")). Check the radio is receiving, then Re-arm.", Theme.red) }
            if let k = e.kiwiTrouble, e.tab != .cw { return ("cable.connector.slash", "\(k.title). \(k.detail)", Theme.amber) }
            if e.status?.reconnecting == true, e.kiwiTrouble == nil { return ("cable.connector.slash", "Radio disconnected. Waiting for it to return; it will resume receiving only.", Theme.amber) }
            if e.stale { return ("questionmark.circle.fill", "No status from the engine for over 4 seconds. Check the radio.", Theme.amber) }
            if let b = e.status?.firmwareTxBlock, e.policy != "receive_only" { return ("cpu", "Transmit is off: \(b).", Theme.red) }
            if let r = e.status?.radioRefused { return ("exclamationmark.triangle.fill", "Last transmission: \(r)", Theme.amber) }
            if let w = e.txWarnings.first { return ("waveform.badge.exclamationmark", "Last transmission: \(w)", Theme.amber) }
            if let df = e.txOffsetTooHigh, e.policy != "receive_only" { return ("arrow.up.and.down.text.horizontal", "WSJT-X's TX offset is \(df) Hz. The nG filter rolls off above about 2100 Hz and passes nothing above 2404 Hz: set the TX offset to 2000 Hz or lower.", Theme.amber) }
            if let w = e.status?.driverWarning { return ("cable.connector.slash", w, Theme.amber) }
        }
        if let o = e.clockOffsetMs, abs(o) > 1000 {
            return ("clock.badge.exclamationmark", String(format: "This Mac's clock is %.1f s off UTC. FT8 needs under 1 s: System Settings → General → Date & Time.", abs(o) / 1000), Theme.amber)
        }
        switch e.policy {
        case "any_frequency": return ("exclamationmark.triangle.fill", "Transmit enabled on ANY frequency: no band or segment checks. You are responsible for every emission. Limit \(e.maxTx) s.", Theme.red)
        case "receive_only": return nil
        default:
            if e.myCall.trimmingCharacters(in: .whitespaces).isEmpty { return ("person.crop.circle.badge.exclamationmark", "Transmit is enabled but no callsign is set. Click “Set callsign” at the top right.", Theme.amber) }
            return nil
        }
    }
}

/// Callsign, grid and licence in one place, reachable from the top bar.
struct StationEditor: View {
    @Bindable var e: Engine
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Your station").font(.system(size: 14, weight: .semibold))
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 10) {
                GridRow {
                    Text("Callsign").foregroundStyle(Theme.text2)
                    TextField("e.g. W5ABC", text: $e.myCall).frame(width: 140).font(.system(size: 13, design: .monospaced))
                        .onSubmit { e.myCall = e.myCall.trimmingCharacters(in: .whitespaces).uppercased() }
                }
                GridRow {
                    Text("Grid").foregroundStyle(Theme.text2)
                    HStack {
                        TextField("e.g. EM28", text: $e.myGrid).frame(width: 90).font(.system(size: 13, design: .monospaced))
                        if !e.myGrid.isEmpty && !Maidenhead.valid(e.myGrid) { Text("not a grid").foregroundStyle(Theme.amber).font(.system(size: 11)) }
                    }
                }
                GridRow {
                    Text("Licence").foregroundStyle(Theme.text2)
                    Picker("", selection: $e.license) { ForEach(LicenseClass.allCases) { Text($0.name).tag($0) } }
                        .labelsHidden().frame(width: 160).disabled(e.running)
                }
            }
            Text(e.running ? "Stop the engine to change the licence class." : "Transmit is limited to: \(e.license.segmentsText)")
                .font(.system(size: 11)).foregroundStyle(Theme.text2).fixedSize(horizontal: false, vertical: true)
            Text("Used for messages to you, macros, distances, the map, PSK Reporter and logging. WSJT-X needs the same callsign in its own Settings → General.")
                .font(.system(size: 11)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
            HStack { Spacer(); Button("Done") { e.myCall = e.myCall.trimmingCharacters(in: .whitespaces).uppercased(); e.stationEditing = false }.keyboardShortcut(.defaultAction) }
        }
        .padding(16).frame(width: 360)
    }
}

struct StatusBar: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(spacing: 0) {
            HStack(spacing: 6) {
                Dot(color: e.receiving ? Theme.green : (e.running ? Theme.amber : Theme.text3))
                Text(radioText).font(.system(size: 12, weight: .semibold)).foregroundStyle(e.receiving ? Theme.green : Theme.text2)
            }
            sep
            Label(e.useKiwi ? "KiwiSDR \(e.kiwi?.name ?? "")" : e.simulate ? "simulated radio" : (e.status?.port ?? (e.port == "auto" ? "automatic" : (e.port.isEmpty ? "no device" : e.port))), systemImage: "cable.connector")
                .font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2).lineLimit(1)
            sep
            Label("SNR (avg): " + (avgSNR.map { String(format: "%+.0f dB", $0) } ?? "—"), systemImage: "chart.bar.fill").font(.system(size: 12))
            sep
            Label("Buffer: " + (e.status.map { $0.streaming ? "\($0.queue / 48) ms" : "idle" } ?? "—"), systemImage: "clock").font(.system(size: 12))
            sep
            Label("Radio clock: " + (e.status?.observedHz.map { String(format: "%+.4f%%", ($0 / 7812.5 - 1) * 100) } ?? "—"), systemImage: "waveform.path.ecg").font(.system(size: 12))
            sep
            Label("Mac clock: " + (e.clockOffsetMs.map { String(format: "%+.0f ms", $0) } ?? "—"), systemImage: "checkmark.seal")
                .font(.system(size: 12)).foregroundStyle((e.clockOffsetMs.map { abs($0) > 500 } ?? false) ? Theme.amber : Color.white)
            sep
            Label("CPU " + (e.cpu.map { String(format: "%.1f%%", $0) } ?? "—"), systemImage: "cpu").font(.system(size: 12))
            if e.fieldActive { sep; Label("Field mode", systemImage: "leaf.fill").font(.system(size: 12)).foregroundStyle(Theme.green) }
            if e.phase == .running, e.status?.warmingUp == true, e.status?.simulated == false, e.status?.kiwi == nil, let up = e.status?.radioUpS {
                sep; Label("Warming up · \(max(1, (900 - Int(up)) / 60)) min", systemImage: "thermometer.medium").font(.system(size: 12)).foregroundStyle(Theme.amber)
                    .help("The radio was reset when the port opened. Its crystal drifts for about 15 minutes while it warms up; decodes may slide a few hertz.")
            }
            Spacer()
            TimelineView(.periodic(from: .now, by: 1)) { ctx in
                Text(Self.utcTime.string(from: ctx.date) + " UTC").font(.system(size: 12.5, weight: .medium).monospacedDigit())
            }
        }
        .padding(.horizontal, 16)
        .frame(height: 32)
        .background(Theme.panel.opacity(0.7))
        .overlay(Rectangle().fill(Theme.border).frame(height: 1), alignment: .top)
    }
    var sep: some View { Rectangle().fill(Theme.border).frame(width: 1, height: 14).padding(.horizontal, 12) }
    var avgSNR: Double? {
        let cutoff = Date().addingTimeInterval(-e.period * 2 - 3)
        let s = e.decodes.filter { $0.received > cutoff }.map(\.snr)
        return s.isEmpty ? nil : Double(s.reduce(0, +)) / Double(s.count)
    }
    var radioText: String {
        if e.phase != .running { return e.phase == .stopped ? "Engine stopped" : "Engine starting" }
        if let k = e.kiwiTrouble { return k.ended ? "KiwiSDR unavailable" : "KiwiSDR reconnecting" }
        if let k = e.status?.kiwi { return e.status?.reconnecting == true ? "KiwiSDR reconnecting" : ((e.status?.connected ?? false) ? "KiwiSDR \(k)" : "KiwiSDR not connected") }
        if e.status?.reconnecting == true { return "(tr)uSDX reconnecting" }
        return e.status?.simulated == true ? "Simulated (tr)uSDX" : ((e.status?.connected ?? false) ? "(tr)uSDX Connected" : "(tr)uSDX not connected")
    }
}

// MARK: - Operate: left column

struct FrequencyDisplay: View {
    @Bindable var e: Engine
    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 6) {
                Button { e.freqEntry = String(format: "%.6f", Double(e.dial) / 1e6); e.freqEditing = true } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Text(mhz).font(.system(size: 34, weight: .semibold, design: .rounded).monospacedDigit())
                        Text(hz).font(.system(size: 26, weight: .regular, design: .rounded).monospacedDigit()).foregroundStyle(Color.white.opacity(0.85))
                        Text("MHz").font(.system(size: 15, weight: .medium)).foregroundStyle(Theme.text2)
                    }
                    .foregroundStyle(e.transmitting ? Theme.red : Color.white)
                    .lineLimit(1).minimumScaleFactor(0.7)
                }
                .buttonStyle(.plain)
                .help("Click to type a frequency")
                .popover(isPresented: $e.freqEditing) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Tune to (MHz)").font(.headline)
                        TextField("14.074000", text: $e.freqEntry).frame(width: 160).onSubmit(apply)
                        HStack { Spacer(); Button("Cancel") { e.freqEditing = false }; Button("Tune", action: apply).keyboardShortcut(.defaultAction) }
                    }
                    .padding(14)
                }
                Spacer(minLength: 0)
                VStack(spacing: 2) {
                    Button { e.tune(e.dial + e.tuneStep) } label: { Image(systemName: "chevron.up").frame(width: 20, height: 14) }
                    Button { e.tune(e.dial > e.tuneStep ? e.dial - e.tuneStep : e.dial) } label: { Image(systemName: "chevron.down").frame(width: 20, height: 14) }
                }
                .buttonStyle(.bordered).controlSize(.small)
                .disabled(e.transmitting)
                .contextMenu {
                    ForEach([UInt64(10), 100, 1000, 10000], id: \.self) { s in Button("Step \(s >= 1000 ? "\(s / 1000) kHz" : "\(s) Hz")") { e.tuneStep = s } }
                }
                .help("Tune by \(e.tuneStep) Hz (right-click to change the step)")
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset))
            HStack(spacing: 8) {
                Picker("", selection: Binding(get: { Band.of(e.dial)?.name ?? "" }, set: { n in if let b = Band.all.first(where: { $0.name == n }) { e.tune(band: b) } })) {
                    if Band.of(e.dial) == nil { Text("Out of band").tag("") }
                    ForEach(Band.all) { Text($0.label).tag($0.name) }
                }
                .labelsHidden()
                .disabled(e.transmitting)
                Text("USB").font(.system(size: 12.5, weight: .semibold)).padding(.horizontal, 12).padding(.vertical, 4)
                    .background(RoundedRectangle(cornerRadius: 6).stroke(Theme.border))
                    .help("The engine assumes upper sideband, as the digital modes use")
            }
        }
    }
    var mhz: String { let d = e.dial; return String(format: "%llu.%03llu", d / 1_000_000, (d / 1000) % 1000) }
    var hz: String { String(format: "%03llu", e.dial % 1000) }
    func apply() {
        e.freqEditing = false
        let t = e.freqEntry.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
        guard let v = Double(t) else { e.flash("Not a frequency"); return }
        e.tune(UInt64((v < 100 ? v * 1e6 : (v < 100_000 ? v * 1e3 : v)).rounded()))
    }
}

struct ModeCard: View {
    @Bindable var e: Engine
    var body: some View {
        Panel(title: "Mode", icon: "waveform.path", iconColor: Theme.cyan) {
            HStack(spacing: 6) {
                ForEach(Modes.plans, id: \.self) { m in
                    let on = e.activePlan == m
                    Button { e.selectMode(m) } label: {
                        Text(m).font(.system(size: 13, weight: .semibold)).frame(maxWidth: .infinity).padding(.vertical, 7)
                            .foregroundStyle(on ? Color.white : Theme.text2)
                            .background(RoundedRectangle(cornerRadius: 7).fill(on ? Theme.blue : Theme.inset))
                            .overlay(RoundedRectangle(cornerRadius: 7).stroke(on ? Theme.blue : Theme.border))
                    }
                    .buttonStyle(.plain)
                    .disabled(e.transmitting)
                }
            }
            Text(e.modeNote).font(.system(size: 10.5)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct TransmitCard: View {
    @Bindable var e: Engine
    var body: some View {
        Panel(title: "Transmit", icon: "dot.radiowaves.up.forward", iconColor: e.transmitting ? Theme.red : Theme.amber) {
            HStack(spacing: 12) {
                Button { e.halt() } label: {
                    Label("HALT TX", systemImage: "stop.circle.fill").font(.system(size: 15, weight: .heavy))
                        .frame(width: 136, height: 44)
                        .foregroundStyle(hot ? Color.white : Theme.text2)
                        .background(RoundedRectangle(cornerRadius: 9).fill(hot ? Theme.red : Theme.inset))
                        .overlay(RoundedRectangle(cornerRadius: 9).stroke(hot ? Theme.red : Theme.border, lineWidth: 1.5))
                }
                .buttonStyle(.plain)
                .keyboardShortcut(.escape, modifiers: [])
                .help("Stop any transmission now (Esc). Also tells WSJT-X to halt. WSJT-X does the keying; this app never starts a transmission.")
                VStack(alignment: .leading, spacing: 6) {
                    Toggle("Enable TX", isOn: $e.txEnabled).toggleStyle(.checkbox).disabled(e.running)
                    Text(state).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(stateColor).lineLimit(1)
                }
            }
            HStack {
                Text("Time limit").font(.system(size: 12))
                Spacer()
                Picker("", selection: $e.maxTx) {
                    ForEach([15, 30, 60, 120, 150, 300], id: \.self) { Text("\($0) s").tag($0) }
                    if ![15, 30, 60, 120, 150, 300].contains(e.maxTx) { Text("\(e.maxTx) s").tag(e.maxTx) }
                }
                .labelsHidden().frame(width: 90).disabled(e.running)
            }
            HStack {
                Text("Frequencies").font(.system(size: 12))
                Spacer()
                Text(e.txMode == .anyFrequency ? "ANY (operator)" : "\(e.license.short) data segments").font(.system(size: 12, weight: .medium))
                    .foregroundStyle(e.txMode == .anyFrequency ? Theme.red : Theme.text2)
            }
            if let p = e.status?.txPitchMaxHz {
                let clip = e.status?.txClipPct ?? 0
                Text(String(format: "Last over: tone up to %.0f Hz · clipping %.1f%%", p, clip))
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(p > 2050 || clip > 0.1 ? Theme.amber : Theme.text2)
            }
            if e.running { Text("Stop the engine to change transmit settings.").font(.system(size: 10.5)).foregroundStyle(Theme.text3) }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    var hot: Bool { e.transmitting || (e.wsjtxLive && (e.wsjtx?.txEnabled ?? false)) }
    var state: String {
        if e.transmitting { return "TRANSMITTING" }
        if e.lockedOut { return "Locked out (Re-arm)" }
        switch e.policy { case "receive_only": return "Receive only"; case "any_frequency": return "Armed · any frequency"; default: return "Armed · data segments" }
    }
    var stateColor: Color { e.transmitting || e.lockedOut ? Theme.red : (e.policy == "receive_only" ? Theme.text2 : Theme.amber) }
}

struct AudioCard: View {
    @Bindable var e: Engine
    var body: some View {
        Panel(title: "Audio", icon: "speaker.wave.2.fill", iconColor: Theme.cyan) {
            meter("RX", e.status?.rxLevelDbfs)
            meter("TX", e.status?.txLevelDbfs)
            HStack(spacing: 8) {
                Toggle(isOn: $e.monitorOn) { Label("Monitor", systemImage: "headphones") }.toggleStyle(.checkbox)
                    .help("Play the radio's receive audio on this Mac")
                Slider(value: $e.monitorVolume, in: 0...1).controlSize(.mini).disabled(!e.monitorOn)
            }
            HStack(spacing: 8) {
                Text("AGC").font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 30, alignment: .leading)
                Picker("", selection: Binding(get: { e.agcMode }, set: { e.setAGC($0) })) {
                    Text("Radio").tag(-1); Text("Off").tag(0); Text("On").tag(1); Text("DIGI").tag(2)
                }
                .pickerStyle(.segmented).labelsHidden().controlSize(.small)
                .help("nG receive AGC (GT command). DIGI suits FT8 and WSPR. “Radio” leaves the radio's own setting.")
            }
            HStack(spacing: 8) {
                Text("Vol").font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 30, alignment: .leading)
                Slider(value: Binding(get: { Double(max(e.rxVolume, 0)) }, set: { e.setVolume(Int($0.rounded())) }), in: 0...31, step: 1).controlSize(.mini)
                Text(e.rxVolume < 0 ? "radio" : "\(e.rxVolume)").font(.system(size: 10.5).monospacedDigit()).foregroundStyle(Theme.text2).frame(width: 36, alignment: .trailing)
            }
            .help("Radio receive volume (AG0, 0 to 31). It sets the level of the audio the engine receives as well as the speaker.")
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    func meter(_ label: String, _ v: Double?) -> some View {
        HStack(spacing: 8) {
            Text(label).font(.system(size: 11)).foregroundStyle(Theme.text2).frame(width: 22, alignment: .leading)
            LevelMeter(dbfs: v).frame(height: 9)
            Text(v.map { String(format: "%.0f dBFS", $0) } ?? "—").font(.system(size: 10.5).monospacedDigit()).foregroundStyle(Theme.text2).frame(width: 60, alignment: .trailing)
        }
    }
}

// MARK: - Operate: band scope

/// Shared horizontal frame for everything stacked in the scope (band map, spectrum, frequency axis, waterfall):
/// the plot runs from `gutter` to `width - trailing`, so a frequency sits at the same x in each of them.
enum Scope {
    static let gutter: CGFloat = 58
    static let trailing: CGFloat = 16   // room for the waterfall's colour bar
}

/// Whole-band strip above the scope: your licence's data segments, label blocks for known activity, and a yellow
/// bracket for what the radio is hearing now. Click a block to tune to it (and pick its mode); click the scale to
/// put that frequency in the middle of the waterfall.
struct BandMap: View {
    @Bindable var e: Engine
    static let rowH: CGFloat = 19, scaleH: CGFloat = 22
    var body: some View {
        if let band = Band.of(e.dial) {
            let markers = BandMarker.on(band)
            GeometryReader { g in
                let w = g.size.width
                let span = Double(band.highHz - band.lowHz)
                let x: (UInt64) -> CGFloat = { hz in w * CGFloat(Double(Int64(hz) - Int64(band.lowHz)) / span) }
                let placed = Self.layout(markers, x: x, width: w)
                let rows = (placed.map(\.row).max() ?? 0) + 1
                let blocksH = CGFloat(rows) * Self.rowH + 4
                ZStack(alignment: .topLeading) {
                    Canvas { ctx, size in
                        let top = blocksH
                        // band background and your licence's data segments
                        ctx.fill(Path(CGRect(x: 0, y: top, width: size.width, height: Self.scaleH)), with: .color(Color.white.opacity(0.06)))
                        for (lo, hi) in e.license.segments where hi > band.lowHz && lo < band.highHz {
                            let a = max(0, x(max(lo, band.lowHz))), b = min(size.width, x(min(hi, band.highHz)))
                            ctx.fill(Path(CGRect(x: a, y: top, width: b - a, height: 4)), with: .color(Theme.green.opacity(0.55)))
                        }
                        // ticks and labels
                        let step = Self.tickStep(span)
                        var t = (band.lowHz / step + 1) * step
                        while t < band.highHz {
                            let xx = x(t)
                            ctx.stroke(Path { p in p.move(to: CGPoint(x: xx, y: top + 4)); p.addLine(to: CGPoint(x: xx, y: top + 10)) }, with: .color(.white.opacity(0.45)), lineWidth: 1)
                            ctx.draw(Text(String(format: step >= 100_000 ? "%.1f" : "%.2f", Double(t) / 1e6)).font(.system(size: 10).monospacedDigit()).foregroundColor(.white.opacity(0.65)),
                                     at: CGPoint(x: xx, y: top + 16))
                            t += step
                        }
                        // stalks from each block down to the scale
                        for p in placed {
                            let y0 = CGFloat(p.row) * Self.rowH + Self.rowH - 2
                            ctx.stroke(Path { q in q.move(to: CGPoint(x: p.x, y: y0)); q.addLine(to: CGPoint(x: p.x, y: top + 4)) }, with: .color(p.color.opacity(0.8)), lineWidth: 1)
                        }
                        // what the radio hears now: dial to dial + 3.9 kHz (at least a few pixels wide)
                        let a = x(e.dial), b = max(a + 6, x(e.dial + UInt64(Engine.spanHz)))
                        ctx.stroke(Path { q in q.move(to: CGPoint(x: a, y: top + 9)); q.addLine(to: CGPoint(x: a, y: top + 1)); q.addLine(to: CGPoint(x: b, y: top + 1)); q.addLine(to: CGPoint(x: b, y: top + 9)) },
                                   with: .color(Theme.amber), lineWidth: 2.5)
                        if let hv = e.bandMapHoverHz {
                            let xx = x(hv)
                            ctx.stroke(Path { q in q.move(to: CGPoint(x: xx, y: top)); q.addLine(to: CGPoint(x: xx, y: top + Self.scaleH)) }, with: .color(.white.opacity(0.6)), lineWidth: 1)
                        }
                    }
                    // click the scale to tune
                    Color.clear.contentShape(Rectangle())
                        .frame(height: Self.scaleH).offset(y: blocksH)
                        .onContinuousHover { phase in
                            if case .active(let pt) = phase { e.bandMapHoverHz = band.lowHz + UInt64(max(0, min(span, Double(pt.x / w) * span))) } else { e.bandMapHoverHz = nil }
                        }
                        .onTapGesture { pt in
                            let f = Double(band.lowHz) + Double(pt.x / w) * span
                            let dial = UInt64(((f - Engine.spanHz / 2) / 100).rounded()) * 100   // clicked frequency lands mid-waterfall
                            e.tune(max(band.lowHz, dial))
                        }
                        .help(e.bandMapHoverHz.map { String(format: "Click to listen around %.3f MHz", Double($0) / 1e6) } ?? "Click to tune")
                    Color.clear.preference(key: RowsKey.self, value: rows)
                    ForEach(placed, id: \.marker.id) { p in
                        Button { e.tune(marker: p.marker) } label: {
                            Text(p.marker.label).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Color.black.opacity(0.85))
                                .padding(.horizontal, 5).frame(height: Self.rowH - 4)
                                .background(RoundedRectangle(cornerRadius: 3).fill(p.color))
                                .overlay(RoundedRectangle(cornerRadius: 3).stroke(Color.black.opacity(0.35)))
                        }
                        .buttonStyle(.plain)
                        .help(String(format: "%@ · %.4f MHz — click to tune", p.marker.label, Double(p.marker.hz) / 1e6))
                        .position(x: p.x, y: CGFloat(p.row) * Self.rowH + Self.rowH / 2)
                    }
                }
            }
            .frame(height: CGFloat(e.bandMapRows) * Self.rowH + 4 + Self.scaleH)
            .onPreferenceChange(RowsKey.self) { e.bandMapRows = max(1, $0) }
        }
    }
    struct RowsKey: PreferenceKey { static let defaultValue = 1; static func reduce(value: inout Int, nextValue: () -> Int) { value = max(value, nextValue()) } }
    struct Placed { let marker: BandMarker; let x: CGFloat; let row: Int; let color: Color }
    static func color(_ k: BandMarker.Kind) -> Color {
        switch k { case .digital: Color(red: 0.45, green: 0.95, blue: 0.80); case .beacon: Color(red: 1.0, green: 0.82, blue: 0.35); case .image: Color(red: 0.78, green: 0.66, blue: 1.0) }
    }
    /// Greedy rows so blocks never overlap; the bottom row is filled first, like a band map.
    static func layout(_ ms: [BandMarker], x: (UInt64) -> CGFloat, width: CGFloat) -> [Placed] {
        var ends: [CGFloat] = []; var out: [Placed] = []
        for m in ms {
            let cx = max(4, min(width - 4, x(m.hz)))
            let half = (CGFloat(m.label.count) * 6.6 + 12) / 2
            var row = 0
            while row < ends.count && ends[row] > cx - half - 4 { row += 1 }
            if row == ends.count { ends.append(0) }
            ends[row] = cx + half
            out.append(Placed(marker: m, x: min(max(cx, half), width - half), row: row, color: color(m.kind)))
        }
        let n = max(1, ends.count)
        return out.map { Placed(marker: $0.marker, x: $0.x, row: n - 1 - $0.row, color: $0.color) }
    }
    static func tickStep(_ span: Double) -> UInt64 {
        for s: UInt64 in [5_000, 10_000, 25_000, 50_000, 100_000, 250_000] where span / Double(s) <= 9 { return s }
        return 500_000
    }
}

struct BandScope: View {
    @Bindable var e: Engine
    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 10) {
                HStack(spacing: 2) {
                    ForEach(0..<3, id: \.self) { i in
                        let t = ["Spectrum", "Waterfall", "Combined"][i]
                        Button { e.viewMode = i } label: {
                            Text(t).font(.system(size: 13, weight: .semibold)).padding(.horizontal, 22).padding(.vertical, 6)
                                .foregroundStyle(e.viewMode == i ? Color.white : Theme.text2)
                                .background(RoundedRectangle(cornerRadius: 7).fill(e.viewMode == i ? Theme.blue : Color.clear))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(2).background(RoundedRectangle(cornerRadius: 9).fill(Theme.inset))
                Spacer()
                chip("Span", "3.9 kHz (USB)").help("The radio sends 0–3.9 kHz of audio above the dial")
                Menu {
                    Button("Auto") { e.autoScale = true }
                    Divider()
                    ForEach([-20.0, -40, -60, -80], id: \.self) { r in Button(String(format: "Top %.0f dBFS", r)) { e.autoScale = false; e.specRef = r } }
                } label: { chip("Level", e.autoScale ? "Auto" : String(format: "%.0f dBFS", e.specRef)) }
                .menuStyle(.borderlessButton).fixedSize()
                Menu {
                    Button("Off") { e.averaging = 0 }; Button("Fast") { e.averaging = 0.4 }; Button("Medium") { e.averaging = 0.7 }; Button("Slow") { e.averaging = 0.9 }
                } label: { chip("Averaging", e.averaging < 0.05 ? "Off" : (e.averaging < 0.5 ? "Fast" : (e.averaging < 0.8 ? "Medium" : "Slow"))) }
                .menuStyle(.borderlessButton).fixedSize()
                Menu {
                    ForEach(0..<Engine.paletteNames.count, id: \.self) { i in Button(Engine.paletteNames[i]) { e.palette = i } }
                    Divider()
                    Toggle("Peak hold", isOn: $e.peakHold); Toggle("Callsign labels", isOn: $e.signalLabels)
                    Divider()
                    Button("Waterfall: fast (1 min)") { e.speed = 0 }; Button("Waterfall: normal (3 min)") { e.speed = 1 }; Button("Waterfall: slow (6 min)") { e.speed = 2 }
                } label: { chip("Display", Engine.paletteNames[max(0, min(e.palette, Engine.paletteNames.count - 1))]) }
                .menuStyle(.borderlessButton).fixedSize()
            }
            HStack(alignment: .bottom, spacing: 0) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(Band.of(e.dial)?.name ?? "").font(.system(size: 12, weight: .semibold))
                    Text("band").font(.system(size: 10)).foregroundStyle(Theme.text3)
                }
                .frame(width: Scope.gutter, alignment: .leading).padding(.bottom, 2)
                BandMap(e: e).padding(.trailing, Scope.trailing)
            }
            .padding(.bottom, 6)
            .overlay(alignment: .bottom) { Rectangle().fill(Theme.border).frame(height: 1) }
            GeometryReader { g in
                let axis: CGFloat = 20
                let h = g.size.height - axis
                VStack(spacing: 0) {
                    if e.viewMode != 1 { SpectrumCanvas(e: e).frame(height: e.viewMode == 0 ? h : max(110, h * 0.36)) }
                    FrequencyAxis(dial: e.dial).frame(height: axis).padding(.leading, Scope.gutter).padding(.trailing, Scope.trailing)
                    if e.viewMode != 0 {
                        HStack(spacing: 0) {
                            TimeGutter(times: e.rowTimes).frame(width: Scope.gutter)
                            ZStack {
                                Rectangle().fill(Color(red: 0.02, green: 0.03, blue: 0.12))
                                if let img = e.waterfall {
                                    Image(decorative: img, scale: 1).resizable().interpolation(.medium)
                                } else {
                                    Text(e.kiwiTrouble?.title ?? (e.running ? "Waiting for receive audio…" : "Start the engine to see the band")).foregroundStyle(Theme.text2)
                                }
                            }
                            .clipShape(RoundedRectangle(cornerRadius: 4))
                            RoundedRectangle(cornerRadius: 3).fill(LinearGradient(gradient: Engine.gradient(e.palette), startPoint: .bottom, endPoint: .top))
                                .frame(width: Scope.trailing - 8).padding(.leading, 8)
                        }
                    }
                }
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.border))
    }
    func chip(_ k: String, _ v: String) -> some View {
        HStack(spacing: 6) {
            Text(k + ":").foregroundStyle(Theme.text2)
            Text(v)
        }
        .font(.system(size: 12.5))
        .padding(.horizontal, 12).padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 7).fill(Theme.inset))
        .overlay(RoundedRectangle(cornerRadius: 7).stroke(Theme.border))
    }
}

// MARK: - Operate: decodes, messages, band activity, detail

struct ActivityArea: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(spacing: 8) {
                HStack(spacing: 10) {
                    HStack(spacing: 2) {
                        ForEach(0..<3, id: \.self) { i in
                            let t = ["Decode", "Messages", "Band Activity"][i]
                            Button { e.activityTab = i } label: {
                                Text(t + (i == 1 && mine.count > 0 ? " (\(mine.count))" : "")).font(.system(size: 13, weight: .semibold))
                                    .padding(.horizontal, 18).padding(.vertical, 6)
                                    .foregroundStyle(e.activityTab == i ? Color.white : Theme.text2)
                                    .background(RoundedRectangle(cornerRadius: 7).fill(e.activityTab == i ? Theme.blue : Color.clear))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(2).background(RoundedRectangle(cornerRadius: 9).fill(Theme.inset))
                    Spacer()
                    header
                }
                switch e.activityTab {
                case 0: DecodeTable(e: e, rows: e.decodes)
                case 1:
                    VStack(spacing: 8) {
                        DecodeTable(e: e, rows: mine, empty: e.myCall.isEmpty ? "Set your callsign in Settings to see messages to you." : "No messages to or from \(e.myCall.uppercased()) yet.")
                        Composer(e: e)
                    }
                default: BandActivityTable(e: e)
                }
            }
            DetailCard(e: e).frame(width: 300)
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.border))
    }
    var mine: [Decode] {
        let me = e.myCall.uppercased()
        guard !me.isEmpty else { return [] }
        return e.decodes.filter { $0.addressedTo(me) || $0.sender?.call.uppercased() == me }
    }
    var header: some View {
        TimelineView(.periodic(from: .now, by: e.fieldActive ? 1 : 0.5)) { ctx in
            let p = e.period
            let left = p - ctx.date.timeIntervalSince1970.truncatingRemainder(dividingBy: p)
            let cutoff = ctx.date.addingTimeInterval(-p * 2 - 3)
            let dts = e.decodes.filter { $0.received > cutoff && !$0.wspr }.map(\.dt)
            let dt = dts.isEmpty ? nil : dts.reduce(0, +) / Double(dts.count)
            HStack(spacing: 8) {
                Dot(color: e.wsjtxLive ? Theme.green : Theme.text3, size: 8)
                Text(e.wsjtxLive ? "Decoding \(e.currentMode)" : "WSJT-X not heard")
                Text("·").foregroundStyle(Theme.text3)
                Text(String(format: "%.0f s", p))
                Text("·").foregroundStyle(Theme.text3)
                Text("Δt: " + (dt.map { String(format: "%.1f s", $0) } ?? "—"))
                Text("·").foregroundStyle(Theme.text3)
                Text(String(format: "next %.0f s", left)).foregroundStyle(Theme.green)
            }
            .font(.system(size: 12.5).monospacedDigit())
        }
    }
}

struct DecodeTable: View {
    @Bindable var e: Engine
    let rows: [Decode]
    var empty: String? = nil
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                col("UTC", 80); col("SNR (dB)", 70, .trailing); col("Δt (s)", 60, .trailing); col("Freq (Hz)", 80, .trailing)
                Text("Message").frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 26)
            }
            .font(.system(size: 12)).foregroundStyle(Theme.text2).padding(.vertical, 6).padding(.horizontal, 10)
            .background(Theme.inset)
            if rows.isEmpty {
                Text(empty ?? (e.wsjtxEnabled ? "Waiting for WSJT-X decodes on UDP :\(e.wsjtxPort). In WSJT-X: Settings → Reporting → UDP Server 127.0.0.1 port \(e.wsjtxPort), and tick Accept UDP requests."
                               : "WSJT-X UDP is off (Settings → Network)."))
                    .font(.system(size: 12)).foregroundStyle(Theme.text2).padding(12).frame(maxWidth: .infinity, alignment: .leading)
                Spacer(minLength: 0)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 0) { ForEach(rows) { d in row(d).id(d.id) } }
                    }
                    .onAppear { if let l = rows.last { proxy.scrollTo(l.id, anchor: .bottom) } }
                    .onChange(of: rows.last?.id) { _, id in if let id = id { proxy.scrollTo(id, anchor: .bottom) } }
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset.opacity(0.5)))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
    func row(_ d: Decode) -> some View {
        let mine = d.addressedTo(e.myCall)
        let sel = e.selected == d.id
        let bg: Color = sel ? Color(red: 0.1, green: 0.5, blue: 0.15) : (mine ? Theme.red.opacity(0.22) : (d.isCQ ? Theme.green.opacity(0.1) : Color.clear))
        return HStack(spacing: 0) {
            Text(d.utc).frame(width: 80, alignment: .leading)
            Text(verbatim: String(d.snr)).frame(width: 70, alignment: .trailing)
            Text(String(format: "%.1f", d.dt)).frame(width: 60, alignment: .trailing)
            Text(verbatim: String(d.df)).frame(width: 80, alignment: .trailing)
            Text(d.message.split(separator: " ").joined(separator: "   ")).frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 26)
                .foregroundStyle(sel ? Color.white : (mine ? Theme.red : (d.isCQ ? Theme.green : Color.white)))
                .opacity(d.lowConfidence ? 0.6 : 1)
        }
        .font(.system(size: 13, design: .monospaced))
        .padding(.vertical, 4).padding(.horizontal, 10)
        .background(RoundedRectangle(cornerRadius: 4).fill(bg))
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { e.selected = d.id; e.reply(to: d) }
        .onTapGesture { e.selected = d.id }
        .help(d.wspr ? "WSPR spot" : "Click for details; double-click to call (Reply to WSJT-X; needs transmit enabled)")
    }
}

struct BandActivityTable: View {
    @Bindable var e: Engine
    var compact = false
    var body: some View {
        let list = e.stations.values.sorted { $0.last > $1.last }
        let w: [CGFloat] = compact ? [82, 52, 36, 46, 44, 56] : [110, 70, 50, 70, 70, 80]
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                col("Callsign", w[0]); col("Grid", w[1]); col("dB", w[2], .trailing); col("Freq", w[3], .trailing); col("Mode", w[4], .trailing); col("km", w[5], .trailing)
                if !compact { col("Heard", 80, .trailing) }
                Spacer(minLength: 0)
            }
            .font(.system(size: 12)).foregroundStyle(Theme.text2).padding(.vertical, 6).padding(.horizontal, 10).background(Theme.inset)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(list) { s in
                        HStack(spacing: 0) {
                            Text(s.call).frame(width: w[0], alignment: .leading)
                            Text(s.grid ?? "").frame(width: w[1], alignment: .leading)
                            Text(verbatim: String(s.snr)).frame(width: w[2], alignment: .trailing)
                            Text(verbatim: String(s.df)).frame(width: w[3], alignment: .trailing)
                            Text(s.mode).frame(width: w[4], alignment: .trailing)
                            Text(s.grid.flatMap { Maidenhead.distanceKm(e.myGrid, $0) }.map { String(format: "%.0f", $0) } ?? "").frame(width: w[5], alignment: .trailing)
                            if !compact { Text("×\(s.count)").frame(width: 80, alignment: .trailing).foregroundStyle(Theme.text2) }
                            Spacer(minLength: 0)
                        }
                        .font(.system(size: compact ? 12 : 13, design: .monospaced)).padding(.vertical, 4).padding(.horizontal, 10)
                    }
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.inset.opacity(0.5)))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
}

struct Composer: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(spacing: 6) {
            Menu {
                ForEach(e.macros, id: \.self) { m in Button(e.expand(m).isEmpty ? m : e.expand(m)) { e.message = e.expand(m) } }
            } label: { Label("Macros", systemImage: "text.bubble") }
            .menuStyle(.borderlessButton).fixedSize()
            TextField("CQ \(e.myCall.isEmpty ? "CALL" : e.myCall.uppercased()) \(e.myGrid.isEmpty ? "GRID" : String(e.myGrid.prefix(4)).uppercased())", text: $e.message)
                .textFieldStyle(.roundedBorder).font(.system(size: 13, design: .monospaced))
                .onSubmit { e.freeText(e.message, send: false) }
            Button("Set") { e.freeText(e.message, send: false) }.help("Put this in WSJT-X's free-text message (Tx5)")
            Button { e.freeText(e.message, send: true) } label: { Image(systemName: "play.fill") }
                .help("Queue it in WSJT-X for the next transmit period (WSJT-X's Enable Tx still applies)")
        }
    }
}

struct DetailCard: View {
    @Bindable var e: Engine
    var body: some View {
        let d = current
        VStack(alignment: .leading, spacing: 10) {
            if let d = d {
                Text(d.message.split(separator: " ").joined(separator: "   ")).font(.system(size: 17, weight: .bold, design: .monospaced)).lineLimit(1).minimumScaleFactor(0.6)
                Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 5) {
                    kv("SNR:", "\(d.snr) dB"); kv("Δt:", String(format: "%.1f s", d.dt)); kv("Freq:", "\(d.df) Hz"); kv("Mode:", d.mode)
                    if let s = d.sender {
                        let grid = s.grid ?? e.stations[s.call]?.grid
                        kv("Grid:", grid ?? "—")
                        if let g = grid, let km = Maidenhead.distanceKm(e.myGrid, g) { kv("Distance:", String(format: "%.0f km", km)) }
                        if let info = e.lookups[s.call] {
                            kv("Name:", info.name); kv("QTH:", info.location)
                            if !info.licence.isEmpty { kv("Class:", info.licence) }
                        }
                    }
                }
                .font(.system(size: 12.5))
                Spacer(minLength: 0)
                HStack(spacing: 8) {
                    Button { e.reply(to: d) } label: { Label("Call", systemImage: "phone.arrow.up.right") }
                        .disabled(e.policy == "receive_only" || d.wspr)
                        .help(e.policy == "receive_only" ? "Enable transmit to call stations" : "Reply to this station in WSJT-X")
                    Button { e.logManually(d) } label: { Label("Log QSO", systemImage: "plus") }.buttonStyle(.borderedProminent).tint(Theme.blue)
                    Button { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(d.message, forType: .string) } label: { Label("Copy", systemImage: "doc.on.doc") }
                }
                .controlSize(.regular)
            } else {
                Text("No decode selected").font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.text2)
                Text("Click a decode to see details, look up the callsign and log it.").font(.system(size: 12)).foregroundStyle(Theme.text3)
                Spacer(minLength: 0)
            }
        }
        .padding(14)
        .frame(maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.inset))
        .overlay(alignment: .leading) { RoundedRectangle(cornerRadius: 2).fill(Theme.green).frame(width: 3).padding(.vertical, 10) }
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.green.opacity(0.35)))
        .onChange(of: d?.sender?.call) { _, c in if let c = c { e.lookup(c) } }
        .onAppear { if let c = d?.sender?.call { e.lookup(c) } }
    }
    var current: Decode? {
        if let id = e.selected, let d = e.decodes.last(where: { $0.id == id }) { return d }
        return e.decodes.last(where: { $0.isCQ })
    }
    @ViewBuilder func kv(_ k: String, _ v: String) -> some View { GridRow { Text(k).foregroundStyle(Theme.text2); Text(v).lineLimit(1) } }
}

struct OperateTab: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ScrollView {
                VStack(spacing: 12) {
                    Panel(title: "Radio", icon: "dot.radiowaves.left.and.right", iconColor: Theme.cyan) { FrequencyDisplay(e: e) }.fixedSize(horizontal: false, vertical: true)
                    ModeCard(e: e)
                    TransmitCard(e: e)
                    AudioCard(e: e)
                }
            }
            .scrollIndicators(.never)
            .frame(width: 330)
            VStack(spacing: 12) {
                BandScope(e: e).frame(minHeight: 330)
                ActivityArea(e: e).frame(height: 300)
            }
        }
    }
}

// MARK: - Map

struct Pin: Identifiable {
    let id: String
    let lat: Double
    let lon: Double
    let snr: Int?
}

/// World map drawn with Canvas from bundled Natural Earth outlines: works offline, no map service needed.
/// Equirectangular, latitudes 75 N to 58 S. Night side shaded from the computed solar terminator.
struct WorldMap: View {
    @Bindable var e: Engine
    static let north = 75.0, south = -58.0
    var body: some View {
        let heard: [Pin] = e.stations.values.compactMap { s in
            guard let g = s.grid, let c = Maidenhead.coordinate(g) else { return nil }
            return Pin(id: "rx-" + s.call, lat: c.lat, lon: c.lon, snr: s.snr)
        }
        var seen = Set<String>()
        var spots: [Pin] = []
        for s in e.spots where !seen.contains(s.receiver) {
            if let c = Maidenhead.coordinate(String(s.locator.prefix(6))) ?? Maidenhead.coordinate(String(s.locator.prefix(4))) {
                seen.insert(s.receiver)
                spots.append(Pin(id: "sp-" + s.receiver, lat: c.lat, lon: c.lon, snr: s.snr))
            }
        }
        let home = Maidenhead.coordinate(e.myGrid)
        return TimelineView(.periodic(from: .now, by: 60)) { ctx in
            Canvas { g, size in draw(g, size, ctx.date, heard, spots, home) }
        }
        .background(Color(red: 0.035, green: 0.06, blue: 0.11))
    }
    func point(_ lat: Double, _ lon: Double, _ size: CGSize) -> CGPoint {
        CGPoint(x: (lon + 180) / 360 * size.width, y: (Self.north - lat) / (Self.north - Self.south) * size.height)
    }
    func draw(_ g: GraphicsContext, _ size: CGSize, _ date: Date, _ heard: [Pin], _ spots: [Pin], _ home: (lat: Double, lon: Double)?) {
        // graticule every 30 degrees
        var grid = Path()
        for lon in stride(from: -150.0, through: 150, by: 30) { grid.move(to: point(Self.north, lon, size)); grid.addLine(to: point(Self.south, lon, size)) }
        for lat in stride(from: -30.0, through: 60, by: 30) { grid.move(to: point(lat, -180, size)); grid.addLine(to: point(lat, 180, size)) }
        g.stroke(grid, with: .color(.white.opacity(0.06)), lineWidth: 1)
        // land
        var land = Path()
        for ring in WorldLand.polygons where ring.count > 2 {
            land.move(to: point(ring[0].lat, ring[0].lon, size))
            for p in ring.dropFirst() { land.addLine(to: point(p.lat, p.lon, size)) }
            land.closeSubpath()
        }
        g.fill(land, with: .color(Color(red: 0.13, green: 0.19, blue: 0.27)))
        g.stroke(land, with: .color(Color(red: 0.32, green: 0.45, blue: 0.6).opacity(0.7)), lineWidth: 0.7)
        // night side: for each longitude, the terminator latitude; shade toward the dark pole
        let sun = GreyLine.subsolar(date)
        let dec = (abs(sun.lat) < 0.1 ? 0.1 : sun.lat) * .pi / 180
        var night = Path()
        let poleLat = sun.lat > 0 ? Self.south : Self.north
        night.move(to: point(poleLat, -180, size))
        for lon in stride(from: -180.0, through: 180, by: 2) {
            let h = (lon - sun.lon) * .pi / 180
            let lat = atan(-cos(h) / tan(dec)) * 180 / .pi
            night.addLine(to: point(max(Self.south, min(Self.north, lat)), lon, size))
        }
        night.addLine(to: point(poleLat, 180, size)); night.closeSubpath()
        g.fill(night, with: .color(.black.opacity(0.38)))
        let sp = point(sun.lat, sun.lon, size)
        g.fill(Path(ellipseIn: CGRect(x: sp.x - 5, y: sp.y - 5, width: 10, height: 10)), with: .color(Theme.amber.opacity(0.8)))
        // paths from home to stations that hear us, then markers
        if let h = home {
            let hp = point(h.lat, h.lon, size)
            var lines = Path()
            for p in spots { lines.move(to: hp); lines.addLine(to: point(p.lat, p.lon, size)) }
            g.stroke(lines, with: .color(Theme.purple.opacity(0.35)), lineWidth: 1)
        }
        for p in heard {
            let c = point(p.lat, p.lon, size)
            let col: Color = (p.snr ?? -30) >= -5 ? Theme.green : ((p.snr ?? -30) >= -15 ? Theme.amber : Theme.red)
            g.fill(Path(ellipseIn: CGRect(x: c.x - 3.5, y: c.y - 3.5, width: 7, height: 7)), with: .color(col))
        }
        for p in spots {
            let c = point(p.lat, p.lon, size)
            g.stroke(Path(ellipseIn: CGRect(x: c.x - 4.5, y: c.y - 4.5, width: 9, height: 9)), with: .color(Theme.purple), lineWidth: 2)
        }
        if let h = home {
            let c = point(h.lat, h.lon, size)
            g.fill(Path(ellipseIn: CGRect(x: c.x - 5, y: c.y - 5, width: 10, height: 10)), with: .color(Theme.amber))
            g.stroke(Path(ellipseIn: CGRect(x: c.x - 8, y: c.y - 8, width: 16, height: 16)), with: .color(Theme.amber.opacity(0.6)), lineWidth: 1.5)
        }
    }
}

struct MapTab: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 16) {
                    Label("Heard by you (\(e.stations.values.filter { $0.grid != nil }.count))", systemImage: "circle.fill").foregroundStyle(Theme.green)
                    Label("Hearing you, PSK Reporter (\(Set(e.spots.map(\.receiver)).count))", systemImage: "circle").foregroundStyle(Theme.purple)
                    Label("Night side", systemImage: "moon.fill").foregroundStyle(Theme.text2)
                    Label("Sun", systemImage: "sun.max.fill").foregroundStyle(Theme.amber)
                    Spacer()
                }
                .font(.system(size: 12))
                WorldMap(e: e).clipShape(RoundedRectangle(cornerRadius: 10))
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 12).fill(Theme.panel))
            .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.border))
            VStack(spacing: 12) {
                SolarPanel(e: e)
                PSKPanel(e: e)
                Panel(title: "Band Activity (\(Band.of(e.dial)?.name ?? "—"))", icon: "dot.radiowaves.left.and.right", iconColor: Theme.green) { BandActivityTable(e: e, compact: true) }
            }
            .frame(width: 400)
        }
    }
}

struct SolarPanel: View {
    @Bindable var e: Engine
    var body: some View {
        Panel(title: "Conditions", icon: "sun.max.fill", iconColor: Theme.amber,
              accessory: AnyView(Text("hamqsl.com").font(.system(size: 10.5)).foregroundStyle(Theme.text3))) {
            if let s = e.solar {
                HStack(spacing: 14) { kv("SFI", s.flux); kv("SSN", s.sunspots); kv("A", s.aIndex); kv("K", s.kIndex); kv("X-ray", s.xray) }
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 3) {
                    GridRow { Text("Bands").foregroundStyle(Theme.text2); Text("Day").foregroundStyle(Theme.text2); Text("Night").foregroundStyle(Theme.text2) }
                    ForEach(s.bands.keys.sorted(), id: \.self) { k in
                        GridRow { Text(k); cond(s.bands[k]?.day ?? ""); cond(s.bands[k]?.night ?? "") }
                    }
                }
                .font(.system(size: 12))
                Text("Geomagnetic: \(s.geomag) · \(s.updated)").font(.system(size: 10.5)).foregroundStyle(Theme.text3).lineLimit(1)
            } else {
                Text(e.solarEnabled ? "Loading solar data…" : "Solar data is off (Settings).").font(.system(size: 12)).foregroundStyle(Theme.text2)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    func kv(_ k: String, _ v: String) -> some View { VStack(spacing: 1) { Text(k).font(.system(size: 10.5)).foregroundStyle(Theme.text2); Text(v.isEmpty ? "—" : v).font(.system(size: 14, weight: .semibold).monospacedDigit()) } }
    func cond(_ v: String) -> some View { Text(v.isEmpty ? "—" : v).foregroundStyle(v == "Good" ? Theme.green : (v == "Fair" ? Theme.amber : (v == "Poor" ? Theme.red : Theme.text2))) }
}

struct PSKPanel: View {
    @Bindable var e: Engine
    var body: some View {
        Panel(title: "Who hears me", icon: "ear", iconColor: Theme.purple,
              accessory: AnyView(Text("PSK Reporter · last hour").font(.system(size: 10.5)).foregroundStyle(Theme.text3))) {
            if !e.pskEnabled {
                Text("PSK Reporter is off (Settings).").font(.system(size: 12)).foregroundStyle(Theme.text2)
            } else if !Callsign.looksLike(e.myCall.uppercased()) {
                Text("Set your callsign in Settings to see who receives your signal.").font(.system(size: 12)).foregroundStyle(Theme.text2)
            } else {
                HStack(spacing: 18) {
                    stat("Reports", "\(e.spots.count)")
                    stat("Stations", "\(Set(e.spots.map(\.receiver)).count)")
                    stat("Best DX", e.bestSpotKm.map { String(format: "%.0f km", $0) } ?? "—")
                }
                if !heardBy.isEmpty {
                    Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 3) {
                        GridRow { Text("Heard by"); Text("Distance"); Text("SNR"); Text("Band"); Text("Ago") }
                            .font(.system(size: 10.5)).foregroundStyle(Theme.text3)
                        ForEach(heardBy, id: \.receiver) { r in
                            GridRow {
                                Text(verbatim: r.receiver).font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                                Text(Maidenhead.distanceKm(e.myGrid, String(r.locator.prefix(6))).map { String(format: "%.0f km", $0) } ?? r.locator)
                                Text(r.snr.map { String(format: "%+d dB", $0) } ?? "—")
                                Text(Band.of(r.frequency)?.name ?? String(format: "%.3f", Double(r.frequency) / 1e6))
                                Text(ago(r.time))
                            }
                            .font(.system(size: 11.5).monospacedDigit())
                        }
                    }
                }
                if let err = e.spotsError { Text(err).font(.system(size: 11)).foregroundStyle(Theme.amber) }
                Text("Updated " + (e.spotsUpdated.map { StatusBar.utcTime.string(from: $0) + " UTC" } ?? "—") + " · refreshes every 5 min").font(.system(size: 10.5)).foregroundStyle(Theme.text3)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    func stat(_ k: String, _ v: String) -> some View { VStack(alignment: .leading, spacing: 1) { Text(k).font(.system(size: 10.5)).foregroundStyle(Theme.text2); Text(v).font(.system(size: 16, weight: .semibold).monospacedDigit()) } }
    /// The farthest stations that reported you (latest report from each), up to eight.
    var heardBy: [Spot] {
        var latest: [String: Spot] = [:]
        for s in e.spots where (latest[s.receiver]?.time ?? .min) < s.time { latest[s.receiver] = s }
        let km = { (s: Spot) in Maidenhead.distanceKm(e.myGrid, String(s.locator.prefix(6))) ?? -1 }
        return Array(latest.values.sorted { km($0) > km($1) }.prefix(8))
    }
    func ago(_ t: Int) -> String {
        let m = max(0, Int(Date().timeIntervalSince1970) - t) / 60
        return m < 60 ? "\(m) min" : "\(m / 60) h"
    }
}

// MARK: - Logbook

struct LogbookTab: View {
    @Bindable var e: Engine
    var body: some View {
        let d = e.desk
        VStack(spacing: 12) {
            EntryPanel(e: e, d: d).fixedSize(horizontal: false, vertical: true)
            HStack(alignment: .top, spacing: 12) {
                LogTable(e: e, d: d)
                ListenColumn(e: e, d: d).frame(width: 390)
            }
        }
        .sheet(item: Bindable(d).editing) { _ in EditQsoSheet(e: e, d: d) }
    }
    static let date: DateFormatter = { let f = DateFormatter(); f.dateFormat = "yyyy-MM-dd"; f.timeZone = TimeZone(identifier: "UTC"); return f }()
}

/// Quick entry for contacts made by voice or CW: frequency, mode and times come from the radio and the clock.
struct EntryPanel: View {
    @Bindable var e: Engine
    @Bindable var d: LogDesk
    var body: some View {
        Panel(title: "Log a contact", icon: "square.and.pencil", iconColor: Theme.cyan, accessory: AnyView(HStack(spacing: 10) {
            Text("\(String(format: "%.3f", Double(e.dial) / 1e6)) MHz · \(Band.of(e.dial)?.name ?? "—") · \(d.radioMode)")
                .font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2)
            if let t = d.startedAt { Text("on \(StatusBar.utcTime.string(from: t))Z").font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text3) }
            Button { d.toggleRecording() } label: {
                Label(d.recorder == nil ? "Record" : String(format: "Stop %d:%02d", Int(d.recordSeconds) / 60, Int(d.recordSeconds) % 60),
                      systemImage: d.recorder == nil ? "record.circle" : "stop.circle.fill")
            }
            .tint(d.recorder == nil ? nil : Theme.red).disabled(!e.running && d.recorder == nil)
            .help(e.running ? "Record the receive audio to Music › BierWave Recordings; QSOs logged meanwhile link to it" : "Start the engine to record")
        })) {
            HStack(spacing: 8) {
                field("Callsign", $d.call, 130).font(.system(size: 15, weight: .semibold, design: .monospaced))
                field("Sent", $d.rstSent, 52)
                field("Rcvd", $d.rstRcvd, 52)
                field("Name", $d.name, 130)
                field("Power", $d.power, 60)
                TextField("Comments", text: $d.comments).textFieldStyle(.roundedBorder).onSubmit { d.logEntry() }
                Button { d.logEntry() } label: { Label("Log", systemImage: "plus") }.buttonStyle(.borderedProminent).tint(Theme.blue)
                    .keyboardShortcut(.return, modifiers: .command).disabled(d.call.isEmpty)
                Button("Clear") { d.clearEntry() }.disabled(d.call.isEmpty && d.comments.isEmpty)
            }
            HStack(spacing: 14) {
                if d.call.isEmpty {
                    Text("Type a callsign (or pick one the transcriber or CW decoder heard) and press Return. Times, frequency and mode are filled in from the clock and the radio.")
                        .font(.system(size: 11.5)).foregroundStyle(Theme.text3)
                } else {
                    LookupLine(e: e, d: d, call: d.call)
                }
                Spacer(minLength: 0)
            }
            if !d.candidates.isEmpty {
                HStack(spacing: 8) {
                    Text("Heard:").font(.system(size: 11.5)).foregroundStyle(Theme.text2)
                    ForEach(d.candidates) { c in
                        HStack(spacing: 4) {
                            Button { d.use(c) } label: { Text(c.call).font(.system(size: 12.5, weight: .semibold, design: .monospaced)) }
                                .buttonStyle(.borderless).help("Put \(c.call) in the entry: you still check it and press Log")
                            if let x = d.entity(c.call) { Text(x.name).font(.system(size: 11)).foregroundStyle(Theme.text3) }
                            Button { d.dismiss(c) } label: { Image(systemName: "xmark") }.buttonStyle(.borderless).font(.system(size: 10)).foregroundStyle(Theme.text3)
                        }
                        .padding(.horizontal, 8).padding(.vertical, 3).background(Capsule().fill(Theme.inset))
                        .overlay(Capsule().stroke(c.phonetic ? Theme.cyan.opacity(0.5) : Theme.border))
                    }
                    Text("candidates only, confirm before logging").font(.system(size: 11)).foregroundStyle(Theme.text3)
                }
            }
        }
    }
    func field(_ label: String, _ text: Binding<String>, _ w: CGFloat) -> some View {
        TextField(label, text: text).textFieldStyle(.roundedBorder).frame(width: w).onSubmit { d.logEntry() }
    }
}

/// Country, zones, beam heading and distance (cty.dat), and the US licence (FCC database or callook.info).
struct LookupLine: View {
    @Bindable var e: Engine
    @Bindable var d: LogDesk
    let call: String
    var body: some View {
        HStack(spacing: 14) {
            if let x = d.entity(call) {
                Text(x.name).font(.system(size: 12.5, weight: .semibold))
                Text("\(x.continent) · CQ \(x.cq) · ITU \(x.itu)").font(.system(size: 12)).foregroundStyle(Theme.text2)
                if let p = d.path(call, grid: e.lookups[call]?.grid ?? "") {
                    Text(String(format: "Beam %03.0f° · %.0f km", p.bearing, p.km)).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.cyan)
                }
            } else if d.cty == nil {
                Text("Country data isn't downloaded: Settings › Reference data").font(.system(size: 11.5)).foregroundStyle(Theme.amber)
            } else {
                Text("Unknown prefix").font(.system(size: 12)).foregroundStyle(Theme.text3)
            }
            if let i = e.lookups[call] {
                Text([i.name, i.licence, i.location].filter { !$0.isEmpty }.joined(separator: " · ")).font(.system(size: 12)).foregroundStyle(Theme.text2).lineLimit(1)
            }
            if let prev = e.qsos.first(where: { $0.call == call }) {
                Text("Worked before: \(LogbookTab.date.string(from: prev.timeOn)) \(Band.of(prev.freqHz)?.name ?? "") \(prev.mode)")
                    .font(.system(size: 11.5)).foregroundStyle(Theme.amber)
            }
        }
    }
}

struct LogTable: View {
    @Bindable var e: Engine
    @Bindable var d: LogDesk
    var body: some View {
        let list = d.filteredQsos
        Panel(title: "Logbook", icon: "book.closed", iconColor: Theme.cyan, accessory: AnyView(HStack(spacing: 8) {
            TextField("Search call, name, country, band…", text: $d.search).textFieldStyle(.roundedBorder).frame(width: 220)
            Text(d.search.isEmpty ? "\(e.qsos.count) QSOs" : "\(list.count) of \(e.qsos.count)").font(.system(size: 12)).foregroundStyle(Theme.text2)
            if e.uploading { ProgressView().controlSize(.small) }
            Button("Import ADIF…") { d.importAdif() }
            Button { e.uploadQRZ() } label: { Label("QRZ", systemImage: "icloud.and.arrow.up") }.disabled(e.qsos.isEmpty || e.uploading)
                .help("Upload new QSOs to your QRZ logbook")
            Button { e.uploadLoTW() } label: { Label("LoTW", systemImage: "checkmark.seal") }.disabled(e.qsos.isEmpty || e.uploading)
                .help(LoTW.installed ? "Sign and upload with ARRL's TQSL" : "Needs ARRL's TQSL installed with your LoTW certificate")
            Button("Export ADIF…") { e.exportAdif() }.disabled(e.qsos.isEmpty)
        })) {
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    col("Date (UTC)", 92); col("On", 66); col("Call", 96); col("Country", 120); col("Band", 50); col("Freq MHz", 86)
                    col("Mode", 52); col("Sent", 44); col("Rcvd", 44); col("km", 56, .trailing); col("", 24, .center); col("QRZ", 36, .center); col("LoTW", 40, .center)
                    Text("Name / comments").frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 12)
                }
                .font(.system(size: 11.5)).foregroundStyle(Theme.text2).padding(.vertical, 6).padding(.horizontal, 8).background(Theme.inset)
                if list.isEmpty {
                    Text(e.qsos.isEmpty ? "No QSOs yet. Log voice and CW contacts above; contacts you log in WSJT-X (or with Log QSO on the Operate tab) appear here too. Everything stays on this Mac." : "Nothing matches “\(d.search)”.")
                        .font(.system(size: 12)).foregroundStyle(Theme.text2).padding(.top, 12)
                    Spacer()
                } else {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(list) { q in
                                HStack(spacing: 0) {
                                    Text(LogbookTab.date.string(from: q.timeOn)).frame(width: 92, alignment: .leading)
                                    Text(StatusBar.utcTime.string(from: q.timeOn)).frame(width: 66, alignment: .leading)
                                    Text(q.call).fontWeight(.semibold).frame(width: 96, alignment: .leading)
                                    Text(d.entity(q.call)?.name ?? "").lineLimit(1).frame(width: 120, alignment: .leading)
                                    Text(Band.of(q.freqHz)?.name ?? "").frame(width: 50, alignment: .leading)
                                    Text(String(format: "%.4f", Double(q.freqHz) / 1e6)).frame(width: 86, alignment: .leading)
                                    Text(q.mode).frame(width: 52, alignment: .leading)
                                    Text(q.rstSent).frame(width: 44, alignment: .leading)
                                    Text(q.rstRcvd).frame(width: 44, alignment: .leading)
                                    Text(km(q).map { String(format: "%.0f", $0) } ?? "").frame(width: 56, alignment: .trailing)
                                    Group {
                                        if let r = q.recording {
                                            Button { NSWorkspace.shared.open(URL(fileURLWithPath: r)) } label: { Image(systemName: "waveform") }.buttonStyle(.borderless)
                                                .help("Play the recording")
                                        } else { Text("") }
                                    }.frame(width: 24)
                                    Image(systemName: q.qrzLogId != nil ? "checkmark.circle.fill" : "circle").foregroundStyle(q.qrzLogId != nil ? Theme.green : Theme.text3).frame(width: 36)
                                    Image(systemName: q.lotwSent == true ? "checkmark.circle.fill" : "circle").foregroundStyle(q.lotwSent == true ? Theme.green : Theme.text3).frame(width: 40)
                                    Text([q.name, q.comments].filter { !$0.isEmpty }.joined(separator: " · ")).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 12)
                                }
                                .font(.system(size: 12, design: .monospaced)).padding(.vertical, 4).padding(.horizontal, 8)
                                .contentShape(Rectangle())
                                .onTapGesture(count: 2) { d.edit(q) }
                                .help(q.transcript ?? "Double-click to edit")
                                .contextMenu {
                                    Button("Edit…") { d.edit(q) }
                                    if let r = q.recording { Button("Play recording") { NSWorkspace.shared.open(URL(fileURLWithPath: r)) } }
                                    Button("Copy call") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(q.call, forType: .string) }
                                    Divider()
                                    Button("Delete QSO", role: .destructive) { e.deleteQso(q) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    func km(_ q: QSO) -> Double? { Maidenhead.distanceKm(q.myGrid, q.grid) ?? d.path(q.call)?.km }
    func col(_ t: String, _ w: CGFloat, _ a: Alignment = .leading) -> some View { Text(t).frame(width: w, alignment: a) }
}

/// Speech transcription and the CW decoder, side by side with the log.
struct ListenColumn: View {
    @Bindable var e: Engine
    @Bindable var d: LogDesk
    var body: some View {
        VStack(spacing: 12) {
            Panel(title: "Transcribe (experimental)", icon: "text.bubble", iconColor: Theme.purple, accessory: AnyView(
                Toggle("", isOn: Binding(get: { d.transcribing }, set: { _ in d.toggleTranscription() })).toggleStyle(.switch).labelsHidden().disabled(!e.running && !d.transcribing)
            )) {
                Text(d.transcriptStatus.isEmpty ? "Speech to text for SSB, on this Mac only. Works on strong, clear signals; expect mistakes on weak or fading ones. Callsigns it hears are offered above, never logged by themselves." : d.transcriptStatus)
                    .font(.system(size: 11)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true)
                HStack {
                    TextField("Search transcript", text: $d.transcriptSearch).textFieldStyle(.roundedBorder)
                    Button { d.openTranscripts() } label: { Image(systemName: "folder") }.help("Open the saved transcripts (one text file per UTC day)")
                }
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 4) {
                            ForEach(d.filteredTranscript) { l in
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    Text(StatusBar.utcTime.string(from: l.time)).font(.system(size: 10.5, design: .monospaced)).foregroundStyle(Theme.text3)
                                    Text(l.text).font(.system(size: 12)).textSelection(.enabled)
                                }
                            }
                            if !d.partial.isEmpty { Text(d.partial).font(.system(size: 12)).foregroundStyle(Theme.text2).italic().id("partial") }
                            Color.clear.frame(height: 1).id("end")
                        }
                    }
                    .onChange(of: d.transcript.count) { _, _ in proxy.scrollTo("end") }
                    .onChange(of: d.partial) { _, _ in proxy.scrollTo("end") }
                }
                .frame(minHeight: 120)
            }
            Panel(title: "CW decoder", icon: "dot.radiowaves.right", iconColor: Theme.amber, accessory: AnyView(HStack(spacing: 8) {
                Picker("", selection: Binding(get: { d.cwTone }, set: { d.cwTone = $0; d.applyCW() })) {
                    Text("Find tone").tag(0); Text("500 Hz").tag(500); Text("600 Hz").tag(600); Text("700 Hz").tag(700); Text("800 Hz").tag(800)
                }.labelsHidden().frame(width: 110)
                Toggle("", isOn: Binding(get: { d.cwOn }, set: { _ in d.toggleCW() })).toggleStyle(.switch).labelsHidden().disabled(!e.running && !d.cwOn)
            })) {
                HStack(spacing: 12) {
                    Dot(color: d.cwOn ? (d.cwLocked ? Theme.green : Theme.amber) : Theme.text3)
                    Text(d.cwOn ? (d.cwLocked ? "Signal" : "No signal") : "Off").font(.system(size: 12)).foregroundStyle(Theme.text2)
                    if d.cwOn && d.cwLocked {
                        Text(String(format: "%.0f Hz · %.0f WPM", d.cwHz, d.cwWpm)).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.amber)
                    }
                    Spacer()
                    Button("Clear") { d.cwText = "" }.disabled(d.cwText.isEmpty)
                }
                ScrollViewReader { proxy in
                    ScrollView {
                        Text(d.cwText.isEmpty ? (d.cwOn ? "Listening…" : "Tune a CW signal to a 500-800 Hz tone (CW or USB mode) and switch on.") : d.cwText)
                            .font(.system(size: 13, design: .monospaced)).foregroundStyle(d.cwText.isEmpty ? Theme.text3 : .white)
                            .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).id("cw")
                    }
                    .onChange(of: d.cwText) { _, _ in proxy.scrollTo("cw", anchor: .bottom) }
                }
                .frame(minHeight: 90)
            }
        }
    }
}

struct EditQsoSheet: View {
    @Bindable var e: Engine
    @Bindable var d: LogDesk
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Edit QSO").font(.system(size: 16, weight: .semibold))
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow { label("Callsign"); TextField("", text: bind(\.call)).frame(width: 150); label("Grid"); TextField("", text: bind(\.grid)).frame(width: 90) }
                GridRow { label("Start (UTC)"); DatePicker("", selection: date(\.timeOn), displayedComponents: [.date, .hourAndMinute]).labelsHidden()
                          label("End (UTC)"); DatePicker("", selection: date(\.timeOff), displayedComponents: [.date, .hourAndMinute]).labelsHidden() }
                GridRow { label("Frequency MHz"); TextField("", text: $d.editFreqMHz).frame(width: 150); label("Mode"); TextField("", text: bind(\.mode)).frame(width: 90) }
                GridRow { label("RST sent"); TextField("", text: bind(\.rstSent)).frame(width: 150); label("RST rcvd"); TextField("", text: bind(\.rstRcvd)).frame(width: 90) }
                GridRow { label("Name"); TextField("", text: bind(\.name)).frame(width: 150); label("Power"); TextField("", text: bind(\.txPower)).frame(width: 90) }
                GridRow { label("QTH"); TextField("", text: bind(\.qthText)).gridCellColumns(3) }
                GridRow { label("Comments"); TextField("", text: bind(\.comments)).gridCellColumns(3) }
            }
            .environment(\.timeZone, TimeZone(identifier: "UTC")!)
            if let t = d.editing?.transcript, !t.isEmpty {
                Text("Heard during the contact").font(.system(size: 11)).foregroundStyle(Theme.text2)
                ScrollView { Text(t).font(.system(size: 11.5, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled) }.frame(height: 70)
            }
            HStack {
                Button("Delete", role: .destructive) { if let q = d.editing { e.deleteQso(q) }; d.editing = nil }
                if let r = d.editing?.recording { Button { NSWorkspace.shared.open(URL(fileURLWithPath: r)) } label: { Label("Play recording", systemImage: "waveform") } }
                Spacer()
                Button("Cancel") { d.editing = nil }.keyboardShortcut(.cancelAction)
                Button("Save") { d.saveEdit() }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
            }
        }
        .padding(20).frame(width: 560)
    }
    func label(_ t: String) -> some View { Text(t).foregroundStyle(Theme.text2).font(.system(size: 12)) }
    func bind(_ k: WritableKeyPath<QSO, String>) -> Binding<String> {
        Binding(get: { d.editing?[keyPath: k] ?? "" }, set: { d.editing?[keyPath: k] = $0 })
    }
    func date(_ k: WritableKeyPath<QSO, Date>) -> Binding<Date> {
        Binding(get: { d.editing?[keyPath: k] ?? Date() }, set: { d.editing?[keyPath: k] = $0 })
    }
}

// MARK: - Tools

struct ToolsTab: View {
    @Bindable var e: Engine
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(spacing: 12) {
                TimingPanel(e: e).frame(height: 190)
                Panel(title: "Clock", icon: "clock.badge.checkmark", iconColor: Theme.cyan) {
                    HStack(spacing: 18) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("This Mac vs \(e.timeServer)").font(.system(size: 11)).foregroundStyle(Theme.text2)
                            Text(e.clockOffsetMs.map { String(format: "%+.0f ms", $0) } ?? "—").font(.system(size: 20, weight: .semibold).monospacedDigit())
                                .foregroundStyle((e.clockOffsetMs.map { abs($0) > 500 } ?? false) ? Theme.amber : Theme.green)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Radio sample clock").font(.system(size: 11)).foregroundStyle(Theme.text2)
                            Text(e.status?.observedHz.map { String(format: "%.2f Hz", $0) } ?? "—").font(.system(size: 20, weight: .semibold).monospacedDigit())
                        }
                        Spacer()
                        Button("Check now") { e.checkClock() }.disabled(!e.running)
                    }
                    Text(e.clockError.map { "Last check failed: \($0)" } ?? "Checked every 15 minutes while the engine runs. FT8 needs the Mac within 1 s of UTC.")
                        .font(.system(size: 11)).foregroundStyle(e.clockError == nil ? Theme.text3 : Theme.amber)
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
                Panel(title: "Diagnostics", icon: "stethoscope", iconColor: Theme.cyan) {
                    if let s = e.status {
                        Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 4) {
                            GridRow { kv("Input samples", "\(s.inputSamples)"); kv("Idle samples", "\(s.idleSamples)") }
                            GridRow { kv("Queue", "\(s.queue) (\(s.queue / 48) ms)"); kv("Prefill silence", "\(s.prefillSilence)") }
                            GridRow { kv("Dropped / gaps", "\(s.dropped) / \(s.missing)"); kv("Malformed", "\(s.malformed)") }
                            GridRow { kv("Resample clips", "\(s.resampleClips)"); kv("Drift trim", "\(s.rateTrimPpm) ppm") }
                            GridRow { kv("Reconnects", "\(s.reconnects)"); kv("TX state", s.txState) }
                            GridRow { kv("TX sent", "\(s.txSentBytes) B"); kv("Underrun / dropped", "\(s.txUnderrunBytes) / \(s.txDroppedBytes)") }
                            GridRow { kv("TCI loop passes", "\(s.tciLoops ?? 0)"); kv("TCI msgs text / binary", "\(s.tciText ?? 0) / \(s.tciBinary ?? 0)") }
                            GridRow { kv("Firmware", s.firmware ?? "—"); kv("RX stream restarts", "\(s.rxRestarts ?? 0)") }
                            GridRow { kv("Radio up", s.radioUpS.map { "\($0 / 60) min" + (s.warmingUp == true && !s.simulated ? " (warming)" : "") } ?? "—")
                                      kv("Drift", s.driftHzMin.map { String(format: "%+.2f Hz/min (%ld)", $0, s.driftN ?? 0) } ?? "needs decodes") }
                            GridRow { kv("TX tone (max)", s.txPitchMaxHz.map { String(format: "%.0f Hz", $0) } ?? "—"); kv("TX clipping", s.txClipPct.map { String(format: "%.2f%%", $0) } ?? "—") }
                            GridRow { kv("Serial port", s.port ?? (s.simulated ? "simulated" : "—")); kv("Hamlib clients", s.rigctldPort.map { "\(s.rigctldClients ?? 0) on :\($0)" } ?? "off") }
                            GridRow { kv("Radio AGC / volume", (s.agc.map { ["off", "on", "DIGI"][min($0, 2)] } ?? "radio") + " / " + (s.volume.map(String.init) ?? "radio")); kv("Refused by radio", s.radioRefused == nil ? "no" : "yes") }
                            GridRow { kv("Engine CPU / memory", String(format: "%.1f%% / %.1f MB", e.cpu ?? 0, e.memMB ?? 0)); kv("App memory", String(format: "%.0f MB", e.appMemMB ?? 0)) }
                        }
                        .font(.system(size: 12).monospacedDigit())
                    } else { Text("Engine stopped").foregroundStyle(Theme.text2) }
                    HStack {
                        Button("Copy status JSON") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(e.rawStatus, forType: .string) }.disabled(e.rawStatus.isEmpty)
                        Button("Copy engine command") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString((["bierwave-engine"] + e.arguments()).joined(separator: " "), forType: .string) }
                    }
                    .controlSize(.small)
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .frame(width: 620)
            LogPanel(e: e)
        }
    }
    @ViewBuilder func kv(_ k: String, _ v: String) -> some View { Text(k).foregroundStyle(Theme.text2); Text(v) }
}

struct TimingPanel: View {
    @Bindable var e: Engine
    var body: some View {
        let cutoff = Date().addingTimeInterval(-e.period * 2 - 3)
        let recent = e.decodes.filter { $0.received > cutoff && !$0.wspr }
        let dts = recent.map(\.dt)
        let mean = dts.isEmpty ? nil : dts.reduce(0, +) / Double(dts.count)
        let spread = dts.count > 1 ? sqrt(dts.map { pow($0 - (mean ?? 0), 2) }.reduce(0, +) / Double(dts.count - 1)) : nil
        let snrs = recent.map(\.snr).sorted()
        Panel(title: "Timing (DT of decodes)", icon: "clock.arrow.2.circlepath", iconColor: Theme.cyan) {
            HStack(spacing: 12) {
                Histogram(values: dts).frame(minWidth: 220).background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
                VStack(alignment: .leading, spacing: 5) {
                    metric("Decodes (2 cycles)", "\(recent.count)")
                    metric("Median SNR", snrs.isEmpty ? "—" : "\(snrs[snrs.count / 2]) dB")
                    metric("Mean DT", mean.map { String(format: "%+.2f s", $0) } ?? "—")
                    metric("DT spread", spread.map { String(format: "%.2f s", $0) } ?? "—")
                    if let m = mean, dts.count >= 3 {
                        Pill(text: abs(m) < 0.3 ? "Timing good" : (abs(m) < 1 ? "Check clock sync" : "Clock is off"), color: abs(m) < 0.3 ? Theme.green : (abs(m) < 1 ? Theme.amber : Theme.red))
                    } else { Pill(text: "Need decodes", color: Theme.text3) }
                }
                .frame(width: 190)
            }
        }
    }
    func metric(_ k: String, _ v: String) -> some View { HStack { Text(k).foregroundStyle(Theme.text2); Spacer(); Text(v).monospacedDigit() }.font(.system(size: 12)) }
}

// MARK: - Settings

struct SettingsTab: View {
    @Bindable var e: Engine
    var body: some View {
        ScrollView {
            HStack(alignment: .top, spacing: 12) {
                VStack(spacing: 12) {
                    Panel(title: "Radio", icon: "dot.radiowaves.left.and.right", iconColor: Theme.cyan) {
                        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 9) {
                            GridRow {
                                Text("Connection").foregroundStyle(Theme.text2)
                                Picker("", selection: sourceBinding) { Text("Simulated").tag(0); Text("Physical radio").tag(1); Text("KiwiSDR").tag(2) }.pickerStyle(.segmented).labelsHidden()
                            }.disabled(e.running)
                            if e.useKiwi {
                                GridRow {
                                    Text("KiwiSDR").foregroundStyle(Theme.text2)
                                    HStack {
                                        Picker("", selection: $e.kiwiSelected) {
                                            if e.kiwis.isEmpty { Text("Add one below").tag("") }
                                            ForEach(e.kiwis) { k in Text(k.name == k.address ? k.address : "\(k.name) · \(k.address)").tag(k.address) }
                                        }.labelsHidden()
                                        if let k = e.kiwi {
                                            Button { e.removeKiwi(k) } label: { Image(systemName: "minus") }.help("Remove \(k.name) from the list")
                                        }
                                    }
                                }
                                GridRow {
                                    Text("Add").foregroundStyle(Theme.text2)
                                    HStack {
                                        TextField("Name", text: $e.kiwiDraftName).frame(width: 110)
                                        TextField("host:port", text: $e.kiwiDraftAddress).frame(minWidth: 150).onSubmit { e.addKiwi() }
                                        SecureField("Password (rare)", text: $e.kiwiDraftPassword).frame(width: 110)
                                        Button("Add") { e.addKiwi() }.disabled(e.kiwiDraftAddress.trimmingCharacters(in: .whitespaces).isEmpty)
                                    }
                                }
                            } else {
                                GridRow {
                                    Text("Serial device").foregroundStyle(Theme.text2)
                                    HStack {
                                        Picker("", selection: $e.port) { Text("Automatic (find the (tr)uSDX)").tag("auto"); ForEach(portChoices, id: \.self) { Text($0).tag($0) } }.labelsHidden()
                                        Button { e.refreshPorts() } label: { Image(systemName: "arrow.clockwise") }.help("Rescan")
                                    }
                                    .disabled(e.simulate)
                                }.disabled(e.running)
                            }
                            GridRow { Text("Start dial").foregroundStyle(Theme.text2); HStack { TextField("", value: $e.dialHz, format: .number.grouping(.never)).frame(width: 110); Text("Hz").foregroundStyle(Theme.text2) } }.disabled(e.running)
                            GridRow { Text("RX sample rate").foregroundStyle(Theme.text2); HStack { TextField("", value: $e.rxRate, format: .number.grouping(.never)).frame(width: 70); Text("Hz (nG: 7812)").foregroundStyle(Theme.text2) } }.disabled(e.running)
                        }
                        if e.useKiwi, e.running, let err = e.status?.kiwiError {
                            Text("KiwiSDR: \(err). Pick another one above; JS8Call and WSJT-X stay connected.").foregroundStyle(Theme.amber).font(.system(size: 11))
                        }
                        if e.useKiwi {
                            note("A KiwiSDR stands in for the radio, receive only: tuning and mode changes in BierWave (and WSJT-X) retune it, and the waterfall, decoders, recording and transcription all work on its audio. Transmit is off. It connects as \(e.myCall.isEmpty ? "BierWave (set your callsign under Station)" : e.myCall.uppercased()), takes one of the Kiwi's few listener slots and leaves when you press Stop; a Kiwi that's full or has a time limit isn't retried. Picking another Kiwi while running switches over live, without closing the ports JS8Call and WSJT-X use. Paste the address from the Kiwi's web page, e.g. sdr.example.org:8073.")
                        } else {
                        Toggle("Connect when the radio is plugged in", isOn: $e.autoConnect).toggleStyle(.checkbox).disabled(e.port != "auto")
                        note("Opening the port resets the radio (DTR is wired to its reset). If the cable drops, the engine waits for the radio and resumes receiving only. Automatic picks the radio's CH340 USB chip. Use Apple's built-in driver (port named usbserial); WCH's own driver (wchusbserial) is a known cause of dropped CAT and audio. BierWave supports nG firmware; it measures the firmware from the receive rate and keeps transmit off on anything else.")
                        }
                    }
                    Panel(title: "Transmit", icon: "dot.radiowaves.up.forward", iconColor: Theme.amber) {
                        VStack(alignment: .leading, spacing: 9) {
                            Toggle("Enable transmit (WSJT-X keys the radio through TCI)", isOn: $e.txEnabled)
                            if e.useKiwi { note("Off while a KiwiSDR is the source: it's a receiver.") }
                            Picker("Licence", selection: $e.license) { ForEach(LicenseClass.allCases) { Text("\($0.name) (US)").tag($0) } }.frame(maxWidth: 320)
                            Picker("Allowed frequencies", selection: modeBinding) {
                                Text("Data segments for my licence").tag(TxMode.segments)
                                Text("Any frequency — I am responsible").tag(TxMode.anyFrequency)
                            }
                            .pickerStyle(.radioGroup)
                            Stepper("Maximum single transmission: \(e.maxTx) s", value: $e.maxTx, in: 1...300)
                            note(e.txMode == .segments
                                 ? "Keys only inside: \(e.license.segmentsText) 60 m is excluded. The dial is re-read from the radio before every transmission."
                                 : "No band or segment check. Every emission is the control operator's responsibility. The time limit and safety lockout still apply.")
                        }
                        .disabled(e.running)
                        if e.running { note("Stop the engine to change transmit settings.") }
                    }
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
                            GridRow {
                                Text("Hamlib (rigctld)").foregroundStyle(Theme.text2)
                                HStack {
                                    Toggle("Serve on 127.0.0.1 port", isOn: $e.rigctldEnabled).toggleStyle(.checkbox)
                                    TextField("", value: $e.rigctldPort, format: .number.grouping(.never)).frame(width: 70)
                                }
                                .disabled(e.running)
                            }
                            GridRow { Text("Time server").foregroundStyle(Theme.text2); HStack { TextField("pool.ntp.org", text: $e.timeServer).frame(width: 200); Button("Default") { e.timeServer = "pool.ntp.org" }.disabled(e.timeServer == "pool.ntp.org") } }
                        }
                        note("WSJT-X: Settings → Radio: Rig “TCI Client”, Network Server 127.0.0.1:\(e.status?.tciPort ?? e.listenPort). Settings → Reporting: UDP Server 127.0.0.1, port \(e.wsjtxPort), tick Accept UDP requests. Only one program can use the UDP port at a time. Loggers, JS8Call and other Hamlib programs: Rig “Hamlib NET rigctl” (model 2) at 127.0.0.1:\(e.rigctldPort). They can read and set the frequency; keying stays with WSJT-X over TCI. Time: the open NTP Pool (four servers per check, median offset); a regional zone like us.pool.ntp.org or a list of servers also works.")
                    }
                }
                .frame(width: 600)
                VStack(spacing: 12) {
                    Panel(title: "Station", icon: "person.crop.circle", iconColor: Theme.cyan) {
                        HStack {
                            Text("Callsign").foregroundStyle(Theme.text2); TextField("", text: $e.myCall).frame(width: 110)
                            Text("Grid").foregroundStyle(Theme.text2); TextField("", text: $e.myGrid).frame(width: 80)
                            if !e.myGrid.isEmpty && !Maidenhead.valid(e.myGrid) { Text("not a grid").foregroundStyle(Theme.amber).font(.system(size: 11)) }
                        }
                        note("Used for macros, messages to you, distances, the map and PSK Reporter. Filled from WSJT-X if empty.")
                    }
                    Panel(title: "Sound devices (JS8Call and other programs)", icon: "hifispeaker.2", iconColor: Theme.cyan) {
                        HStack {
                            Toggle("Link BierWave RX / TX", isOn: $e.soundLinkOn).toggleStyle(.switch).disabled(!e.driverInstalled)
                            if e.soundLinkOn {
                                ProgressView(value: Double(min(e.soundLinkLevel, 1))).frame(width: 80)
                                if e.status?.dataKeyed == true { Text("TX").font(.system(size: 11, weight: .bold)).foregroundStyle(Theme.red) }
                            }
                            Spacer()
                            Text(e.driverInstalled ? "Driver installed" : "Driver not installed").foregroundStyle(e.driverInstalled ? Theme.green : Theme.amber).font(.system(size: 11))
                        }
                        if !e.soundLinkNote.isEmpty { note(e.soundLinkOn ? "\(e.soundLinkNote) · \(e.soundLinkSeconds) s of receive audio delivered" : e.soundLinkNote) }
                        note("In the program: input BierWave RX, output BierWave TX, rig Hamlib NET rigctl at 127.0.0.1:\(e.status?.rigctldPort ?? 4532), PTT by CAT. Transmit gets the same checks as WSJT-X. Not available on a KiwiSDR.")
                    }
                    Panel(title: "Packet modem (Reticulum, APRS)", icon: "point.3.connected.trianglepath.dotted", iconColor: Theme.cyan) {
                        HStack {
                            Toggle("KISS TNC on 127.0.0.1 port", isOn: $e.packetEnabled).toggleStyle(.switch)
                            TextField("", value: $e.kissPort, format: .number.grouping(.never)).frame(width: 60).disabled(!e.packetEnabled)
                            Spacer()
                            if let s = e.status, s.kissPort != nil {
                                if s.packetBusy == true { Text("channel busy").foregroundStyle(Theme.amber).font(.system(size: 11)) }
                                Text("\(s.kissClients ?? 0) client\(s.kissClients == 1 ? "" : "s") · heard \(s.packetRx ?? 0) · sent \(s.packetTx ?? 0)\((s.packetDropped ?? 0) > 0 ? " · not sent \(s.packetDropped ?? 0)" : "")")
                                    .foregroundStyle(Theme.text2).font(.system(size: 11)).monospacedDigit()
                            }
                        }.disabled(e.running)
                        note("300 baud AFSK, tones 1600/1800 Hz in USB (HF packet; 30 m APRS is 10.1476 MHz dial). Reticulum: a TCPClientInterface to 127.0.0.1:\(e.kissPort) with kiss_framing = True. Waits for a clear channel; transmit gets the same checks as WSJT-X and is off on a KiwiSDR. Changes apply at the next Start.")
                    }
                    Panel(title: "Reference data (offline)", icon: "externaldrive", iconColor: Theme.cyan) {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Countries and zones (cty.dat)")
                                Text(e.desk.ctyStatus).font(.system(size: 11)).foregroundStyle(Theme.text3)
                            }
                            Spacer()
                            if e.desk.ctyBusy { ProgressView().controlSize(.small) }
                            Button(e.desk.cty == nil ? "Download" : "Update") { e.desk.updateCty() }.disabled(e.desk.ctyBusy)
                        }
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("US licences (FCC database)")
                                Text(e.desk.fccStatus).font(.system(size: 11)).foregroundStyle(Theme.text3)
                            }
                            Spacer()
                            if e.desk.fccBusy { ProgressView().controlSize(.small) }
                            Button(e.desk.fcc == nil ? "Download" : "Update") { e.desk.updateFcc() }.disabled(e.desk.fccBusy)
                        }
                        note("Downloaded once, then used with no network: country, zones and beam heading for any callsign, and the name and class of US licensees. Update now and then; the FCC file changes weekly.")
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    Panel(title: "Online services", icon: "network", iconColor: Theme.cyan) {
                        Toggle("PSK Reporter: who hears me (every 5 min)", isOn: $e.pskEnabled)
                        Toggle("Solar and band conditions (hamqsl.com, every 30 min)", isOn: $e.solarEnabled)
                        Toggle("Callsign lookup (callook.info, US licences)", isOn: $e.lookupEnabled)
                        Toggle("Notify me when a station calls me", isOn: $e.notifyCalls)
                        Divider().overlay(Theme.border)
                        HStack {
                            Text("QRZ logbook API key").foregroundStyle(Theme.text2)
                            SecureField("from qrz.com → Logbook → Settings", text: $e.qrzDraft).frame(width: 220)
                            Button("Save") { Keychain.set("qrz-logbook", e.qrzDraft.trimmingCharacters(in: .whitespaces)); e.flash(e.qrzDraft.isEmpty ? "QRZ key removed" : "QRZ key saved in the Keychain") }
                        }
                        Toggle("Upload each new QSO to QRZ", isOn: $e.qrzAuto)
                        note("LoTW uploads use ARRL's TQSL with your certificate: " + (LoTW.installed ? "TQSL found." : "TQSL not found in /Applications/TrustedQSL."))
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    Panel(title: "Display and power", icon: "display", iconColor: Theme.cyan) {
                        Picker("Field mode", selection: $e.fieldMode) { Text("Automatic on battery").tag(0); Text("Always").tag(1); Text("Off").tag(2) }.frame(maxWidth: 360)
                        note("Field mode updates the spectrum every 600 ms instead of 200 ms to save battery. " + (e.onBattery ? "Now on battery." : "Now on mains power."))
                        LabeledSlider(label: "Contrast", value: $e.contrast, range: 0.5...2.5) { String(format: "%.0f%%", $0 * 100) }
                        LabeledSlider(label: "Brightness", value: $e.brightness, range: -0.4...0.4) { String(format: "%+.0f%%", $0 * 100) }
                        LabeledSlider(label: "Range", value: $e.specRange, range: 40...120, step: 10) { String(format: "%.0f dB", $0) }
                        LabeledSlider(label: "Smoothing", value: $e.smoothing, range: 1...9, step: 2) { $0 < 1.5 ? "Off" : String(format: "%.0f bins", $0) }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    Panel(title: "Macros", icon: "text.bubble", iconColor: Theme.cyan) {
                        TextEditor(text: $e.macroDraft).font(.system(size: 12, design: .monospaced)).frame(height: 100).scrollContentBackground(.hidden)
                            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset))
                        HStack {
                            note("One per line · {MYCALL} {MYGRID} {DXCALL}")
                            Spacer()
                            Button("Save") { e.macros = e.macroDraft.split(separator: "\n").map { String($0).trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty } }
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .onAppear { e.macroDraft = e.macros.joined(separator: "\n"); e.qrzDraft = Keychain.get("qrz-logbook") ?? ""; if e.ports.isEmpty { e.refreshPorts() } }
        .alert("Transmit on any frequency?", isPresented: $e.confirmAnyFrequency) {
            Button("Allow any frequency", role: .destructive) { e.txMode = .anyFrequency }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The engine will key the radio wherever it is tuned, with no band, segment or mode check. You accept responsibility, as control operator, for every emission.")
        }
    }
    /// Simulated 0, physical radio 1, KiwiSDR 2.
    var sourceBinding: Binding<Int> {
        Binding(get: { e.useKiwi ? 2 : (e.simulate ? 0 : 1) }, set: { v in e.useKiwi = v == 2; if v != 2 { e.simulate = v == 0 } })
    }
    var portChoices: [String] { var p = e.ports; if !e.port.isEmpty && e.port != "auto" && !p.contains(e.port) { p.insert(e.port, at: 0) }; return p }
    var modeBinding: Binding<TxMode> {
        Binding(get: { e.txMode }, set: { new in if new == .anyFrequency && e.txMode != .anyFrequency { e.confirmAnyFrequency = true } else { e.txMode = new } })
    }
    func note(_ t: String) -> some View { Text(t).font(.system(size: 11)).foregroundStyle(Theme.text3).fixedSize(horizontal: false, vertical: true) }
}

// MARK: - Window

struct ContentView: View {
    @Bindable var e: Engine
    var body: some View {
        VStack(spacing: 0) {
            TopBar(e: e)
            VStack(spacing: 10) {
                AlertStrip(e: e)
                Group {
                    switch e.tab {
                    case .operate: OperateTab(e: e)
                    case .cw: CwTab(e: e, c: e.cw)
                    case .tuner: TunerTab(e: e)
                    case .logbook: LogbookTab(e: e)
                    case .map: MapTab(e: e)
                    case .tools: ToolsTab(e: e)
                    case .settings: SettingsTab(e: e)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .padding(.horizontal, 12).padding(.bottom, 10)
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
                    .padding(.top, 72)
                    .transition(.opacity)
            }
        }
        .ignoresSafeArea(.container, edges: .top)
    }
}
