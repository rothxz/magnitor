// Magnitor Remote's native module: `mac-window`, an app's window on the Mac, live (Magnitor's
// data/src/screen.rs has the stream's format and why it is sealed).
//
// The view makes a P-256 key of its own when it is made and says so: `message("key <base64url>")`,
// the key's SEC1 bytes. The private half stays here. app.ts signs a request that names it (the
// Contract's `windowTicket`) and hands it back as `origin`, `path` and `auth`, and the view opens
// it. A new ticket (another `path` or `auth`) opens again. The Mac answers with its own key; both
// derive one AES-GCM key, and every record after the head is opened with it, in order.
//
// What the view tells the Contract, by `message`: `key …` once; `live` at the first frame;
// `stale` when the Mac's session ended (ask for a new ticket); `error <why>` when the Mac refused
// or couldn't be reached; `end <why>` when the Mac ended it; `closed` when the connection dropped.
//
// On iPhone and iPad the picture is also the Mac's mouse and keyboard, and each thing a finger
// does is said as `input …` (app.ts's `screenInput` sends it on), a spot as fractions of the
// picture: a tap clicks (`input tap fx fy`), a two-finger tap right-clicks (`input right fx fy`),
// a finger held still then moved drags (`input down`, `drag`, `up`), a finger that moves at once
// scrolls (`input scroll dx dy`, in the Mac's points). A pinch zooms the picture and two fingers
// pan it, here only. The prop `keyboard` ("1") shows the keyboard, whose typing is said as
// `input text <what>` and `input key delete`; `keyboard off` when it goes away.
import CryptoKit
import Foundation
import Network
#if os(macOS)
import AppKit
typealias WindowImage = NSImage
#else
import UIKit
typealias WindowImage = UIImage
#endif

final class RemoteModule: ExactModule {
    override class var views: [String: ExactNativeFactory] {
        ["mac-window": ExactNativeFactory { props, events in MacWindow(props, events) }]
    }
}

let exactModule: ExactModule.Type = RemoteModule.self

/// screen.rs's record kinds, and the key derivation's salt.
private enum Kind: UInt8 { case info = 1, frame = 2, alive = 3, end = 4 }
private let salt = Data("magnitor-window-v1".utf8)
private let contentType = "application/x-magnitor-window"

private func base64url(_ data: Data) -> String {
    data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
}

private func unbase64url(_ s: String) -> Data? {
    var b = s.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
    b += String(repeating: "=", count: (4 - b.count % 4) % 4)
    return Data(base64Encoded: b)
}

final class MacWindow: ExactNativeInstance {
    private let key = P256.KeyAgreement.PrivateKey()
    private let picture: PictureView
    private var link: Link?
    private var ticket = ""

    init(_ props: [String: String], _ events: ExactNativeEvents) {
        picture = PictureView()
        picture.events = events
        super.init(events: events)
        events.message("key \(base64url(key.publicKey.x963Representation))")
        try? setProps(props)
    }

    override var view: ExactNativeView { picture }

    override func setProps(_ props: [String: String]) throws {
        picture.wantsKeyboard(props["keyboard"] == "1")
        let origin = props["origin"] ?? "", target = props["path"] ?? "", auth = props["auth"] ?? ""
        let next = origin.isEmpty || target.isEmpty || auth.isEmpty ? "" : "\(origin) \(target) \(auth)"
        guard next != ticket else { return }
        ticket = next
        link?.cancel()
        link = nil
        guard !next.isEmpty else { return }
        guard let url = URL(string: origin), let host = url.host, let port = url.port.flatMap({ NWEndpoint.Port(rawValue: UInt16($0)) }) else {
            events.message("error The Mac’s address isn’t one this iPhone can open.")
            return
        }
        let hostHeader = origin.replacingOccurrences(of: "http://", with: "")
        let link = Link(host: host, port: port, request: "GET \(target) HTTP/1.1\r\nHost: \(hostHeader)\r\nAuthorization: \(auth)\r\nConnection: close\r\n\r\n",
                        key: key, events: events, picture: picture)
        self.link = link
        link.start()
    }

    override func destroy() {
        link?.cancel()
        link = nil
    }
}

