// A tiny host for exercising NoSignal.saver without installing it:
// loads the bundle, puts its principal view in a window, animates it for a
// while, and writes what the view drew to a PNG.
//
//   swiftc -O scripts/saver-host.swift -o /tmp/saver-host
//   /tmp/saver-host dist/NoSignal.saver /tmp/saver.png 8      # seconds
//   SAVER_HOST_ROUNDS=3 /tmp/saver-host ...   # Options clicked three times
//   SAVER_HOST_HOLD=8 /tmp/saver-host ...     # show the sheet, press nothing for 8 s
//
import AppKit
import ScreenSaver

let args = CommandLine.arguments
guard args.count >= 3 else {
    print("usage: saver-host <bundle.saver> <out.png> [seconds]")
    exit(2)
}
let seconds = args.count > 3 ? Double(args[3]) ?? 5 : 5

guard let bundle = Bundle(path: args[1]) else { print("no bundle at \(args[1])"); exit(1) }
guard bundle.load() else { print("bundle failed to load"); exit(1) }
guard let cls = bundle.principalClass as? ScreenSaverView.Type else {
    print("principal class is not a ScreenSaverView: \(String(describing: bundle.principalClass))")
    exit(1)
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let frame = NSRect(x: 100, y: 100, width: 640, height: 480)
let window = NSWindow(contentRect: frame, styleMask: [.titled, .closable], backing: .buffered, defer: false)
window.title = "NoSignal saver host"
guard let view = cls.init(frame: NSRect(origin: .zero, size: frame.size), isPreview: false) else {
    print("initWithFrame:isPreview: returned nil"); exit(1)
}
window.contentView = view
window.makeKeyAndOrderFront(nil)
// SAVER_HOST_DRAW_ONLY=1: never start the animation, only redraw the view on
// a timer, the way the System Settings preview can drive a saver.
// SAVER_HOST_DRAW_ONCE=1 is stricter still: draw the view once and never
// again, as a fresh preview host does; a saver that waits to be started
// freezes on that first frame.
if ProcessInfo.processInfo.environment["SAVER_HOST_DRAW_ONCE"] == "1" {
    DispatchQueue.main.async { view.display() }
    print("draw once: no startAnimation, no more redraws")
} else if ProcessInfo.processInfo.environment["SAVER_HOST_DRAW_ONLY"] == "1" {
    Timer.scheduledTimer(withTimeInterval: 1.0 / 30.0, repeats: true) { _ in view.display() }
    print("draw only: no startAnimation")
} else {
    view.startAnimation()
}
print("animating for \(seconds)s, interval \(view.animationTimeInterval)")

func snapshot(_ v: NSView, _ path: String) {
    guard let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { print("no rep"); return }
    v.cacheDisplay(in: v.bounds, to: rep)
    if let png = rep.representation(using: .png, properties: [:]) {
        try? png.write(to: URL(fileURLWithPath: path))
        print("wrote \(path) \(rep.pixelsWide)x\(rep.pixelsHigh)")
    }
}

func allSubviews(_ v: NSView) -> [NSView] { v.subviews + v.subviews.flatMap(allSubviews) }

// Exercise the settings sheet the way System Settings does, `rounds` times
// (SAVER_HOST_ROUNDS, default 1): ask a fresh zero-size preview view (a
// "ghost") for the sheet, present it on the window, change a few controls,
// click Save, and check the sheet really ended.  SAVER_HOST_ALL_OFF=1 unticks
// every monitor instead of only monitor 2.
let rounds = Int(ProcessInfo.processInfo.environment["SAVER_HOST_ROUNDS"] ?? "1") ?? 1
// SAVER_HOST_HOLD=N: show one sheet and press nothing for N seconds (another
// host opening Options should make it save and close); exit 0 if it ended.
let hold = Double(ProcessInfo.processInfo.environment["SAVER_HOST_HOLD"] ?? "")
var ended = 0

func exerciseSheet(_ round: Int) {
    if round > rounds {
        print("sheet rounds ended: \(ended)/\(rounds)")
        view.stopAnimation()
        exit(ended == rounds ? 0 : 1)
    }
    var ghost: ScreenSaverView? = cls.init(frame: .zero, isPreview: true)
    let maybeSheet: NSWindow? = autoreleasepool { ghost?.hasConfigureSheet == true ? ghost?.configureSheet : nil }
    ghost = nil // System Settings may let the asking view go at once
    guard let sheet = maybeSheet else { print("round \(round): no sheet"); exit(1) }
    print("round \(round): sheet \(sheet.frame.size), window \(Unmanaged.passUnretained(sheet).toOpaque())")
    window.beginSheet(sheet) { _ in
        ended += 1
        print("round \(round): sheet ended")
    }
    if let hold = hold {
        print("holding the sheet for \(hold)s")
        DispatchQueue.main.asyncAfter(deadline: .now() + hold) {
            print("held sheet ended: \(ended == 1)")
            view.stopAnimation()
            exit(ended == 1 ? 0 : 1)
        }
        return
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
        let attached = sheet.sheetParent != nil && sheet.isVisible
        print("round \(round): attached and visible: \(attached)")
        if let content = sheet.contentView {
            if round == 1 {
                // Controls are layer-backed; a PDF render shows them, a view cache does not.
                sheet.displayIfNeeded()
                let pdf = content.dataWithPDF(inside: content.bounds)
                if let img = NSImage(data: pdf), let tiff = img.tiffRepresentation, let rep = NSBitmapImageRep(data: tiff),
                   let png = rep.representation(using: .png, properties: [:]) {
                    let path = args[2].replacingOccurrences(of: ".png", with: "-sheet.png")
                    try? png.write(to: URL(fileURLWithPath: path))
                    print("wrote \(path) \(rep.pixelsWide)x\(rep.pixelsHigh)")
                }
            }
            let popups = allSubviews(content).compactMap { $0 as? NSPopUpButton }
            popups.first?.selectItem(at: round % 3) // channel order changes each round
            let allOff = ProcessInfo.processInfo.environment["SAVER_HOST_ALL_OFF"] == "1"
            let titles: Set<String> = allOff ? ["1", "2", "3", "4"] : ["2"]
            for check in allSubviews(content).compactMap({ $0 as? NSButton }) where titles.contains(check.title) {
                check.state = .off
            }
            let save = allSubviews(content).compactMap { $0 as? NSButton }.first { $0.title == "Save" }
            print("round \(round): popups=\(popups.count) save=\(save != nil)")
            save?.performClick(nil)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) { exerciseSheet(round + 1) }
    }
}

DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
    print("view animating at the end: \(view.isAnimating)")
    snapshot(view, args[2])
    if view.hasConfigureSheet {
        exerciseSheet(1)
    } else {
        view.stopAnimation()
        exit(0)
    }
}
app.run()
