import SwiftUI
import AppKit

// The CW Messenger tab. All state is in CwDesk (CW.swift); these views only draw it and pass on clicks.

struct CwTab: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        VStack(spacing: 10) {
            CwStatus(e: e, c: c)
            HStack(alignment: .top, spacing: 12) {
                VStack(spacing: 10) {
                    CwWaterfall(c: c, fall: c.fall, dial: c.source == .radio ? e.status?.radioDialHz : nil, e: e).frame(height: 232)
                    CwConversation(c: c)
                    CwComposer(e: e, c: c)
                }
                ScrollView {
                    VStack(spacing: 10) {
                        if c.source == .practice { CwPractice(c: c) }
                        CwContact(e: e, c: c)
                        CwSignals(c: c)
                        CwReceiverPanel(c: c)
                    }
                }
                .scrollIndicators(.never)
                .frame(width: 330)
            }
        }
        .sheet(isPresented: $c.logOpen) { CwLogSheet(e: e, c: c) }
        .sheet(isPresented: $c.setupOpen) { CwSetupSheet(e: e, c: c) }
        .sheet(isPresented: $c.macrosOpen) { CwMacroSheet(e: e, c: c) }
        .onChange(of: e.myCall) { _, _ in c.refreshPreview() }
        .onChange(of: e.myGrid) { _, _ in c.refreshPreview() }
    }
}

// MARK: - Status

struct CwStatus: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        let s = c.state, sig = c.receiver?.signal
        HStack(spacing: 14) {
            Picker("", selection: Binding(get: { c.source }, set: { c.use($0) })) { Text("Radio").tag(CwDesk.Source.radio); Text("Practice").tag(CwDesk.Source.practice) }
                .pickerStyle(.segmented).labelsHidden().frame(width: 150).disabled(c.busy)
                .help("Practice works without a radio, in a separate program that cannot transmit")
            HStack(spacing: 7) { Dot(color: s.color, size: 10); Text(s.text).font(.system(size: 13, weight: .bold)).lineLimit(1) }
                .padding(.horizontal, 10).padding(.vertical, 6)
                .background(Capsule().fill(s.color.opacity(s.color == Theme.red ? 0.9 : 0.16)))
                .accessibilityElement(children: .combine).accessibilityLabel("State: \(s.text)")
            if c.source == .radio {
                if !e.running || (e.status?.simulated == true && !e.snapshot) {
                    Button { e.connectRadio() } label: { Label("Connect radio", systemImage: "cable.connector") }
                        .buttonStyle(.borderedProminent).tint(Theme.green).disabled(e.phase == .stopping || e.phase == .starting)
                        .help(e.radioPlugged ? "Finds the radio and starts receiving" : "Plug the radio in with a USB data cable and switch it on")
                    if !e.radioPlugged { Text("Plug in the radio").font(.system(size: 12)).foregroundStyle(Theme.text2) }
                }
                if e.running { dial }
            }
            Spacer(minLength: 4)
            fact("Tone", sig.map { String(format: "%.0f Hz", $0.hz) }, "Measured audio frequency of the signal being read")
            fact("Their speed", sig?.wpm.map { String(format: "%.0f WPM", $0) }, "Estimated from their dots, dashes and spaces")
            fact("Your speed", String(format: "%.0f WPM", c.wpm), "The speed your text is sent at")
            fact("Signal", sig.map { String(format: "%+.0f dB", $0.snr) }, "Estimated: key-down level over the noise in 2500 Hz")
            if let g = sig {
                Pill(text: c.selectedTone != nil ? (c.track ? "Following" : "Fixed") : (g.copying ? "Locked" : "Searching"), color: g.copying ? Theme.green : Theme.amber)
                    .help(c.selectedTone != nil ? "You chose this signal" : "Found automatically. Click the waterfall to choose another")
            }
        }
        .padding(.horizontal, 12).frame(height: 46)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.panel))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(c.onAir || c.tx?.unknown == true ? Theme.red : Theme.border, lineWidth: c.onAir ? 2 : 1))
    }
    @ViewBuilder var dial: some View {
        let hz = e.status?.radioDialHz
        Text(hz.map { String(format: "%.3f kHz", Double($0) / 1000) } ?? "Dial unknown").font(.system(size: 14, weight: .semibold, design: .monospaced)).lineLimit(1).fixedSize()
        Text([hz.flatMap { Band.of($0)?.name }, e.status?.radioMode].compactMap { $0 }.joined(separator: " · ")).font(.system(size: 12)).foregroundStyle(Theme.text2).lineLimit(1).fixedSize()
        HStack(spacing: 3) {
            ForEach([-1000, -100, 100, 1000], id: \.self) { d in
                Button(d > 0 ? "+\(d)" : "\(d)") { if let hz = hz { e.tune(UInt64(max(0, Int(hz) + d))) } }
            }
            Menu("Band") { ForEach(CwDesk.meeting, id: \.0) { b in Button("\(b.0)  ·  \(String(format: "%.3f", Double(b.1) / 1e6)) MHz") { e.tune(UInt64(Double(b.1) - c.ownTone)) } } }
                .frame(width: 70).help("Common low-power CW frequencies, tuned so the signal is heard at your own tone")
        }
        .controlSize(.small).disabled(!e.running || c.busy || e.tuner.active || hz == nil)
        if e.tuner.active {
            Button("Take the radio") { e.tuner.exit(keepDial: true); e.flash("The radio is in USB for CW, on the same dial") }
                .controlSize(.small).help("The Tuner has the radio. This sets USB and keeps the frequency")
        }
    }
    func fact(_ t: String, _ v: String?, _ help: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(t).font(.system(size: 10)).foregroundStyle(Theme.text2)
            Text(v ?? "–").font(.system(size: 13, weight: .semibold).monospacedDigit())
        }.fixedSize().help(help)
    }
}
extension CwDesk {
    /// QRP CW calling frequencies in IARU Region 2.
    static let meeting: [(String, Int)] = [("160 m", 1_810_000), ("80 m", 3_560_000), ("40 m", 7_030_000), ("30 m", 10_106_000), ("20 m", 14_060_000), ("17 m", 18_096_000), ("15 m", 21_060_000), ("12 m", 24_906_000), ("10 m", 28_060_000)]
}