/// The window's picture, fitted to the box, black around it.
#if os(macOS)
final class PictureView: ExactNativeView {
    weak var events: ExactNativeEvents?
    private let image = NSImageView()
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
        image.imageScaling = .scaleProportionallyUpOrDown
        image.frame = bounds
        image.autoresizingMask = [.width, .height]
        addSubview(image)
    }
    convenience init() { self.init(frame: .zero) }
    required init?(coder: NSCoder) { nil }

    func show(_ picture: WindowImage) { image.image = picture }
    func wantsKeyboard(_ on: Bool) {}
}
#else
final class PictureView: ExactNativeView, UIScrollViewDelegate, UIGestureRecognizerDelegate, UIKeyInput {
    weak var events: ExactNativeEvents?
    private let scroll = UIScrollView()
    private let image = UIImageView()
    private var fitted: (CGSize, CGSize) = (.zero, .zero)
    /// A held finger: where it went down, and whether it has moved far enough to be a drag.
    private var held: (start: CGPoint, dragging: Bool)?
    private var scrolled = CGPoint.zero
    private var keyboardOn = false
    private let tick = UISelectionFeedbackGenerator()

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        scroll.delegate = self
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = 5
        scroll.bouncesZoom = true
        scroll.showsHorizontalScrollIndicator = false
        scroll.showsVerticalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        // Two fingers pan the zoomed picture; one finger is the Mac's.
        scroll.panGestureRecognizer.minimumNumberOfTouches = 2
        image.contentMode = .scaleToFill
        image.isUserInteractionEnabled = true
        scroll.addSubview(image)
        addSubview(scroll)

        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        let right = UITapGestureRecognizer(target: self, action: #selector(rightTapped(_:)))
        right.numberOfTouchesRequired = 2
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(holding(_:)))
        hold.minimumPressDuration = 0.35
        let swipe = UIPanGestureRecognizer(target: self, action: #selector(swiping(_:)))
        swipe.maximumNumberOfTouches = 1
        swipe.delegate = self
        hold.delegate = self
        for g in [tap, right, hold, swipe] as [UIGestureRecognizer] { image.addGestureRecognizer(g) }
    }
    convenience init() { self.init(frame: .zero) }
    required init?(coder: NSCoder) { nil }

