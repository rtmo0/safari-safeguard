import Foundation
import SafeGuardCore

// Pure parts of MediaService: yt-dlp arguments, the ffmpeg build picker,
// checksum parsing and file hashing. Nothing here touches the network.

@main
enum MediaServiceTests {
    static var failures = 0

    static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        if condition() { print("ok   \(message)") } else { failures += 1; print("FAIL \(message)") }
    }

    static func main() async throws {
        if let archive = ProcessInfo.processInfo.environment["MEDIA_TOOLS_ARCHIVE"] {
            let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: root) }
            let tools = MediaTools(stagingDirectory: root)
            try FileManager.default.createDirectory(at: tools.binDirectory, withIntermediateDirectories: true)
            try await tools.restoreBundledTools(from: URL(fileURLWithPath: archive))
            let status = await tools.refreshStatus()
            expect(status.ytDlpVersion != nil && status.ffmpegInstalled && status.denoInstalled,
                   "offline restore into empty directory and launch yt-dlp")
        }
        arguments()
        sessionChecks()
        ffmpegPicker()
        checksums()
        try hashing()
        if failures > 0 {
            FileHandle.standardError.write("\(failures) media-service checks failed\n".data(using: .utf8)!)
            exit(1)
        }
        print("media-service: all checks passed")
    }

    static func value(after flag: String, in args: [String]) -> String? {
        guard let i = args.firstIndex(of: flag), i + 1 < args.count else { return nil }
        return args[i + 1]
    }

    static func sessionChecks() {
        let header = "# Netscape HTTP Cookie File\n"
        let row = ".youtube.com\tTRUE\t/\tTRUE\t0\ttest\tplaceholder\n"
        expect(YouTubeSession.isValid(Data((header + row).utf8)), "YouTube-only test file accepted")
        expect(!YouTubeSession.isValid(Data((header + row + row.replacingOccurrences(of: ".youtube.com", with: ".example.com")).utf8)), "reject mixed domains")
        expect(!YouTubeSession.isValid(Data((header + row.replacingOccurrences(of: "\t0\t", with: "\t1\t")).utf8)), "reject expired file")
        expect(!YouTubeSession.isValid(Data(row.utf8)), "reject missing header")
        expect(!YouTubeSession.isValid(Data(repeating: 65, count: 524289)), "reject large file")
        var job = MediaJob(request: MediaDownloadRequest(url: "https://www.youtube.com/watch?v=test", kind: .audio))
        job.state = .failed
        job.error = "[youtube] Sign in to confirm you’re not a bot."
        expect(job.canRetryWithYouTubeSession, "verification allows one-time retry")
        job.request.url = "https://www.youtube.com.example.org/watch?v=test"
        expect(!job.canRetryWithYouTubeSession, "reject lookalike domains")
    }

    static func arguments() {
        let out = URL(fileURLWithPath: "/tmp/out"), bin = URL(fileURLWithPath: "/tmp/bin"), tmp = URL(fileURLWithPath: "/tmp/t")
        let hostile = "--exec=rm -rf ~"
        let audio = YtDlpArguments.make(
            for: MediaDownloadRequest(url: hostile, kind: .audio, audioFormat: .mp3),
            outputFolder: out, toolsFolder: bin, tempFolder: tmp)
        expect(audio.suffix(2) == ["--", hostile], "URL comes after -- so it is never read as an option")
        expect(audio.contains("--extract-audio"), "audio extracts sound")
        expect(audio.contains("--ignore-config"), "external yt-dlp settings cannot silently enable cookie access")
        expect(value(after: "--audio-format", in: audio) == "mp3", "audio format is passed through")
        expect(value(after: "--ffmpeg-location", in: audio) == "/tmp/bin", "ffmpeg comes from the tools folder")
        expect(audio.contains("temp:/tmp/t"), "temp folder is set")
        expect(!audio.contains("--merge-output-format"), "audio does not merge video")
        let m4a = YtDlpArguments.make(for: MediaDownloadRequest(url: "u", kind: .audio, audioFormat: .m4a),
            outputFolder: out, toolsFolder: bin, tempFolder: tmp)
        expect(value(after: "--audio-format", in: m4a) == "m4a", "M4A audio conversion")
        let fullHD = YtDlpArguments.make(for: MediaDownloadRequest(url: "u", kind: .video, videoQuality: .p1080),
            outputFolder: out, toolsFolder: bin, tempFolder: tmp)
        expect(fullHD.contains(where: { $0.hasPrefix("res:1080") }), "1080p video preference")

        let best = YtDlpArguments.make(for: MediaDownloadRequest(url: "u", kind: .video, videoQuality: .best),
                                       outputFolder: out, toolsFolder: bin, tempFolder: tmp)
        expect(value(after: "--format-sort", in: best) == "vcodec:h264,acodec:aac", "best quality has no height cap")
        expect(value(after: "--merge-output-format", in: best) == "mp4", "video merges into mp4")
        let hd = YtDlpArguments.make(for: MediaDownloadRequest(url: "u", kind: .video, videoQuality: .p720),
                                     outputFolder: out, toolsFolder: bin, tempFolder: tmp)
        expect(value(after: "--format-sort", in: hd) == "res:720,vcodec:h264,acodec:aac", "720p caps the height first")
        expect(!hd.contains("--extract-audio"), "video keeps the picture")
    }

    static func ffmpegPicker() {
        let page = """
        <a href="/download/macos/arm64/1700000000_7.0/ffmpeg.zip">old</a>
        <a href="/download/macos/arm64/1800000000_N-12345-gabc/ffmpeg.zip">snapshot</a>
        <a href="/download/macos/arm64/1750000000_7.1/ffmpeg.zip">new</a>
        <a href="/download/macos/arm64/1760000000_7.1/ffprobe.zip">probe</a>
        <a href="/download/macos/amd64/1900000000_8.0/ffmpeg.zip">intel</a>
        """
        expect(MediaTools.ffmpegReleasePath(in: page, tool: "ffmpeg") == "/download/macos/arm64/1750000000_7.1/ffmpeg.zip",
               "newest arm64 release wins; snapshots and Intel builds are skipped")
        expect(MediaTools.ffmpegReleasePath(in: page, tool: "ffprobe") == "/download/macos/arm64/1760000000_7.1/ffprobe.zip",
               "each tool is picked separately")
        expect(MediaTools.ffmpegReleasePath(in: "<html></html>", tool: "ffmpeg") == nil, "no build gives nil")
    }

    static func checksums() {
        let a = String(repeating: "a", count: 64), b = String(repeating: "B", count: 64)
        let sums = "\(a)  yt-dlp\n\(b) *yt-dlp_macos.zip\n"
        expect(MediaTools.checksum(in: sums, for: "yt-dlp_macos.zip") == b.lowercased(), "named file's sum, lowercased")
        expect(MediaTools.checksum(in: sums, for: "yt-dlp") == a, "exact name, not a prefix match")
        expect(MediaTools.checksum(in: sums, for: "missing.zip") == nil, "unknown file gives nil")
        expect(MediaTools.checksum(in: "\(a)\n", for: nil) == a, "single-sum file without a name")
        expect(MediaTools.checksum(in: "not a sum", for: nil) == nil, "text without a sum gives nil")
    }

    static func hashing() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: file) }
        try Data("abc".utf8).write(to: file)
        let small = try MediaTools.sha256(of: file)
        expect(small == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
               "SHA-256 of a small file")
        // Larger than one read chunk, to cover the streaming loop.
        try Data(repeating: 0, count: (1 << 20) + 1).write(to: file)
        let big = try MediaTools.sha256(of: file)
        try Data(repeating: 0, count: 1 << 20).write(to: file)
        let shorter = try MediaTools.sha256(of: file)
        expect(big.count == 64 && big != shorter, "multi-chunk hashing reads the whole file")
    }
}