/// Over the waterfall when the KiwiSDR stopped: what happened, and the two things to do about it.
struct KiwiTroubleView: View {
    let e: Engine
    var body: some View {
        if let t = e.kiwiTrouble {
            VStack(spacing: 7) {
                Label(t.title, systemImage: "exclamationmark.triangle.fill").font(.system(size: 14, weight: .semibold)).foregroundStyle(Theme.amber)
                Text(t.detail).font(.system(size: 12)).foregroundStyle(Theme.text2).multilineTextAlignment(.center)
                HStack(spacing: 8) {
                    let others = e.kiwis.filter { $0.address != e.kiwi?.address }
                    if !others.isEmpty {
                        Menu("Choose another receiver") { ForEach(others) { k in Button(k.name) { e.kiwiSelected = k.address } } }.fixedSize()
                    }
                    Button("Try again") { e.retryKiwi() }
                }.controlSize(.small)
            }
            .padding(10).frame(maxWidth: .infinity, maxHeight: .infinity).background(Color.black.opacity(0.88))
        }
    }
}

// MARK: - Waterfall

struct CwWaterfall: View {
    @Bindable var c: CwDesk
    var fall: CwFall
    let dial: UInt64?
    let e: Engine
    /// The digital mode that lives on this frequency, and where Morse is on the same band.
    var digital: (mode: String, hz: Int)? {
        guard c.source == .radio, e.running, let hz = dial.map({ Int($0) }), let band = Band.of(UInt64(hz))?.name,
              let b = CwDesk.meeting.first(where: { $0.0.replacingOccurrences(of: " ", with: "") == band }),
              let mode = Modes.plans.first(where: { m in Modes.dials[m]?[band].map { abs(Int($0) - hz) < 1200 } ?? false }) else { return nil }
        return (mode, b.1)
    }
    var body: some View {
        Panel(title: "", content: {
            HStack(spacing: 8) {
                if let d = digital {
                    Label("\(d.mode) frequency: no Morse here", systemImage: "exclamationmark.triangle.fill").font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Theme.amber).lineLimit(1).fixedSize()
                    Button("Go to \(String(format: "%.3f", Double(d.hz) / 1e6))") { e.tune(UInt64(Double(d.hz) - c.ownTone)) }.disabled(!e.running || c.busy || e.tuner.active)
                        .help("Tunes to the usual Morse frequency on this band")
                } else { Text("Click a signal to read it").font(.system(size: 13, weight: .semibold)) }
                if let t = c.selectedTone { Text(String(format: "chosen: %.0f Hz", t)).font(.system(size: 11.5)).foregroundStyle(Theme.text2) }
                Spacer(minLength: 4)
                TextField("Hz", text: $c.toneEntry).textFieldStyle(.roundedBorder).frame(width: 58).onSubmit { c.applyToneEntry() }.accessibilityLabel("Audio frequency in hertz")
                Button("Set") { c.applyToneEntry() }
                Button("Auto") { c.select(nil) }.help("Let the receiver find the strongest readable signal").disabled(c.selectedTone == nil)
                Divider().frame(height: 14)
                Button("Zoom") { c.zoom() }.help("300 Hz around the signal").disabled(c.receiver?.signal == nil && c.selectedTone == nil)
                Button("Wide") { c.setRange(300, 1200) }
                Button { c.settingsOpen.toggle() } label: { Image(systemName: "slider.horizontal.3") }
                    .help("Waterfall settings").accessibilityLabel("Waterfall settings")
                    .popover(isPresented: $c.settingsOpen, arrowEdge: .bottom) { CwFallSettings(c: c).padding(16).frame(width: 320) }
            }
            .controlSize(.small)
            GeometryReader { g in
                ZStack(alignment: .topLeading) {
                    Color.black
                    if let i = fall.image { Image(decorative: i, scale: 1).resizable().interpolation(.none).frame(width: g.size.width, height: g.size.height) }
                    else { Text(c.source == .practice ? "Start a practice to see it here" : "Waiting for receive audio").font(.system(size: 12)).foregroundStyle(Theme.text3).frame(maxWidth: .infinity, maxHeight: .infinity) }
                    Canvas { ctx, size in draw(ctx, size) }
                    if c.source == .radio, e.kiwiTrouble != nil { KiwiTroubleView(e: e) }
                }
                .clipShape(RoundedRectangle(cornerRadius: 6))
                .contentShape(Rectangle())
                .onTapGesture { p in if fall.count > 0 { c.select(fall.lo + Double(p.x / g.size.width) * (fall.hi - fall.lo)) } }
            }
            .accessibilityLabel("Waterfall. Type a frequency in the field above to choose a signal")
            CwAxis(lo: fall.count > 0 ? fall.lo : c.lo, hi: fall.count > 0 ? fall.hi : c.hi, dial: dial).frame(height: 14)
        })
    }
    func draw(_ ctx: GraphicsContext, _ size: CGSize) {
        guard fall.count > 0 else { return }
        func x(_ hz: Double) -> CGFloat { size.width * (hz - fall.lo) / (fall.hi - fall.lo) }
        if c.showTrace, fall.trace.count > 1 {
            var p = Path(); let h = size.height * 0.4
            for (i, v) in fall.trace.enumerated() { let px = size.width * (CGFloat(i) + 0.5) / CGFloat(fall.trace.count), up = CGFloat(fall.height(v, range: c.range)); let q = CGPoint(x: px, y: h * (1 - up) + 2); if i == 0 { p.move(to: q) } else { p.addLine(to: q) } }
            ctx.stroke(p, with: .color(.white.opacity(0.75)), lineWidth: 1)
        }
        for o in c.receiver?.others ?? [] {
            ctx.stroke(Path { p in p.move(to: CGPoint(x: x(o.hz), y: 0)); p.addLine(to: CGPoint(x: x(o.hz), y: 10)) }, with: .color(Theme.purple), lineWidth: 3)
        }
        guard let hz = c.receiver?.signal?.hz ?? c.selectedTone else { return }
        let w = x(hz + c.bandwidth / 2) - x(hz - c.bandwidth / 2), good = c.receiver?.signal?.copying == true, color = good ? Theme.green : Theme.amber
        ctx.fill(Path(CGRect(x: x(hz) - w / 2, y: 0, width: w, height: size.height)), with: .color(color.opacity(0.13)))
        for s in [-0.5, 0.5] { ctx.stroke(Path { p in p.move(to: CGPoint(x: x(hz) + w * s, y: 0)); p.addLine(to: CGPoint(x: x(hz) + w * s, y: size.height)) }, with: .color(color.opacity(0.7)), lineWidth: 1) }
        ctx.stroke(Path { p in p.move(to: CGPoint(x: x(hz), y: 0)); p.addLine(to: CGPoint(x: x(hz), y: size.height)) }, with: .color(color), style: StrokeStyle(lineWidth: 1, dash: [4, 4]))
        let label = Text(String(format: "%.0f Hz", hz)).font(.system(size: 11, weight: .bold)).foregroundColor(.black)
        let at = CGPoint(x: min(size.width - 30, max(30, x(hz))), y: size.height - 11)
        ctx.fill(Path(roundedRect: CGRect(x: at.x - 28, y: at.y - 8, width: 56, height: 16), cornerRadius: 4), with: .color(color))
        ctx.draw(label, at: at)
    }
}