    func show(_ picture: WindowImage) {
        image.image = picture
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        scroll.frame = bounds
        guard let size = image.image?.size, size.width > 0, size.height > 0, bounds.width > 0, bounds.height > 0 else { return }
        // A new picture size or box fits again, unzoomed; a frame of the same size keeps the zoom.
        if fitted != (size, bounds.size) {
            fitted = (size, bounds.size)
            scroll.zoomScale = 1
            let k = min(bounds.width / size.width, bounds.height / size.height)
            image.frame = CGRect(x: 0, y: 0, width: size.width * k, height: size.height * k)
            scroll.contentSize = image.frame.size
        }
        center()
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { image }
    func scrollViewDidZoom(_ scrollView: UIScrollView) { center() }

    /// The picture in the middle of the box while it is smaller than it.
    private func center() {
        let w = image.frame.width, h = image.frame.height
        scroll.contentInset = UIEdgeInsets(top: max(0, (bounds.height - h) / 2), left: max(0, (bounds.width - w) / 2), bottom: 0, right: 0)
    }

    /// `p` in the picture, as fractions of it.
    private func spot(_ p: CGPoint) -> String {
        let b = image.bounds
        guard b.width > 0, b.height > 0 else { return "0.5 0.5" }
        let fx = min(1, max(0, p.x / b.width)), fy = min(1, max(0, p.y / b.height))
        return String(format: "%.4f %.4f", fx, fy)
    }

    private func say(_ text: String) { events?.message("input \(text)") }

    @objc private func tapped(_ g: UITapGestureRecognizer) {
        guard image.image != nil else { return }
        say("tap \(spot(g.location(in: image)))")
    }

    @objc private func rightTapped(_ g: UITapGestureRecognizer) {
        guard image.image != nil else { return }
        tick.selectionChanged()
        say("right \(spot(g.location(in: image)))")
    }

    /// Held still, then moved: a drag from where it went down. Held and let go without moving: a
    /// right-click, as a long press is on a phone.
    @objc private func holding(_ g: UILongPressGestureRecognizer) {
        guard image.image != nil else { return }
        let p = g.location(in: image)
        switch g.state {
        case .began:
            held = (p, false)
            tick.selectionChanged()
        case .changed:
            guard var h = held else { return }
            if !h.dragging, hypot(p.x - h.start.x, p.y - h.start.y) * scroll.zoomScale > 8 {
                h.dragging = true
                held = h
                say("down \(spot(h.start))")
            }
            if h.dragging { say("drag \(spot(p))") }
        case .ended:
            if let h = held { say(h.dragging ? "up \(spot(p))" : "right \(spot(h.start))") }
            held = nil
        case .cancelled, .failed:
            if let h = held, h.dragging { say("up \(spot(p))") }
            held = nil
        default:
            break
        }
    }

    /// A finger that moves at once scrolls the Mac, content following it, in the Mac's points.
    @objc private func swiping(_ g: UIPanGestureRecognizer) {
        guard let size = image.image?.size, image.bounds.width > 0 else { return }
        if g.state == .began { scrolled = .zero }
        let t = g.translation(in: image)
        // Picture points to the frame's pixels (near the Mac's points: a display's frame is at
        // most screen.rs's 1920 wide), over app.ts's `SCROLL`, which it multiplies by.
        let k = size.width / image.bounds.width / 1.6
        let dx = (t.x - scrolled.x) * k, dy = (t.y - scrolled.y) * k
        scrolled = t
        if dx != 0 || dy != 0 { say(String(format: "scroll %.1f %.1f", dx, dy)) }
    }

    func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { false }

    // The keyboard: typing goes to the Mac, never into a field here.
    func wantsKeyboard(_ on: Bool) {
        guard on != keyboardOn else { return }
        keyboardOn = on
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            if on { _ = self.becomeFirstResponder() } else if self.isFirstResponder { _ = self.resignFirstResponder() }
        }
    }
    override var canBecomeFirstResponder: Bool { keyboardOn }
    override func resignFirstResponder() -> Bool {
        let done = super.resignFirstResponder()
        if done && keyboardOn {
            keyboardOn = false
            events?.message("keyboard off")
        }
        return done
    }
    var hasText: Bool { true }
    func insertText(_ text: String) { say("text \(text)") }
    func deleteBackward() { say("key delete") }
    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    var keyboardType: UIKeyboardType = .asciiCapable
}
#endif

/// One connection to the Mac: the request sent, the head read, then each record opened in turn.
/// Everything runs on its own queue; only the picture is set on the main one.
private final class Link: @unchecked Sendable {
    private let connection: NWConnection
    private let queue = DispatchQueue(label: "magnitor.window")
    private let request: Data
    private let key: P256.KeyAgreement.PrivateKey
    private let events: ExactNativeEvents
    private weak var picture: PictureView?
    private var buffer = Data()
    private var head: [String: String]?
    private var status = 0
    private var sealing: SymmetricKey?
    private var next: UInt64 = 0
    private var live = false
    private var done = false

