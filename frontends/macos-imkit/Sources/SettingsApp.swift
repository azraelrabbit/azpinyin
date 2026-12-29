import Cocoa
import WebKit

/// Native macOS Settings window hosting the exact same `ui.html` used on Windows via WKWebView
/// and talking to `azpinyin-settings --bridge` over stdio (zero TCP ports, zero extra deps).
final class SettingsAppDelegate: NSObject, NSApplicationDelegate, WKScriptMessageHandler, NSWindowDelegate {
    private var window: NSWindow!
    private var webView: WKWebView!
    private var bridgeProcess: Process?
    private var bridgeStdin: FileHandle?
    private let bridgeQueue = DispatchQueue(label: "dev.azpinyin.settings.bridge")

    func applicationDidFinishLaunching(_ notification: Notification) {
        setupMainMenu()
        startBridgeProcess()
        setupWindow()
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        stopBridgeProcess()
    }

    private func setupMainMenu() {
        let mainMenu = NSMenu()
        let appItem = NSMenuItem()
        mainMenu.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(NSMenuItem(title: "关闭窗口", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w"))
        appMenu.addItem(.separator())
        appMenu.addItem(NSMenuItem(title: "退出 azpinyin 设置中心", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        appItem.submenu = appMenu

        // Standard Edit menu enables Cmd+C / Cmd+V / Cmd+X / Cmd+A inside WKWebView inputs
        let editItem = NSMenuItem()
        mainMenu.addItem(editItem)
        let editMenu = NSMenu(title: "编辑")
        editMenu.addItem(NSMenuItem(title: "撤销", action: Selector(("undo:")), keyEquivalent: "z"))
        editMenu.addItem(NSMenuItem(title: "重做", action: Selector(("redo:")), keyEquivalent: "Z"))
        editMenu.addItem(.separator())
        editMenu.addItem(NSMenuItem(title: "剪切", action: #selector(NSText.cut(_:)), keyEquivalent: "x"))
        editMenu.addItem(NSMenuItem(title: "拷贝", action: #selector(NSText.copy(_:)), keyEquivalent: "c"))
        editMenu.addItem(NSMenuItem(title: "粘贴", action: #selector(NSText.paste(_:)), keyEquivalent: "v"))
        editMenu.addItem(NSMenuItem(title: "全选", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a"))
        editItem.submenu = editMenu

        NSApp.mainMenu = mainMenu
    }

    private func setupWindow() {
        let contentRect = NSRect(x: 0, y: 0, width: 980, height: 680)
        window = NSWindow(
            contentRect: contentRect,
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "azpinyin 设置中心"
        window.appearance = NSAppearance(named: .darkAqua)
        window.minSize = NSSize(width: 780, height: 540)
        window.center()
        window.delegate = self

        let config = WKWebViewConfiguration()
        config.userContentController.add(self, name: "azpinyin")
        webView = WKWebView(frame: contentRect, configuration: config)
        webView.autoresizingMask = [.width, .height]
        window.contentView = webView

        if let htmlUrl = Bundle.main.url(forResource: "ui", withExtension: "html"),
           let html = try? String(contentsOf: htmlUrl, encoding: .utf8) {
            webView.loadHTMLString(html, baseURL: htmlUrl.deletingLastPathComponent())
        } else {
            webView.loadHTMLString(
                "<html><body style='background:#181a20;color:#eef;font-family:-apple-system;padding:32px'><h2>未找到 ui.html 资源</h2><p>请重新运行 scripts/install-macos.sh。</p></body></html>",
                baseURL: nil
            )
        }

        window.makeKeyAndOrderFront(nil)
    }

    private func resolveBridgeBinary() -> URL? {
        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser
        let candidates: [URL] = [
            home.appendingPathComponent("Library/Application Support/azpinyin/bin/azpinyin-settings"),
            URL(fileURLWithPath: "/Library/Application Support/azpinyin/bin/azpinyin-settings"),
            Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/azpinyin-settings"),
        ]
        return candidates.first { fm.isExecutableFile(atPath: $0.path) }
    }

    private func startBridgeProcess() {
        guard let bin = resolveBridgeBinary() else { return }
        let proc = Process()
        proc.executableURL = bin
        let cfgPath = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/azpinyin/config.toml").path
        proc.arguments = ["--bridge", "--config", cfgPath]
        var env = ProcessInfo.processInfo.environment
        if let bundleVer = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
           !bundleVer.isEmpty {
            env["AZPINYIN_BUNDLE_VERSION"] = bundleVer
        }
        proc.environment = env

        let inPipe = Pipe()
        let outPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe

        do {
            try proc.run()
        } catch {
            return
        }

        bridgeProcess = proc
        bridgeStdin = inPipe.fileHandleForWriting

        let reader = outPipe.fileHandleForReading
        bridgeQueue.async { [weak self] in
            var buffer = Data()
            while true {
                let chunk = reader.availableData
                if chunk.isEmpty { break }
                buffer.append(chunk)
                while let nlRange = buffer.firstRange(of: Data([0x0A])) {
                    let lineData = buffer.subdata(in: 0..<nlRange.lowerBound)
                    buffer.removeSubrange(0..<nlRange.upperBound)
                    let rawLine = String(decoding: lineData, as: UTF8.self)
                    let reply = bridgeUnesc(rawLine)
                    DispatchQueue.main.async {
                        self?.deliverReplyToWebView(reply)
                    }
                }
            }
        }
    }

    private func stopBridgeProcess() {
        if let fh = bridgeStdin {
            try? fh.close()
            bridgeStdin = nil
        }
        if let p = bridgeProcess, p.isRunning {
            p.terminate()
        }
        bridgeProcess = nil
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? String, let fh = bridgeStdin else { return }
        let line = bridgeEsc(body) + "\n"
        if let data = line.data(using: .utf8) {
            try? fh.write(contentsOf: data)
        }
    }

    private func deliverReplyToWebView(_ reply: String) {
        guard let jsonData = try? JSONSerialization.data(withJSONObject: [reply]),
              let jsonArr = String(data: jsonData, encoding: .utf8) else { return }
        let js = "if (window.__azpinyinReceive) { window.__azpinyinReceive((\(jsonArr))[0]); }"
        webView.evaluateJavaScript(js, completionHandler: nil)
    }
}

private func bridgeEsc(_ s: String) -> String {
    s.replacingOccurrences(of: "\\", with: "\\\\")
        .replacingOccurrences(of: "\n", with: "\\n")
        .replacingOccurrences(of: "\r", with: "\\r")
}

private func bridgeUnesc(_ s: String) -> String {
    var out = ""
    var it = s.makeIterator()
    while let ch = it.next() {
        if ch == "\\", let nxt = it.next() {
            switch nxt {
            case "n": out.append("\n")
            case "r": out.append("\r")
            case "\\": out.append("\\")
            default:
                out.append("\\")
                out.append(nxt)
            }
        } else {
            out.append(ch)
        }
    }
    return out
}

@main
enum AzPinyinSettingsApp {
    private static let delegate = SettingsAppDelegate()

    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        app.delegate = delegate
        app.run()
    }
}
