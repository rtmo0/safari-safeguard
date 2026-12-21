import WebKit

@MainActor
private final class DownloadProbe: NSObject, WKNavigationDelegate, WKDownloadDelegate {
    var requested = false
    var destination: URL?
    var finished = false
    var receivedDestination = false
    var transfer: WKDownload?
    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        transfer = download
        download.delegate = self
    }
    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse,
                  suggestedFilename: String, completionHandler: @escaping (URL?) -> Void) {
        receivedDestination = true
        completionHandler(destination)
    }
    func downloadDidFinish(_ download: WKDownload) { finished = true }
    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        print("FAIL: WebKit transfer", error.localizedDescription)
    }
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        if action.request.url?.lastPathComponent == "sample.mp4" {
            requested = action.shouldPerformDownload
            decisionHandler(requested && destination != nil ? .download : .cancel)
        } else {
            decisionHandler(.allow)
        }
    }
}

// Exercise the packaged UI in WebKit without changing the user's real filters.
@main
struct BrowserSettingsTests {
    @MainActor static func main() async throws {
        _ = NSApplication.shared
        let env = ProcessInfo.processInfo.environment
        let root = URL(fileURLWithPath: env["TEST_EXTENSION_RESOURCES"] ?? "SafeGuard Extension/Resources")
        func read(_ path: String) throws -> String {
            try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
        }
        let privacy = try read("privacy-core.js").replacingOccurrences(of: "export ", with: "")
        let js = try read("pages/settings/settings.js").split(separator: "\n", omittingEmptySubsequences: false).dropFirst().joined(separator: "\n")
        let source = """
        // The offscreen test view must exercise the visible tab's polling path.
        Object.defineProperty(document, 'hidden', {get: () => false});
        window.browser = {
          i18n: {getUILanguage: () => 'ru'},
          storage: {local: {get: async () => ({})}},
          runtime: {sendNativeMessage: async (_,r) => {
            window.requests.push(r);
            return {filters:[{id:'one',name:'Example <b>safe</b>',group:'Ads',enabled:true}],
              scripts:[{id:'two',name:'Script'}], sites:['example.com'], engines:[], customBangs:[],
              redirects:[], jobs:[{id:'video1',state:'failed',request:{url:'https://www.youtube.com/watch?v=test'}}],
              youtubeRetryIDs:['video1'],hasYouTubeFile:true,providers:[],version:'test'};
          }}
        };
        window.requests = [];
        """ + privacy + "\n;(() => {\n" + js + "\n})();"
        let html = try read("pages/settings/index.html")
            .replacingOccurrences(of: "<script type=\"module\" src=\"settings.js\"></script>", with: "")
            .replacingOccurrences(of: "<link rel=\"stylesheet\" href=\"settings.css\">", with: "<style>" + (try read("pages/settings/settings.css")) + "</style>")
        let config = WKWebViewConfiguration()
        config.userContentController.addUserScript(WKUserScript(source: source, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        let view = WKWebView(frame: CGRect(x: 0, y: 0, width: 1100, height: 800), configuration: config)
        view.loadHTMLString(html, baseURL: root)
        func wait(_ condition: String) async throws {
            for _ in 0..<80 {
                try await Task.sleep(for: .milliseconds(50))
                if try await view.evaluateJavaScript(condition) as? Bool == true { return }
            }
            print("FAIL",condition,try await view.evaluateJavaScript("document.body.innerText") ?? "")
            exit(1)
        }
        try await wait("document.body.innerText.includes('Example <b>safe</b>')")
        _ = try await view.evaluateJavaScript("document.querySelector('input[type=checkbox]').click()")
        try await wait("requests.some(r=>r.command==='filter' && r.value==='one' && !r.enabled)")
        for id in ["protection","scripts","websites","privacy","search","network","media","downloads","settings","filters"] {
            _ = try await view.evaluateJavaScript("document.querySelector('a[href=\"#\(id)\"]').click()")
            try await wait("""
                !!document.querySelector('a[href="#\(id)"][aria-current]') &&
                !!document.querySelector('#content[aria-busy=false] .row') &&
                !document.querySelector('#notice.error') && document.documentElement.scrollWidth <= innerWidth
                """)
            if id == "downloads" {
                _ = try await view.evaluateJavaScript("document.querySelector('input[aria-label=\"Автоповтор YouTube\"]').click()")
                try await wait("requests.some(r=>r.command==='autoYouTubeRetry' && r.enabled===true)")
                try await wait("!document.body.innerText.includes('Выбрать файл') && !document.body.innerText.includes('cookies.txt')")
                for (title, command) in [("Повторить","retry"),("Повторить с файлом","retrySavedYouTube"),("Забыть файл","forgetYouTubeFile")] {
                    try await wait("!!document.querySelector('#content[aria-busy=false]:not([inert])') && [...document.querySelectorAll('button')].some(b=>b.textContent==='\(title)')")
                    _ = try await view.evaluateJavaScript("[...document.querySelectorAll('button')].find(b=>b.textContent==='\(title)').click()")
                    try await wait("requests.some(r=>r.command==='\(command)' && r.value==='\(command == "forgetYouTubeFile" ? "" : "video1")')")
                }
            }
        }
        print("PASS: browser settings navigation, filter toggle and layout")
        let popup = try read("pages/popup/popup.js")
        let direct = popup.components(separatedBy: "function directMediaInPage(")[1]
            .components(separatedBy: "const VIDEO_PAGE_PATTERNS")[0]
        let directHTML = try read("pages/popup/popup.html").components(separatedBy: "id=\"media-direct\"")[1]
            .components(separatedBy: "<div class=\"row media-row\">")[0]
        let probe = DownloadProbe()
        let fixture = env["TEST_MEDIA_PORT"].flatMap(UInt16.init)
        let output = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: output) }
        if fixture != nil { probe.destination = output }
        let player = WKWebView(frame: view.frame)
        player.navigationDelegate = probe
        player.loadHTMLString("<video preload='none' src='/sample.mp4'></video><div id=\"media-direct\"" + directHTML,
                              baseURL: URL(string: fixture.map { "http://127.0.0.1:\($0)/watch" } ?? "https://media.invalid/watch")!)
        for _ in 0..<80 {
            try await Task.sleep(for: .milliseconds(50))
            if !player.isLoading { break }
        }
        _ = try await player.evaluateJavaScript("""
            void (async () => {
                const t = (_, args, fallback) => fallback;
                const browser = {scripting:{executeScript:async ({func,args})=>[{result:func(...args)}]}};
                function directMediaInPage(\(direct)
                if (!await setupDirectMedia({id:1,url:location.href})) return false;
                if (document.getElementById('media-direct').hidden) return false;
                await document.getElementById('media-direct-save').onclick();
                window.sent = document.getElementById('media-direct-status').textContent.includes('Request sent');
            })();
            """)
        for _ in 0..<40 where !probe.requested { try await Task.sleep(for: .milliseconds(50)) }
        let sent = try await player.evaluateJavaScript("window.sent")
        guard sent as? Bool == true, probe.requested else { print("FAIL: WebKit download action"); exit(1) }
        print("PASS: WebKit recognized a direct MP4 download without navigation")
        if fixture != nil {
            for _ in 0..<240 where !probe.finished { try await Task.sleep(for: .milliseconds(50)) }
            guard probe.finished, let original = env["TEST_MEDIA_ORIGINAL"],
                  FileManager.default.contentsEqual(atPath: original, andPath: output.path) else {
                print("FAIL: transfer", probe.transfer != nil, "destination", probe.receivedDestination,
                      "finished", probe.finished, "bytes", (try? Data(contentsOf: output).count) ?? -1)
                exit(1)
            }
            print("PASS: downloaded MP4 matches the original byte for byte")
        }
    }
}
