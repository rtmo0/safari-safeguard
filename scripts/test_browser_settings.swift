import WebKit

// Exercise the packaged UI in WebKit without changing the user's real filters.
@main
struct BrowserSettingsTests {
    @MainActor static func main() async throws {
        _ = NSApplication.shared
        let root = URL(fileURLWithPath: "SafeGuard Extension/Resources")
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
                for (title, command) in [("Выбрать файл…","chooseYouTubeFile"),("Повторить с файлом","retrySavedYouTube"),("Забыть файл","forgetYouTubeFile")] {
                    try await wait("!!document.querySelector('#content[aria-busy=false]:not([inert])') && [...document.querySelectorAll('button')].some(b=>b.textContent==='\(title)')")
                    _ = try await view.evaluateJavaScript("[...document.querySelectorAll('button')].find(b=>b.textContent==='\(title)').click()")
                    try await wait("requests.some(r=>r.command==='\(command)' && r.value==='\(command == "forgetYouTubeFile" ? "" : "video1")')")
                }
            }
        }
        print("PASS: browser settings navigation, filter toggle and layout")
    }
}