struct CwAxis: View {
    let lo: Double, hi: Double, dial: UInt64?
    var body: some View {
        Canvas { ctx, size in
            let span = hi - lo, step = span > 1500 ? 500.0 : (span > 500 ? 100.0 : 50.0)
            var f = (lo / step).rounded(.up) * step
            while f <= hi {
                let x = size.width * (f - lo) / span
                if x > 14 && x < size.width - 24 { ctx.draw(Text(String(format: "%.0f", f)).font(.system(size: 10.5).monospacedDigit()).foregroundColor(.white.opacity(0.65)), at: CGPoint(x: x, y: 7)) }
                f += step
            }
            ctx.draw(Text("Hz").font(.system(size: 10.5)).foregroundColor(.white.opacity(0.5)), at: CGPoint(x: size.width - 8, y: 7))
        }
        .help(dial.map { "Audio frequency. On the air: add the dial, \(String(format: "%.3f", Double($0) / 1000)) kHz" } ?? "Audio frequency")
    }
}

struct CwFallSettings: View {
    @Bindable var c: CwDesk
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Waterfall").font(.system(size: 14, weight: .semibold))
            LabeledSlider(label: "From", value: Binding(get: { c.lo }, set: { c.setRange($0, max(c.hi, $0 + 200)) }), range: 100...2000, step: 50) { String(format: "%.0f Hz", $0) }
            LabeledSlider(label: "To", value: Binding(get: { c.hi }, set: { c.setRange(min(c.lo, $0 - 200), $0) }), range: 500...3400, step: 50) { String(format: "%.0f Hz", $0) }
            LabeledSlider(label: "Contrast", value: Binding(get: { 90 - c.range }, set: { c.range = 90 - $0 }), range: 10...70) { String(format: "%.0f", $0) }
            LabeledSlider(label: "Gain", value: $c.level, range: -20...20) { String(format: "%+.0f dB", $0) }
            Picker("Detail", selection: $c.fft) { Text("Fast, 7.6 Hz").tag(1024); Text("Normal, 3.8 Hz").tag(2048); Text("Fine, 1.9 Hz").tag(4096) }
            Picker("Speed", selection: $c.rowMs) { Text("Fast (12 s shown)").tag(50); Text("Normal (24 s)").tag(100); Text("Slow (48 s)").tag(200) }
            Picker("Colours", selection: $c.palette) { ForEach(Engine.paletteNames.indices, id: \.self) { Text(Engine.paletteNames[$0]).tag($0) } }
            Toggle("Show the spectrum line", isOn: $c.showTrace)
        }
    }
}

// MARK: - Conversation

