import AppKit
import WebKit

@MainActor
final class CoreKarma: NSObject, NSApplicationDelegate, WKNavigationDelegate, WKDownloadDelegate {
    private let origin = URL(string: "http://127.0.0.1:8787/")!
    private let view = WKWebView()
    private let status = NSTextField(wrappingLabelWithString: "Opening CoreKarma…")
    private let copy = NSButton(title: "Copy local unlock code", target: nil, action: nil)
    private let restart = NSButton(title: "Reconnect local client", target: nil, action: nil)
    private var window: NSWindow!
    private var client: Process?
    private var stdout: Pipe?
    private var pending = Data()
    private var unlockCode: String?
    private var endpointReady = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        view.navigationDelegate = self
        copy.target = self
        copy.action = #selector(copyCode)
        restart.target = self
        restart.action = #selector(start)
        let bar = NSStackView(views: [status, copy, restart])
        bar.spacing = 12
        bar.edgeInsets = NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12)
        status.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let content = NSStackView(views: [bar, view])
        content.orientation = .vertical
        content.alignment = .width
        content.spacing = 0
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1136, height: 760),
            styleMask: [.titled, .closable, .resizable, .miniaturizable],
            backing: .buffered,
            defer: false
        )
        window.title = "CoreKarma"
        window.minSize = NSSize(width: 720, height: 520)
        window.contentView = content
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        start()
    }

    @objc private func start() {
        guard client == nil else { return }
        copy.isEnabled = false
        restart.isEnabled = false
        endpointReady = false
        unlockCode = nil
        pending.removeAll()
        status.stringValue = "Opening CoreKarma…"
        guard let executable = Bundle.main.url(forAuxiliaryExecutable: "compute-cli") else {
            failed("The CoreKarma package is missing its client executable.")
            return
        }
        let process = Process()
        let pipe = Pipe()
        process.executableURL = executable
        process.arguments = ["native-app"]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        var environment = ProcessInfo.processInfo.environment
        for key in environment.keys.filter({ $0.hasPrefix("POOL_") }) {
            environment.removeValue(forKey: key)
        }
        environment["POOL_NETWORK_SCOPE"] = "private-lan"
        environment["POOL_PUBLIC_PEERS"] = "deny"
        if let peers = Bundle.main.object(forInfoDictionaryKey: "CoreKarmaPrivatePeers") as? String {
            environment["POOL_ALLOWED_PRIVATE_PEERS"] = peers
        }
        process.environment = environment
        stdout = pipe
        client = process
        pipe.fileHandleForReading.readabilityHandler = { [weak self] file in
            let data = file.availableData
            guard !data.isEmpty else { return }
            DispatchQueue.main.async { [weak self] in self?.receive(data) }
        }
        process.terminationHandler = { [weak self] _ in
            DispatchQueue.main.async { [weak self] in
                self?.failed("The local client session ended. Reconnect to open a new session.")
            }
        }
        do {
            try process.run()
        } catch {
            failed("CoreKarma could not start. Reinstall the verified app and try again.")
        }
    }

    private func receive(_ data: Data) {
        guard client != nil, unlockCode == nil else { return }
        pending.append(data)
        guard pending.count <= 4096 else {
            client?.terminate()
            return
        }
        while let end = pending.firstIndex(of: 10) {
            let line = String(decoding: pending[..<end], as: UTF8.self)
            pending.removeSubrange(...end)
            if line == "CoreKarma setup: \(origin.absoluteString)" {
                endpointReady = true
            }
            let prefix = "Client unlock code: "
            if endpointReady, line.hasPrefix(prefix) {
                let code = String(line.dropFirst(prefix.count))
                guard code.utf8.count == 64,
                      code.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) })
                else { continue }
                unlockCode = code
                pending.removeAll()
                copy.isEnabled = true
                status.stringValue = "Local client ready"
                view.load(URLRequest(url: origin, cachePolicy: .reloadIgnoringLocalCacheData))
                return
            }
        }
    }

    @objc private func copyCode() {
        guard let unlockCode else { return }
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(unlockCode, forType: .string)
        let change = board.changeCount
        status.stringValue = "Code copied for 45 seconds"
        DispatchQueue.main.asyncAfter(deadline: .now() + 45) { [weak self] in
            if board.changeCount == change { board.clearContents() }
            if self?.unlockCode != nil { self?.status.stringValue = "Local client ready" }
        }
    }

    private func failed(_ message: String) {
        stdout?.fileHandleForReading.readabilityHandler = nil
        stdout = nil
        client = nil
        unlockCode = nil
        copy.isEnabled = false
        restart.isEnabled = true
        view.stopLoading()
        status.stringValue = message
    }

    private func local(_ source: URL?) -> Bool {
        guard let source else { return false }
        let url = source.scheme == "blob"
            ? URL(string: String(source.absoluteString.dropFirst("blob:".count)))
            : source
        return url?.scheme == origin.scheme && url?.host == origin.host
            && url?.port == origin.port && url?.user == nil && url?.password == nil
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard local(action.request.url), action.targetFrame != nil else {
            decisionHandler(.cancel)
            return
        }
        decisionHandler(action.shouldPerformDownload ? .download : .allow)
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        guard local(response.response.url) else { decisionHandler(.cancel); return }
        let disposition = (response.response as? HTTPURLResponse)?
            .value(forHTTPHeaderField: "Content-Disposition")?.lowercased()
        decisionHandler(disposition?.hasPrefix("attachment") == true || !response.canShowMIMEType
            ? .download
            : .allow)
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction,
                 didBecome download: WKDownload) {
        download.delegate = self
    }

    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse,
                 didBecome download: WKDownload) {
        download.delegate = self
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse,
                  suggestedFilename: String, completionHandler: @escaping (URL?) -> Void) {
        guard local(response.url) else { completionHandler(nil); return }
        let panel = NSSavePanel()
        let allowed = suggestedFilename.unicodeScalars.filter {
            CharacterSet.alphanumerics.contains($0) || " ._-".unicodeScalars.contains($0)
        }
        let name = String(String.UnicodeScalarView(allowed.prefix(128))).trimmingCharacters(in: .whitespacesAndNewlines)
        panel.nameFieldStringValue = name.isEmpty || name.hasPrefix(".") ? "CoreKarma result" : name
        panel.beginSheetModal(for: window) { reply in
            completionHandler(reply == .OK ? panel.url : nil)
        }
    }

    func downloadDidFinish(_ download: WKDownload) {
        status.stringValue = "Result saved"
    }

    func download(_ download: WKDownload, didFailWithError error: any Error, resumeData: Data?) {
        status.stringValue = "Could not save the result. Open the job to retry."
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    func applicationWillTerminate(_ notification: Notification) {
        stdout?.fileHandleForReading.readabilityHandler = nil
        if client?.isRunning == true { client?.terminate() }
    }
}

@main
enum Launcher {
    @MainActor
    static func main() {
        let app = NSApplication.shared
        let delegate = CoreKarma()
        app.delegate = delegate
        app.setActivationPolicy(.regular)
        withExtendedLifetime(delegate) { app.run() }
    }
}
