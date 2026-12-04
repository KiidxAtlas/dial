import AppKit
import Darwin
import Foundation

/// `dial-macos-guest-host run RUN_DIR [PROJECT_ISO]`: boots one macOS guest from RUN_DIR and serves
/// the runner's stdio QMP subset (`qmp_capabilities`, `screendump`, `input-send-event`) by
/// relaying to the guest companion. Host screen capture and host input are never used.
///
/// Stdout carries QMP replies only; diagnostics go to stderr. Stdin closing stops the machine.
@main
enum DialMacGuestHost {
    static func main() {
        signal(SIGPIPE, SIG_IGN)
        do {
            let request = try parseRunArguments(Array(CommandLine.arguments.dropFirst()))
            let configuration = try makeMachineConfiguration(request)
            let showDisplay = ProcessInfo.processInfo.environment["DIAL_MAC_GUEST_STARTUP_DISPLAY"] == "1"
            let mailbox = HostMailbox()
            let machine = VirtualMachineHost(configuration: configuration, mailbox: mailbox, showDisplay: showDisplay)
            let display = showDisplay ? HostStartupDisplay(machine: machine.machine) : nil
            startStandardInputReader(into: mailbox)
            let session = HostSession(
                machine: machine,
                mailbox: mailbox,
                runDirectory: request.runDirectory,
                output: writeStandardOutput,
                errorOutput: writeStandardError,
                bootTimeout: MachineLayout.bootTimeoutSeconds,
                retryInterval: MachineLayout.retryIntervalSeconds,
                replyTimeoutSeconds: MachineLayout.replyTimeoutSeconds,
                startupPhase: { phase in
                    if let display {
                        DispatchQueue.main.async { display.update(phase) }
                    }
                })
            if showDisplay {
                // The AppKit event loop must stay responsive while the session blocks on its
                // mailbox, guest I/O, or machine shutdown. Keep the VM on the main queue.
                DispatchQueue.global(qos: .userInitiated).async {
                    let status = session.run()
                    DispatchQueue.main.async { exit(status) }
                }
                NSApplication.shared.run()
            } else {
                exit(session.run())
            }
        } catch let failure as HostFailure {
            writeStandardError(failure.message)
            exit(failure.exitCode)
        } catch {
            writeStandardError("unexpected failure: \(error.localizedDescription)")
            exit(5)
        }
    }
}
