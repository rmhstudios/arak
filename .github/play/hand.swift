// Looks at the windows on the screen, clicks and types: what `play.sh` needs
// to use a Windows program the way a person would.
import AppKit

// Wine reads key codes as well as characters. US layout; Steam Guard codes use
// digits and capitals, and Steam takes either case.
let keys: [UInt16: UInt16] = {
    let codes: [(String, UInt16)] = [
        ("2", 19), ("3", 20), ("4", 21), ("5", 23), ("6", 22), ("7", 26), ("8", 28), ("9", 25),
        ("b", 11), ("c", 8), ("d", 2), ("f", 3), ("g", 5), ("h", 4), ("j", 38), ("k", 40), ("m", 46),
        ("n", 45), ("p", 35), ("q", 12), ("r", 15), ("t", 17), ("v", 9), ("w", 13), ("x", 7), ("y", 16),
    ]
    return Dictionary(uniqueKeysWithValues: codes.map { ($0.0.utf16.first!, $0.1) })
}()

func windows() -> [[String: Any]] {
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    return (all as? [[String: Any]] ?? []).filter { ($0["kCGWindowLayer"] as? Int) == 0 }
}

func post(_ event: CGEvent?) {
    event?.post(tap: .cghidEventTap)
    usleep(60_000)
}

let args = CommandLine.arguments
switch args.count > 1 ? args[1] : "" {
case "windows":
    for w in windows() {
        let b = w["kCGWindowBounds"] as? [String: Any] ?? [:]
        let at = ["X", "Y", "Width", "Height"].map { "\(b[$0] ?? 0)" }.joined(separator: " ")
        print("\(w["kCGWindowNumber"] ?? 0)\t\(w["kCGWindowOwnerName"] ?? "")\t\(at)\t\(w["kCGWindowName"] ?? "")")
    }
case "type":
    for unit in args[2].utf16 {
        for down in [true, false] {
            let key = CGEvent(keyboardEventSource: nil, virtualKey: keys[unit] ?? 0, keyDown: down)
            key?.keyboardSetUnicodeString(stringLength: 1, unicodeString: [unit])
            post(key)
        }
    }
case "key":
    for down in [true, false] {
        post(CGEvent(keyboardEventSource: nil, virtualKey: UInt16(args[2])!, keyDown: down))
    }
case "click":
    let at = CGPoint(x: Double(args[2])!, y: Double(args[3])!)
    for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        post(CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left))
    }
case "allowed":
    print("accessibility \(AXIsProcessTrusted()), pictures \(CGPreflightScreenCaptureAccess())")
default:
    exit(2)
}
