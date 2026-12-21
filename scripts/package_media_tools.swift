import Foundation

@main
enum PrepareMediaTools {
    static func main() async {
        let tools = MediaTools(stagingDirectory: URL(fileURLWithPath: CommandLine.arguments[1]))
        do {
            try await tools.install(force: true)
        } catch {
            FileHandle.standardError.write(Data("\(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }
}
