import Foundation

/// Bridge to the embedded Rust engine (`Contents/MacOS/namelia-engine`).
/// The engine runs as a resident daemon; one-shot commands talk to it over its local socket.
final class Engine {
    static let shared = Engine()

    let binary: URL = Bundle.main.url(forAuxiliaryExecutable: "namelia-engine")
        ?? URL(fileURLWithPath: NSHomeDirectory() + "/.local/bin/namelia")

    private var daemon: Process?
    private var quitting = false

    /// GUI apps get a minimal PATH; the engine needs llama-server / ffmpeg from Homebrew.
    var environment: [String: String] {
        var e = ProcessInfo.processInfo.environment
        e["PATH"] = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        return e
    }

    var logURL: URL {
        let support = environment["NAMELIA_HOME"].map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
                .appendingPathComponent("Namelia", isDirectory: true)
        let dir = support.appendingPathComponent("logs", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("daemon.log")
    }

    // MARK: daemon

    func startDaemon() {
        guard !quitting, daemon?.isRunning != true else { return }
        let p = Process()
        p.executableURL = binary
        p.arguments = ["daemon"]
        var env = environment
        env["NAMELIA_PARENT_PID"] = String(ProcessInfo.processInfo.processIdentifier)
        p.environment = env
        if !FileManager.default.fileExists(atPath: logURL.path) {
            FileManager.default.createFile(atPath: logURL.path, contents: nil)
        }
        if let h = try? FileHandle(forWritingTo: logURL) {
            h.seekToEndOfFile()
            p.standardOutput = h
            p.standardError = h
        }
        p.terminationHandler = { [weak self] _ in
            guard let self, !self.quitting else { return }
            // Restart after a pause (e.g. crash, or a CLI daemon that has since exited).
            DispatchQueue.main.asyncAfter(deadline: .now() + 10) { self.startDaemon() }
        }
        do {
            try p.run()
            daemon = p
        } catch {
            NSLog("Namelia: cannot start engine: \(error)")
        }
    }

    func stopDaemon() {
        quitting = true
        daemon?.terminate()
        daemon?.waitUntilExit()
    }

    // MARK: one-shot commands

    @discardableResult
    func run(_ args: [String], input: Data? = nil) async throws -> Data {
        let binary = self.binary
        let env = environment
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                let p = Process()
                p.executableURL = binary
                p.arguments = args
                p.environment = env
                let out = Pipe(), err = Pipe()
                p.standardOutput = out
                p.standardError = err
                let inPipe = input.map { _ in Pipe() }
                if let inPipe { p.standardInput = inPipe }
                do { try p.run() } catch {
                    cont.resume(throwing: error)
                    return
                }
                if let inPipe, let input {
                    inPipe.fileHandleForWriting.write(input)
                    try? inPipe.fileHandleForWriting.close()
                }
                var errData = Data()
                let group = DispatchGroup()
                group.enter()
                DispatchQueue.global().async {
                    errData = err.fileHandleForReading.readDataToEndOfFile()
                    group.leave()
                }
                let data = out.fileHandleForReading.readDataToEndOfFile()
                group.wait()
                p.waitUntilExit()
                if p.terminationStatus == 0 {
                    cont.resume(returning: data)
                } else {
                    cont.resume(throwing: EngineError(String(decoding: errData, as: UTF8.self)))
                }
            }
        }
    }

    func json<T: Decodable>(_ type: T.Type, _ args: [String]) async throws -> T {
        let data = try await run(args)
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return try d.decode(T.self, from: data)
    }
}

struct EngineError: LocalizedError {
    let message: String
    init(_ raw: String) {
        message = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "error: ", with: "")
    }
    var errorDescription: String? { message.isEmpty ? "エンジンでエラーが発生しました" : message }
}

// MARK: - engine JSON types

struct Hit: Codable, Identifiable, Hashable {
    let path: String
    let score: Double
    let kind: String
    let date: String?
    var id: String { path }
    var url: URL { URL(fileURLWithPath: path) }
}

struct NameProposal: Codable {
    let path: String
    let name: String?
    let options: [String]?
    let error: String?
}

struct DaemonStatus: Codable {
    let status: String
    let paused: Bool
    let mode: String
    let modelLoaded: Bool
}

struct ModelSpec: Codable, Equatable {
    var hf: String
    var gguf: String?
    var mmproj: String?
    var mmprojUrl: String?
}

struct ModelSettings: Codable, Equatable {
    var llamaServer: String
    var standard: ModelSpec
    var advanced: ModelSpec
    var titleStandard: ModelSpec?
    var titleAdvanced: ModelSpec?
    var port: Int
    var idleUnloadSecs: Int
    var ctxPerSlot: Int
    var parallel: Int
    var gpuLayers: Int
    var threads: Int?
    var startupTimeoutSecs: Int
    var maxImages: Int
}

struct NameliaSettings: Codable, Equatable {
    var watchDirs: [String]
    var recursive: Bool
    var autoRename: Bool
    var renameOnlyGenericNames: Bool
    var mode: String
    var namingMode: String?
    var nameLanguage: String
    var nameMaxChars: Int
    var datePrefix: Bool
    var nameTemplate: String?
    var wordSeparator: String?
    var videoFrames: Int
    var convertOnExtensionChange: Bool
    var backupKeepDays: Int
    var storeOcrText: Bool
    var searchRerankTop: Int
    var searchUseImages: Bool
    var notify: Bool
    var collectFeedback: Bool
    var model: ModelSettings
}