struct CwConversation: View {
    @Bindable var c: CwDesk
    var body: some View {
        Panel(title: "Conversation", icon: "text.bubble", iconColor: Theme.cyan, accessory: AnyView(HStack(spacing: 6) {
            Button("−") { c.fontSize = max(11, c.fontSize - 1) }.accessibilityLabel("Smaller text")
            Button("+") { c.fontSize = min(28, c.fontSize + 1) }.accessibilityLabel("Larger text")
            Toggle("UTC", isOn: $c.showTimes); Toggle("Morse", isOn: $c.showMorse)
            Toggle("Follow", isOn: $c.followEnd).help("Keep the newest text in view")
            Button("Copy all") { c.copyAll() }.disabled(c.lines.isEmpty)
            Button("Save…") { c.saveTranscript() }.disabled(c.lines.isEmpty)
            Button("Clear") { c.clearConversation() }.disabled(c.lines.isEmpty || c.busy)
        }.toggleStyle(.button).controlSize(.small))) {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        if c.lines.isEmpty {
                            Text(c.source == .practice ? "Choose a practice on the right and press Start." : "Received text appears here as it is decoded. Nothing is printed until a signal reads as Morse.")
                                .font(.system(size: 13)).foregroundStyle(Theme.text3).padding(.top, 6)
                        }
                        ForEach(c.lines) { l in
                            CwLineView(line: l, size: c.fontSize, times: c.showTimes, morse: c.showMorse, known: c.facts?.calls ?? []).equatable()
                        }
                        Color.clear.frame(height: 1).id("end")
                    }
                }
                .onChange(of: c.lines) { _, _ in if c.followEnd { proxy.scrollTo("end", anchor: .bottom) } }
                .environment(\.openURL, OpenURLAction { url in
                    guard url.scheme == "cwcall", let call = url.absoluteString.dropFirst(7).removingPercentEncoding else { return .systemAction }
                    c.take(call: call); return .handled
                })
            }
        }
        .frame(minHeight: 130)
    }
}

struct CwLineView: View, Equatable {
    let line: CwLine, size: Double, times: Bool, morse: Bool, known: [String]
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(line.mine ? "TX" : "RX").font(.system(size: 10.5, weight: .bold)).foregroundStyle(line.mine ? Theme.amber : Theme.cyan).frame(width: 20, alignment: .leading)
            if times { Text(StatusBar.utcTime.string(from: line.time)).font(.system(size: 11, design: .monospaced)).foregroundStyle(Theme.text2) }
            VStack(alignment: .leading, spacing: 2) {
                Text(styled).font(.system(size: size, design: .monospaced)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                if morse && !line.morse.isEmpty { Text(line.morse).font(.system(size: max(11, size - 3), design: .monospaced)).foregroundStyle(Theme.text2).textSelection(.enabled) }
                if let n = line.note { Text(n).font(.system(size: 11)).foregroundStyle(Theme.red) }
            }
            Spacer(minLength: 0)
        }
        .padding(.leading, 7).padding(.vertical, 2)
        .overlay(alignment: .leading) { Rectangle().fill((line.mine ? Theme.amber : Theme.cyan).opacity(0.6)).frame(width: 2) }
    }
    /// Callsigns are links that fill in the contact; doubtful characters are amber and underlined.
    var styled: AttributedString {
        var out = AttributedString()
        for word in line.chars.split(whereSeparator: { $0.t == " " }) {
            if !out.characters.isEmpty { out += AttributedString(" ") }
            let text = word.map(\.t).joined()
            var w = AttributedString()
            for ch in word {
                var a = AttributedString(ch.t); a.foregroundColor = line.mine ? Color(red: 1, green: 0.9, blue: 0.7) : .white
                if !ch.sure { a.foregroundColor = Theme.amber; a.underlineStyle = .single }
                w += a
            }
            if !line.mine, CwDesk.isCall(text) || known.contains(text), let p = text.addingPercentEncoding(withAllowedCharacters: .alphanumerics), let url = URL(string: "cwcall:" + p) {
                w.link = url; w.foregroundColor = word.allSatisfy(\.sure) ? Theme.green : Theme.amber
            }
            out += w
        }
        return out
    }
}

// MARK: - Composer

/// A plain text box that types in capitals. Return types a space: nothing typed here can transmit.
struct CwEditor: NSViewRepresentable {
    @Binding var text: String
    final class Box: NSTextView {
        private static func capitals(_ s: String) -> String { String(s.uppercased().map { $0.isNewline || $0 == "\t" ? " " : $0 }) }
        override func insertText(_ s: Any, replacementRange r: NSRange) { super.insertText(Self.capitals((s as? String) ?? (s as? NSAttributedString)?.string ?? ""), replacementRange: r) }
        override func insertNewline(_ sender: Any?) { insertText(" ", replacementRange: selectedRange()) }
        override func insertTab(_ sender: Any?) { window?.selectNextKeyView(nil) }
        override func paste(_ sender: Any?) { if let s = NSPasteboard.general.string(forType: .string) { insertText(s, replacementRange: selectedRange()) } }
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var text: Binding<String>
        init(_ t: Binding<String>) { text = t }
        func textDidChange(_ n: Notification) { if let v = n.object as? NSTextView { text.wrappedValue = v.string } }
    }
    func makeCoordinator() -> Coordinator { Coordinator($text) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(); scroll.hasVerticalScroller = true; scroll.drawsBackground = false
        let v = Box(frame: NSRect(x: 0, y: 0, width: 400, height: 50))
        v.minSize = .zero; v.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        v.isVerticallyResizable = true; v.isHorizontallyResizable = false; v.autoresizingMask = [.width]
        v.textContainer?.widthTracksTextView = true; v.textContainerInset = NSSize(width: 4, height: 5)
        v.isRichText = false; v.allowsUndo = true; v.drawsBackground = false
        v.isAutomaticQuoteSubstitutionEnabled = false; v.isAutomaticDashSubstitutionEnabled = false; v.isAutomaticTextReplacementEnabled = false
        v.isAutomaticSpellingCorrectionEnabled = false; v.isContinuousSpellCheckingEnabled = false
        v.font = .monospacedSystemFont(ofSize: 15, weight: .medium); v.textColor = .white; v.insertionPointColor = .white
        v.delegate = context.coordinator; v.setAccessibilityLabel("Message to send in Morse")
        scroll.documentView = v
        return scroll
    }
    func updateNSView(_ s: NSScrollView, context: Context) {
        context.coordinator.text = $text
        if let v = s.documentView as? NSTextView, v.string != text { v.string = text; v.setSelectedRange(NSRange(location: (text as NSString).length, length: 0)) }
    }
}

