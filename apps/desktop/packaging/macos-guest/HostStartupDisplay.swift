import AppKit
import Virtualization

/// The user's native boot window. It uses the VM framebuffer, not the guest companion or host
/// screen capture. Only shown for a user-started run, and detached once the companion connects.
final class HostStartupDisplay {
    private let window: NSWindow
    private let view: VZVirtualMachineView
    private let hint: NSTextField

    // Created, updated and detached only on the main thread.
    init(machine: VZVirtualMachine) {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)

        // Dial's App panel owns the run and its Stop button. Minimize or switch windows to
        // return to Dial without stopping boot; the window closes automatically at handoff.
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 960, height: 650),
            styleMask: [.titled, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false)
        window.title = "Virtual Mac Startup · Dial"
        window.isReleasedWhenClosed = false

        let view = VZVirtualMachineView()
        view.virtualMachine = machine
        view.capturesSystemKeys = false
        let hint = NSTextField(wrappingLabelWithString: "Starting the virtual Mac… Its display will appear below. To cancel, use Stop in Dial’s App panel.")
        let content = NSView()
        for child in [hint as NSView, view] {
            child.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(child)
        }
        NSLayoutConstraint.activate([
            hint.topAnchor.constraint(equalTo: content.topAnchor, constant: 10),
            hint.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 14),
            hint.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -14),
            view.topAnchor.constraint(equalTo: hint.bottomAnchor, constant: 10),
            view.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            view.bottomAnchor.constraint(equalTo: content.bottomAnchor),
        ])
        window.contentView = content
        self.window = window
        self.view = view
        self.hint = hint

        window.center()
        window.makeKeyAndOrderFront(nil)
        if #available(macOS 14.0, *) {
            app.activate()
        } else {
            app.activate(ignoringOtherApps: true)
        }
    }

    func update(_ phase: HostStartupPhase) {
        switch phase {
        case .waitingForCompanion:
            hint.stringValue = "Waiting for the Dial Guest Companion. If macOS shows a login screen below, sign in there. To cancel, use Stop in Dial’s App panel."
        case .companionConnected:
            view.virtualMachine = nil
            window.close()
        }
    }
}
