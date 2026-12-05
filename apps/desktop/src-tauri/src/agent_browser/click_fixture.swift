// Test-only runner for the real macOS DOM, without a visible window, server, or saved profile.
import AppKit
import WebKit

let app = NSApplication.shared
let configuration = WKWebViewConfiguration()
configuration.websiteDataStore = .nonPersistent()
let page = WKWebView(frame: CGRect(x: 0, y: 0, width: 640, height: 480), configuration: configuration)
let script = String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self)
page.evaluateJavaScript(script) { value, error in
    guard let json = value as? String else {
        FileHandle.standardError.write(Data("\(String(describing: error))\n".utf8))
        exit(1)
    }
    print(json)
    exit(0)
}
DispatchQueue.main.asyncAfter(deadline: .now() + 10) {
    FileHandle.standardError.write(Data("The disposable WebKit page did not answer\n".utf8))
    exit(1)
}
app.run()