struct CwComposer: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        Panel(title: "", content: {
            FlowButtons(items: c.macros, edit: { c.macrosOpen = true }) { c.insert($0) }
            if let o = c.own { progress(o) }
            CwEditor(text: $c.draft).frame(height: c.own == nil ? 56 : 32)
                .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset)).overlay(RoundedRectangle(cornerRadius: 6).stroke(Theme.border))
            HStack(spacing: 10) {
                Text(c.preview?.morse.isEmpty == false ? c.preview!.morse : "Type a reply, or choose a button above to fill one in").font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 4)
                if let p = c.preview, p.chars > 0 { Text(String(format: "%d characters · %.1f s", p.chars, p.seconds)).font(.system(size: 12).monospacedDigit()).foregroundStyle(Theme.text2).fixedSize() }
            }
            HStack(spacing: 12) {
                Stepper(value: $c.wpm, in: 5...50, step: 1) { Text(String(format: "%.0f WPM", c.wpm)).font(.system(size: 12.5).monospacedDigit()).frame(width: 54, alignment: .leading) }
                if let w = c.receiver?.signal?.wpm { Button("Match \(Int(w.rounded()))") { c.wpm = max(5, min(50, w.rounded())) }.controlSize(.small).help("Send at their speed") }
                Picker("Spacing", selection: $c.overall) { Text("Normal").tag(0.0); ForEach([5.0, 8.0, 10.0, 12.0, 15.0], id: \.self) { Text("\(Int($0)) WPM overall").tag($0) } }
                    .frame(width: 190).controlSize(.small).help("Farnsworth: characters at full speed with longer gaps")
                Spacer(minLength: 4)
                Button("Clear") { c.draft = "" }.disabled(c.draft.isEmpty)
                Button(c.listening ? "Stop" : "Listen") { c.listen() }.disabled(c.busy || c.preview == nil || c.draft.isEmpty).help("Hear it in the speaker. Nothing is transmitted")
                if c.source == .radio { armButton }
                if c.source == .radio && c.tx?.state == "sending" { Button("Add to this over") { c.addToOver() }.disabled(c.draftProblem != nil) }
                if c.busy || c.tx?.unknown == true {
                    Button { c.abort() } label: { Label("STOP (Esc)", systemImage: "stop.circle.fill").font(.system(size: 13, weight: .heavy)).frame(width: 130, height: 24) }
                        .buttonStyle(.borderedProminent).tint(Theme.red).help("Stop sending now and return to receive")
                } else {
                    Button { c.send() } label: { Text(c.source == .practice ? "Send (practice)" : "Transmit").font(.system(size: 13, weight: .bold)).frame(width: 130, height: 24) }
                        .buttonStyle(.borderedProminent).tint(c.source == .practice ? Theme.purple : Theme.red).disabled(c.sendProblem != nil)
                        .keyboardShortcut(.return, modifiers: .command).help("⌘↩. Nothing is sent until you press this")
                }
            }
            HStack(spacing: 6) {
                Text(note).font(.system(size: 11.5)).foregroundStyle(c.armed && c.source == .radio ? Theme.amber : Theme.text2).lineLimit(1)
                if c.source == .radio && c.armProblem == CwDesk.txOff {
                    Button("Turn on transmit") { e.turnOnTransmit() }.controlSize(.small).help("Turns on Enable TX and reconnects. Nothing is sent until you press Transmit")
                }
                Spacer(minLength: 4)
                if c.testArmed && c.testedOver {
                    Text("Was the signal clean?").font(.system(size: 12))
                    Button("Yes, keep CW transmit") { c.validated = true; c.testArmed = false }.controlSize(.small)
                    Button("No") { c.validated = false; c.disarm() }.controlSize(.small)
                }
            }
        })
        .fixedSize(horizontal: false, vertical: true)
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(c.onAir ? Theme.red : .clear, lineWidth: 2))
    }
    var note: String {
        if c.source == .practice { return c.sendProblem.flatMap { c.draft.isEmpty ? nil : $0 } ?? "Practice: this goes to your speaker only" }
        if c.busy { return c.tx?.rfHz.map { String(format: "On %.3f kHz (dial + tone), audio tone in USB", $0 / 1000) } ?? "Preparing" }
        if !c.draft.isEmpty, let p = c.sendProblem { return p }
        if !c.armed { return c.armProblem ?? "CW transmit is off. Typing never transmits" }
        let hz = e.status?.radioDialHz.map { String(format: "%.3f kHz", (Double($0) + c.replyTone) / 1000) } ?? "?"
        return "Ready: would send on \(hz) as an audio tone of \(Int(c.replyTone)) Hz in USB\(c.zeroBeat && c.receiver?.signal?.hz.rounded() == c.replyTone ? ", on their frequency" : "")"
    }
    @ViewBuilder var armButton: some View {
        if c.armed { Button { c.disarm() } label: { Label("CW TX on", systemImage: "lock.open.fill") }.tint(Theme.amber).buttonStyle(.bordered).help("Click to turn CW transmit off. Other programs can't transmit while it's on") }
        else { Button { c.arm() } label: { Label("CW TX off", systemImage: "lock.fill") }.disabled(c.armProblem != nil).help(c.armProblem ?? "Allow this tab to transmit. Nothing is sent until you press Transmit") }
    }
    func progress(_ o: CwOwn) -> some View {
        HStack(spacing: 10) {
            (Text(o.sent).foregroundColor(Theme.green) + Text(o.now).foregroundColor(.white).underline().bold() + Text(o.rest).foregroundColor(Theme.text2))
                .font(.system(size: 15, design: .monospaced)).lineLimit(2).truncationMode(.head)
            Spacer(minLength: 4)
            ProgressView(value: min(1, o.elapsed / max(0.1, o.total))).frame(width: 110)
            Text(String(format: "%.0f s left", max(0, o.total - o.elapsed))).font(.system(size: 12).monospacedDigit()).frame(width: 58, alignment: .trailing)
        }
        .padding(8).background(RoundedRectangle(cornerRadius: 6).fill((c.source == .practice ? Theme.purple : Theme.red).opacity(0.18)))
    }
}

