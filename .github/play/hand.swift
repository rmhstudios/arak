// Looks at the screen, clicks and types: what `play.sh` needs to use a Windows
// program the way a person would.
import AppKit
import Vision

// Wine reads key codes, not characters. US layout: each key with and without
// shift.
let keys: [Character: (code: UInt16, shift: Bool)] = {
    let rows: [(String, String, [UInt16])] = [
        ("`1234567890-=", "~!@#$%^&*()_+", [50, 18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24]),
        ("qwertyuiop[]\\", "QWERTYUIOP{}|", [12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30, 42]),
        ("asdfghjkl;'", "ASDFGHJKL:\"", [0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39]),
        ("zxcvbnm,./ ", "ZXCVBNM<>? ", [6, 7, 8, 9, 11, 45, 46, 43, 47, 44, 49]),
    ]
    var out: [Character: (code: UInt16, shift: Bool)] = [:]
    for (plain, shifted, codes) in rows {
        for (key, code) in zip(shifted, codes) { out[key] = (code, true) }
        for (key, code) in zip(plain, codes) { out[key] = (code, false) }
    }
    return out
}()

func post(_ event: CGEvent?) {
    event?.post(tap: .cghidEventTap)
    usleep(50_000)
}

func press(_ code: UInt16, shift: Bool = false) {
    let shiftKey: UInt16 = 56
    if shift { post(CGEvent(keyboardEventSource: nil, virtualKey: shiftKey, keyDown: true)) }
    for down in [true, false] {
        let key = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
        key?.flags = shift ? .maskShift : []
        post(key)
    }
    if shift { post(CGEvent(keyboardEventSource: nil, virtualKey: shiftKey, keyDown: false)) }
}

func click(_ at: CGPoint) {
    for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        post(CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left))
    }
}

/// The text on the screen and the middle of each piece, in points.
func texts() -> [(String, CGPoint)] {
    let file = NSTemporaryDirectory() + "hand.png"
    let camera = Process()
    camera.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    camera.arguments = ["-x", file]
    try? camera.run()
    camera.waitUntilExit()
    defer { try? FileManager.default.removeItem(atPath: file) }
    let request = VNRecognizeTextRequest()
    request.usesLanguageCorrection = false
    try? VNImageRequestHandler(url: URL(fileURLWithPath: file)).perform([request])
    let screen = CGDisplayBounds(CGMainDisplayID())
    return (request.results ?? []).compactMap { found in
        guard let text = found.topCandidates(1).first?.string else { return nil }
        let box = found.boundingBox
        return (text, CGPoint(x: box.midX * screen.width, y: (1 - box.midY) * screen.height))
    }
}

/// To compare by: the reader drops spaces and has its own idea of apostrophes.
func plain(_ text: String) -> String {
    text.lowercased().filter { $0.isLetter || $0.isNumber || $0 == "!" }
}

let args = CommandLine.arguments
switch args.count > 1 ? args[1] : "" {
case "windows":
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    // A game that fills the screen is on a layer of its own.
    let system = ["Dock", "Window Server", "Control Center", "SystemUIServer", "Spotlight", "Finder"]
    for w in all as? [[String: Any]] ?? [] where !system.contains(w["kCGWindowOwnerName"] as? String ?? "") {
        let b = w["kCGWindowBounds"] as? [String: Any] ?? [:]
        let at = ["X", "Y", "Width", "Height"].map { "\(b[$0] ?? 0)" }.joined(separator: " ")
        print("\(w["kCGWindowNumber"] ?? 0)\t\(w["kCGWindowOwnerName"] ?? "")\t\(at)\t\(w["kCGWindowName"] ?? "")")
    }
case "read":
    for (text, at) in texts() { print("\(Int(at.x)) \(Int(at.y))\t\(text)") }
case "tap":
    // tap TEXT [DOWN]: clicks the first piece of text that holds TEXT, or
    // DOWN points below it.
    let wanted = plain(args[2])
    guard let (_, at) = texts().first(where: { plain($0.0).contains(wanted) }) else { exit(1) }
    click(CGPoint(x: at.x, y: at.y + (args.count > 3 ? Double(args[3])! : 0)))
case "type":
    // From standard input, so it is in no process list.
    for c in readLine() ?? "" {
        guard let key = keys[c] else {
            print("a character has no key here")
            exit(1)
        }
        press(key.code, shift: key.shift)
    }
case "key":
    press(UInt16(args[2])!)
case "allowed":
    print("accessibility \(AXIsProcessTrusted()), pictures \(CGPreflightScreenCaptureAccess())")
default:
    exit(2)
}
