// Measures how long a key takes to change the screen, in whatever window is in
// front: `delay.c` under Wine, or the one this opens itself.
import AppKit
import Metal
import QuartzCore
import ScreenCaptureKit

func post(_ event: CGEvent?) {
    event?.post(tap: .cghidEventTap)
    usleep(50_000)
}

func click(_ at: CGPoint) {
    for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        post(CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left))
    }
}

/// Watches the middle of the screen and notes when it turns light or dark.
final class Watch: NSObject, SCStreamOutput {
    private let lock = NSLock()
    private var light: Bool?
    private var changed: (light: Bool, at: UInt64)?
    private(set) var pictures = 0

    func stream(_: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of _: SCStreamOutputType) {
        guard let pixels = sample.imageBuffer,
            let info = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]],
            let shown = info.first?[.displayTime] as? UInt64
        else { return }
        CVPixelBufferLockBaseAddress(pixels, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        let row = CVPixelBufferGetHeight(pixels) / 2 * CVPixelBufferGetBytesPerRow(pixels)
        let middle = CVPixelBufferGetWidth(pixels) / 2 * 4
        let value = CVPixelBufferGetBaseAddress(pixels)!.load(fromByteOffset: row + middle, as: UInt8.self)
        lock.withLock {
            pictures += 1
            if light != (value > 127) {
                light = value > 127
                changed = (value > 127, shown)
            }
        }
    }

    func isLight() -> Bool? { lock.withLock { light } }

    /// When the screen last changed, if that was after `time`.
    func change(after time: UInt64) -> UInt64? {
        lock.withLock { changed.flatMap { $0.at > time ? $0.at : nil } }
    }
}

func milliseconds(_ ticks: UInt64) -> Double {
    var base = mach_timebase_info()
    mach_timebase_info(&base)
    return Double(ticks) * Double(base.numer) / Double(base.denom) / 1e6
}

/// Presses a key again and again and prints how long the screen took to change.
func delay(times: Int) async throws {
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    guard let display = content.displays.first else { exit(1) }
    let config = SCStreamConfiguration()
    config.width = 64
    config.height = 64
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.minimumFrameInterval = CMTime(value: 1, timescale: 240)
    config.showsCursor = false
    let watch = Watch()
    let stream = SCStream(
        filter: SCContentFilter(display: display, excludingWindows: []), configuration: config, delegate: nil)
    try stream.addStreamOutput(watch, type: .screen, sampleHandlerQueue: DispatchQueue(label: "watch"))
    try await stream.startCapture()
    click(CGPoint(x: display.frame.midX, y: display.frame.midY))
    try await Task.sleep(for: .seconds(1))
    var took: [Double] = []
    var missed = 0
    for _ in 0..<times {
        // At any moment between two refreshes.
        try await Task.sleep(for: .microseconds(150_000 + Int.random(in: 0..<50_000)))
        let pressed = mach_absolute_time()
        CGEvent(keyboardEventSource: nil, virtualKey: 3, keyDown: true)?.post(tap: .cghidEventTap)
        var change: UInt64?
        for _ in 0..<500 where change == nil {
            try await Task.sleep(for: .milliseconds(1))
            change = watch.change(after: pressed)
        }
        CGEvent(keyboardEventSource: nil, virtualKey: 3, keyDown: false)?.post(tap: .cghidEventTap)
        if let change { took.append(milliseconds(change - pressed)) } else { missed += 1 }
        if missed > 5 && took.isEmpty { break }
    }
    // A mouse that reports 500 times a second, for two seconds.
    for i in 0..<1000 {
        let move = CGEvent(
            mouseEventSource: nil, mouseType: .mouseMoved,
            mouseCursorPosition: CGPoint(x: display.frame.midX + Double(i % 100), y: display.frame.midY),
            mouseButton: .left)
        move?.post(tap: .cghidEventTap)
        try await Task.sleep(for: .microseconds(1800))
    }
    try await stream.stopCapture()
    took.sort()
    guard took.count > times / 2 else {
        print("the screen changed after \(took.count) of \(times) keys, \(watch.pictures) pictures")
        exit(1)
    }
    let at = { (part: Double) in String(format: "%.1f", took[Int(Double(took.count - 1) * part)]) }
    print("key to screen: median \(at(0.5)) ms, 10% \(at(0.1)), 90% \(at(0.9)), missed \(missed)")
}

/// The same window as `delay.c`, made by the Mac itself: as good as it gets.
final class Native: NSView {
    let metal = CAMetalLayer()
    var lit = false

    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) { if !event.isARepeat { lit.toggle() } }

    static func run(seconds: Double) {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        final class Key: NSWindow { override var canBecomeKey: Bool { true } }
        let key = Key(
            contentRect: NSScreen.main!.frame, styleMask: .borderless, backing: .buffered, defer: false)
        let view = Native(frame: key.frame)
        view.wantsLayer = true
        view.layer = view.metal
        view.metal.device = MTLCreateSystemDefaultDevice()
        view.metal.maximumDrawableCount = 2
        view.metal.drawableSize = key.frame.size
        key.contentView = view
        key.level = .mainMenu + 1
        key.makeKeyAndOrderFront(nil)
        key.makeFirstResponder(view)
        app.finishLaunching()
        app.activate(ignoringOtherApps: true)
        let queue = view.metal.device!.makeCommandQueue()!
        let end = Date(timeIntervalSinceNow: seconds)
        while Date() < end {
            guard let drawable = view.metal.nextDrawable() else { continue }
            while let event = app.nextEvent(matching: .any, until: nil, inMode: .default, dequeue: true) {
                app.sendEvent(event)
            }
            let pass = MTLRenderPassDescriptor()
            pass.colorAttachments[0].texture = drawable.texture
            pass.colorAttachments[0].loadAction = .clear
            pass.colorAttachments[0].storeAction = .store
            let shade = view.lit ? 1.0 : 0.0
            pass.colorAttachments[0].clearColor = MTLClearColor(red: shade, green: shade, blue: shade, alpha: 1)
            let buffer = queue.makeCommandBuffer()!
            buffer.makeRenderCommandEncoder(descriptor: pass)!.endEncoding()
            buffer.present(drawable)
            buffer.commit()
        }
    }
}

let args = CommandLine.arguments
switch args.count > 2 ? args[1] : "" {
case "measure":
    try await delay(times: Int(args[2])!)
case "native":
    Native.run(seconds: Double(args[2])!)
default:
    print("delay measure TIMES | native SECONDS")
    exit(2)
}