/// The reply buttons, wrapping onto as many rows as they need.
struct FlowButtons: View {
    let items: [CwMacro]; let edit: () -> Void; let pick: (CwMacro) -> Void
    var body: some View {
        Flow(spacing: 6) {
            ForEach(items) { m in Button(m.name) { pick(m) }.help(m.text) }
            Button { edit() } label: { Image(systemName: "pencil") }.help("Edit these buttons and your station details").accessibilityLabel("Edit buttons")
        }.controlSize(.small)
    }
}
struct Flow: Layout {
    var spacing: CGFloat
    func place(_ width: CGFloat, _ views: Subviews) -> (size: CGSize, at: [CGPoint]) {
        var at: [CGPoint] = [], x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0
        for v in views { let s = v.sizeThatFits(.unspecified); if x > 0 && x + s.width > width { x = 0; y += row + spacing; row = 0 }; at.append(CGPoint(x: x, y: y)); x += s.width + spacing; row = max(row, s.height) }
        return (CGSize(width: width.isFinite ? width : x, height: y + row), at)
    }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize { place(proposal.width ?? .infinity, subviews).size }
    func placeSubviews(in b: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (v, p) in zip(subviews, place(b.width, subviews).at) { v.place(at: CGPoint(x: b.minX + p.x, y: b.minY + p.y), proposal: .unspecified) }
    }
}

// MARK: - Right-hand column

struct CwContact: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        Panel(title: "Contact", icon: "person.text.rectangle", iconColor: Theme.green, accessory: AnyView(Button("New") { c.newContact() }.controlSize(.small))) {
            let s = c.suggestions
            if !s.isEmpty {
                Text("Heard. Click to fill in:").font(.system(size: 11.5)).foregroundStyle(Theme.text2)
                Flow(spacing: 6) { ForEach(s.indices, id: \.self) { i in Button("\(s[i].0) \(s[i].1)") { c.accept(s[i]) } } }.controlSize(.small)
            }
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 8, verticalSpacing: 6) {
                GridRow { label("Call"); field("", $c.call, "Their callsign").gridCellColumns(3) }
                GridRow { label("Sent"); field("599", $c.rstSent, "Report sent"); label("Rcvd"); field("", $c.rstRcvd, "Report received") }
                GridRow { label("Name"); field("", $c.name, "Their name"); label("Grid"); field("", $c.grid, "Their grid") }
                GridRow { label("QTH"); field("", $c.qth, "Their location").gridCellColumns(3) }
                GridRow { label("Notes"); field("", $c.notes, "Notes").gridCellColumns(3) }
            }
            Button { c.logOpen = true } label: { Text("Review and log…").frame(maxWidth: .infinity) }
                .disabled(c.call.isEmpty || c.source == .practice).help(c.source == .practice ? "Practice contacts are not logged" : "Check everything before it is saved")
        }
        .fixedSize(horizontal: false, vertical: true)
    }
    func label(_ t: String) -> some View { Text(t).font(.system(size: 12)).foregroundStyle(Theme.text2) }
    func field(_ p: String, _ b: Binding<String>, _ name: String) -> some View { TextField(p, text: b).textFieldStyle(.roundedBorder).font(.system(size: 12.5, design: .monospaced)).accessibilityLabel(name) }
}