    init(host: String, port: NWEndpoint.Port, request: String, key: P256.KeyAgreement.PrivateKey, events: ExactNativeEvents, picture: PictureView) {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.connectionTimeout = 6
        let host = host.hasPrefix("[") ? String(host.dropFirst().dropLast()) : host
        connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: NWParameters(tls: nil, tcp: tcp))
        self.request = Data(request.utf8)
        self.key = key
        self.events = events
        self.picture = picture
    }

    func start() {
        connection.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                self.connection.send(content: self.request, completion: .contentProcessed { _ in })
                self.receive()
            case .failed, .waiting:
                self.finish("error Make sure your Mac is awake, on the same Wi‑Fi, and sharing in Magnitor’s Settings.")
            default:
                break
            }
        }
        connection.start(queue: queue)
    }

    func cancel() {
        queue.async { self.done = true }
        connection.cancel()
    }

    /// Says `message` once, then lets go of the connection.
    private func finish(_ message: String) {
        guard !done else { return }
        done = true
        events.message(message)
        connection.cancel()
    }

    private func receive() {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 18) { [weak self] data, _, complete, error in
            guard let self, !self.done else { return }
            if let data, !data.isEmpty {
                self.buffer.append(data)
                self.read(complete: complete)
            }
            if self.done { return }
            if complete || error != nil {
                // A refusal is read whole once the Mac closes; a stream that just stops dropped.
                if self.head != nil && self.sealing == nil { self.refusal() } else { self.finish("closed") }
                return
            }
            self.receive()
        }
    }

    private func read(complete: Bool) {
        if head == nil {
            guard let end = buffer.range(of: Data("\r\n\r\n".utf8)) else { return }
            let lines = String(decoding: buffer[buffer.startIndex..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
            buffer.removeSubrange(buffer.startIndex..<end.upperBound)
            status = Int(lines.first?.split(separator: " ").dropFirst().first ?? "") ?? 0
            var fields: [String: String] = [:]
            for line in lines.dropFirst() {
                guard let colon = line.firstIndex(of: ":") else { continue }
                fields[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            }
            head = fields
            guard status == 200, fields["content-type"] == contentType else { return refusalIfWhole() }
            guard let mac = fields["x-magnitor-key"].flatMap(unbase64url), let macKey = try? P256.KeyAgreement.PublicKey(x963Representation: mac),
                  let secret = try? key.sharedSecretFromKeyAgreement(with: macKey) else {
                return finish("error Your Mac answered in a way this iPhone can’t read. Update Magnitor on both.")
            }
            sealing = secret.hkdfDerivedSymmetricKey(using: SHA256.self, salt: salt, sharedInfo: key.publicKey.x963Representation + mac, outputByteCount: 32)
        }
        guard let sealing else { return refusalIfWhole() }
        while buffer.count >= 4, !done {
            let start = buffer.startIndex
            let length = buffer[start..<start + 4].reduce(0) { $0 << 8 | Int($1) }
            guard buffer.count >= 4 + length else { return }
            let sealed = buffer[start + 4..<start + 4 + length]
            buffer.removeSubrange(start..<start + 4 + length)
            guard length > 16, let plain = open(sealed, sealing) else {
                return finish("error The window’s stream didn’t check out, so it was closed.")
            }
            handle(plain)
        }
    }

    /// Record `next`, opened: nonce 4 zero bytes and the record's number.
    private func open(_ sealed: Data, _ key: SymmetricKey) -> Data? {
        var n = next.bigEndian
        let nonce = Data(count: 4) + Data(bytes: &n, count: 8)
        let sealed = Data(sealed)
        guard let nonce = try? AES.GCM.Nonce(data: nonce),
              let box = try? AES.GCM.SealedBox(nonce: nonce, ciphertext: sealed.prefix(sealed.count - 16), tag: sealed.suffix(16)),
              let plain = try? AES.GCM.open(box, using: key) else { return nil }
        next += 1
        return plain
    }

    private func handle(_ plain: Data) {
        guard let first = plain.first, let kind = Kind(rawValue: first) else { return }
        let body = plain.dropFirst()
        switch kind {
        case .info, .alive:
            break
        case .frame:
            guard let image = WindowImage(data: Data(body)) else { return }
            if !live {
                live = true
                events.message("live")
            }
            DispatchQueue.main.async { [weak picture] in picture?.show(image) }
        case .end:
            finish("end \(String(decoding: body, as: UTF8.self))")
        }
    }

    /// A refusal read once its declared length has come, rather than once the connection closes,
    /// which a server may hold open.
    private func refusalIfWhole() {
        guard let head, sealing == nil, let length = head["content-length"].flatMap({ Int($0) }), buffer.count >= length else { return }
        refusal()
    }

    /// The Mac's JSON answer instead of a stream: why it refused.
    private func refusal() {
        let j = (try? JSONSerialization.jsonObject(with: buffer)) as? [String: Any] ?? [:]
        let why = (j["message"] as? String) ?? (j["error"] as? String) ?? ""
        switch status {
        case 401 where (j["reason"] as? String) == "stale": finish("stale")
        case 401: finish("error This iPhone is no longer paired with the Mac. Pair it again in Settings.")
        case 403: finish("error Turn on iPhone › Allow Control from iPhone in Magnitor’s Settings on your Mac.")
        case 404, 405: finish("error Update Magnitor on your Mac to see its windows here.")
        case 429: finish("error Your Mac stopped answering this iPhone after too many failed attempts. Try again in 15 minutes.")
        default: finish("error \(why.isEmpty ? "Your Mac answered \(status)." : why)")
        }
    }
}