struct CwSignals: View {
    @Bindable var c: CwDesk
    var body: some View {
        let others = c.receiver?.others ?? []
        Panel(title: "Other signals (experimental)", icon: "waveform.path.ecg", iconColor: Theme.purple, accessory: AnyView(
            Picker("", selection: $c.otherCount) { ForEach([0, 2, 4, 8], id: \.self) { Text($0 == 0 ? "Off" : "\($0)").tag($0) } }.labelsHidden().frame(width: 62).controlSize(.small).accessibilityLabel("How many other signals to read")
        )) {
            if others.isEmpty { Text(c.otherCount == 0 ? "Off: only the chosen signal is read" : "None readable now").font(.system(size: 12)).foregroundStyle(Theme.text3) }
            ForEach(others) { o in
                Button { c.select(o.hz) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(String(format: "%.0f Hz · ", o.hz) + (o.wpm.map { String(format: "%.0f WPM · ", $0) } ?? "") + String(format: "%+.0f dB", o.snr)).font(.system(size: 11.5).monospacedDigit()).foregroundStyle(Theme.purple)
                        Text(c.background1[o.id]?.trimmingCharacters(in: .whitespaces) ?? "…").font(.system(size: 12, design: .monospaced)).lineLimit(1).truncationMode(.head)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(6)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Theme.inset)).contentShape(Rectangle())
                }.buttonStyle(.plain).help("Read this one instead")
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct CwReceiverPanel: View {
    @Bindable var c: CwDesk
    var body: some View {
        Panel(title: "Receiver", icon: "dial.low", iconColor: Theme.amber, accessory: AnyView(Button("Reset") { c.resetReceiver() }.controlSize(.small).help("Forget the signal's speed and start again"))) {
            LabeledSlider(label: "Bandwidth", value: $c.bandwidth, range: 50...400, step: 10) { String(format: "%.0f Hz", $0) }
            LabeledSlider(label: "Sensitivity", value: $c.sensitivity, range: 0...10, step: 1) { String(format: "%.0f", $0) }
            LabeledSlider(label: "Speed", value: $c.fixedWpm, range: 0...50, step: 1) { $0 < 5 ? "Auto" : String(format: "%.0f WPM", $0) }
            Toggle("Follow a drifting signal", isOn: $c.track)
            Toggle("Keep reading on other tabs", isOn: $c.background)
            Divider()
            Toggle("Reply on their frequency", isOn: $c.zeroBeat).help("In USB, sending at the pitch you hear puts you on exactly their frequency")
            LabeledSlider(label: "Own tone", value: $c.ownTone, range: 300...1000, step: 10) { String(format: "%.0f Hz", $0) }
            LabeledSlider(label: "TX drive", value: $c.drive, range: 0.1...1, step: 0.05) { String(format: "%.0f%%", $0 * 100) }
            Button("CW transmit set-up…") { c.setupOpen = true }.controlSize(.small)
            if let r = c.receiver {
                Text(String(format: "Decoder %.1f%% CPU · text %.1f s behind", r.load * 100, r.latency) + (r.dropped > 0 ? " · \(r.dropped) B lost" : "") + ((c.tx?.gaps ?? 0) > 0 ? " · \(c.tx!.gaps) TX gaps" : ""))
                    .font(.system(size: 11).monospacedDigit()).foregroundStyle(r.dropped > 0 ? Theme.amber : Theme.text3)
            }
        }
        .toggleStyle(.checkbox).font(.system(size: 12))
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct CwPractice: View {
    @Bindable var c: CwDesk
    var body: some View {
        Panel(title: "Practice", icon: "graduationcap", iconColor: Theme.purple, accessory: AnyView(HStack(spacing: 6) {
            Button("Stop") { c.stopPractice() }; Button("Start") { c.startPractice() }.buttonStyle(.borderedProminent).tint(Theme.purple)
        }.controlSize(.small))) {
            Picker("", selection: $c.pKind) { Text("Contact you answer").tag("partner"); Text("Listen to a contact").tag("qso"); Text("Random callsigns").tag("calls"); Text("Your own text").tag("text") }.labelsHidden()
            if c.pKind == "text" { TextField("Text to send", text: $c.pText).textFieldStyle(.roundedBorder).font(.system(size: 12, design: .monospaced)) }
            LabeledSlider(label: "Speed", value: $c.pWpm, range: 5...50, step: 1) { String(format: "%.0f WPM", $0) }
            LabeledSlider(label: "Overall", value: $c.pOverall, range: 0...30, step: 1) { $0 < 2 ? "Same" : String(format: "%.0f WPM", $0) }
            LabeledSlider(label: "Signal", value: $c.pSnr, range: -10...30, step: 1) { String(format: "%+.0f dB", $0) }
            DisclosureGroup("Conditions") {
                LabeledSlider(label: "Tone", value: $c.pTone, range: 300...1200, step: 10) { String(format: "%.0f Hz", $0) }
                LabeledSlider(label: "Noise", value: $c.pNoise, range: 0...0.15) { String(format: "%.0f%%", $0 * 100) }
                LabeledSlider(label: "Fading", value: $c.pFade, range: 0...30, step: 1) { String(format: "%.0f dB", $0) }
                LabeledSlider(label: "Drift", value: $c.pDrift, range: -60...60, step: 5) { String(format: "%+.0f/min", $0) }
                LabeledSlider(label: "Hand", value: $c.pJitter, range: 0...0.3) { String(format: "%.0f%%", $0 * 100) }
                LabeledSlider(label: "Static", value: $c.pCrashes, range: 0...10, step: 1) { String(format: "%.0f/s", $0) }
                Stepper("Other stations: \(c.pQrm)", value: $c.pQrm, in: 0...6)
            }.font(.system(size: 12))
            LabeledSlider(label: "Volume", value: $c.volume, range: 0...1) { String(format: "%.0f%%", $0 * 100) }
            Toggle("Hide what was sent", isOn: $c.pHide)
            Toggle("Decode my own sending too", isOn: $c.pLoop)
            TextField("Type what you hear", text: $c.pGuess).textFieldStyle(.roundedBorder).font(.system(size: 12, design: .monospaced))
            if let s = c.practiceScore { Text("You have \(s)").font(.system(size: 12, weight: .semibold)) }
            if let a = c.labState?.answer, !a.isEmpty, !c.pHide { Text(a).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.text2).textSelection(.enabled) }
            HStack { Button("Decode a WAV…") { c.openWav(fast: NSEvent.modifierFlags.contains(.option)) }.help("Hold ⌥ to decode as fast as possible, without sound"); Button("Save as WAV…") { c.exportWav() } }.controlSize(.small)
            if let l = c.labState, l.length > 0 { ProgressView(value: min(1, l.position / l.length)) }
        }
        .toggleStyle(.checkbox).font(.system(size: 12))
        .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: - Sheets

struct CwLogSheet: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        let q = c.loggedEntry
        VStack(alignment: .leading, spacing: 14) {
            Text("Log this contact").font(.system(size: 16, weight: .semibold))
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow { label("Callsign"); TextField("", text: $c.call); label("Start (UTC)"); DatePicker("", selection: Binding(get: { c.started ?? Date() }, set: { c.started = $0 }), displayedComponents: [.date, .hourAndMinute]).labelsHidden() }
                GridRow { label("RST sent"); TextField("", text: $c.rstSent); label("RST received"); TextField("", text: $c.rstRcvd) }
                GridRow { label("Name"); TextField("", text: $c.name); label("QTH"); TextField("", text: $c.qth) }
                GridRow { label("Grid"); TextField("", text: $c.grid); label("Power (W)"); TextField("", text: $c.power) }
                GridRow { label("Notes"); TextField("", text: $c.notes).gridCellColumns(3) }
            }
            .environment(\.timeZone, TimeZone(identifier: "UTC")!)
            Text(String(format: "%.3f kHz (dial + tone) · %@ · CW · %@ · ends now", Double(q.freqHz) / 1000, Band.of(q.freqHz)?.name ?? "band unknown", q.myCall.isEmpty ? "your callsign is not set" : q.myCall)).font(.system(size: 12)).foregroundStyle(Theme.text2)
            Toggle("Keep the conversation with the entry", isOn: $c.keepTranscript)
            if c.keepTranscript, let t = q.transcript { ScrollView { Text(t).font(.system(size: 11.5, design: .monospaced)).frame(maxWidth: .infinity, alignment: .leading) }.frame(height: 90) }
            if e.qrzAuto { Text("It will also be sent to QRZ, as set in Settings.").font(.system(size: 12)).foregroundStyle(Theme.amber) }
            HStack { Spacer(); Button("Cancel") { c.logOpen = false }.keyboardShortcut(.cancelAction); Button("Save to log") { c.saveLog() }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent) }
        }
        .padding(20).frame(width: 600)
    }
    func label(_ t: String) -> some View { Text(t).foregroundStyle(Theme.text2).font(.system(size: 12)) }
}

struct CwSetupSheet: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("CW transmit set-up").font(.system(size: 16, weight: .semibold))
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.green)
                VStack(alignment: .leading) { Text("Audio tone in USB").bold(); Text("Used here. The radio stays in USB and sends a clean, shaped tone. Others hear ordinary CW at the dial frequency plus the tone.").foregroundStyle(Theme.text2) }
            }
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "xmark.circle").foregroundStyle(Theme.text3)
                VStack(alignment: .leading) { Text("Keyed by the radio").bold(); Text("Not available. nG's guide lists no USB command that keys or sends CW, so BierWave does not guess one.").foregroundStyle(Theme.text2) }
            }
            Divider()
            Text(c.validated ? "You have tested this. CW transmit still starts off each time." : "Test it once, into a dummy load:").bold()
            VStack(alignment: .leading, spacing: 4) {
                Text("1. Connect a 50 ohm dummy load, not an antenna, and set a CW frequency.")
                Text("2. Press Enable for a test, fill in a short message such as TEST, and press Transmit.")
                Text("3. Listen on another receiver: one clean tone at dial + tone, no clicks, the right speed.")
                Text("4. Check that the radio returns to receive, and that STOP ends a longer message at once.")
                Text("5. Answer the question under the composer.")
            }.foregroundStyle(Theme.text2)
            if let p = c.armProblem { Text(p).foregroundStyle(Theme.amber) }
            HStack {
                if c.validated { Button("Forget the test") { c.validated = false; c.disarm() } }
                Spacer()
                Button("Close") { c.setupOpen = false }.keyboardShortcut(.cancelAction)
                Button("Enable for a test") { c.arm(test: true); c.setupOpen = false }.disabled(c.armProblem != nil || c.armed)
            }
        }
        .font(.system(size: 12.5)).fixedSize(horizontal: false, vertical: true).padding(20).frame(width: 540)
    }
}

struct CwMacroSheet: View {
    @Bindable var e: Engine
    @Bindable var c: CwDesk
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Your station and reply buttons").font(.system(size: 16, weight: .semibold))
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 6) {
                GridRow { label("Callsign"); TextField("e.g. N0XYZ", text: $e.myCall); label("Grid"); TextField("e.g. FN31", text: $e.myGrid) }
                GridRow { label("Name"); TextField("", text: $c.myName); label("QTH"); TextField("e.g. TOWN ST", text: $c.myQth) }
                GridRow { label("Rig"); TextField("e.g. TRUSDX", text: $c.rig); label("Antenna"); TextField("e.g. EFHW", text: $c.antenna) }
                GridRow { label("Power"); TextField("e.g. 5W", text: $c.power) }
            }
            Divider()
            ScrollView {
                VStack(spacing: 6) {
                    ForEach($c.macros) { $m in
                        HStack { TextField("Name", text: $m.name).frame(width: 110); TextField("Text", text: $m.text).font(.system(size: 12, design: .monospaced))
                            Button { c.macros.removeAll { $0.id == m.id } } label: { Image(systemName: "trash") }.buttonStyle(.plain).accessibilityLabel("Delete \(m.name)") }
                    }
                }
            }.frame(height: 250)
            Text("Words in braces are filled in: {MYCALL} {HISCALL} {MYNAME} {MYQTH} {MYGRID} {RST} {POWER} {RIG} {ANTENNA}. Signs sent as one character: <AR> <SK> <KN> <BT>.").font(.system(size: 11.5)).foregroundStyle(Theme.text2).fixedSize(horizontal: false, vertical: true)
            HStack { Button("Add") { c.macros.append(CwMacro(name: "New", text: "")) }; Button("Restore the originals") { c.macros = CwDesk.defaultMacros }; Spacer(); Button("Done") { c.macrosOpen = false }.keyboardShortcut(.defaultAction) }
        }
        .textFieldStyle(.roundedBorder).padding(20).frame(width: 620)
    }
    func label(_ t: String) -> some View { Text(t).foregroundStyle(Theme.text2).font(.system(size: 12)) }
}
