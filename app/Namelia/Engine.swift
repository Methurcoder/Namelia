import Foundation
import Darwin

/// Bridge to the embedded Rust engine (`Contents/MacOS/namelia-engine`).
/// The engine runs as a resident daemon; one-shot commands talk to it over its local socket.
final class Engine: @unchecked Sendable {
    static let shared = Engine()

    let binary: URL = Bundle.main.url(forAuxiliaryExecutable: "namelia-engine")
        ?? URL(fileURLWithPath: NSHomeDirectory() + "/.local/bin/namelia")

    private var daemon: Process?
    private var quitting = false
    private let socketLock = NSLock()
    private var cachedSocketPath: String?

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
            self.setSocketPath(nil)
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
        setSocketPath(nil)
        daemon?.terminate()
        daemon?.waitUntilExit()
    }

    private func getSocketPath() -> String? {
        socketLock.lock()
        defer { socketLock.unlock() }
        return cachedSocketPath
    }

    private func setSocketPath(_ path: String?) {
        socketLock.lock()
        cachedSocketPath = path
        socketLock.unlock()
    }

    // MARK: direct Unix socket IPC

    private func openUnixSocket(path sockPath: String) throws -> Int32 {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw EngineError("socket open failed")
        }
        var noSigPipe: Int32 = 1
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = sockPath.utf8CString
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        guard bytes.count <= maxLen else {
            Darwin.close(fd)
            throw EngineError("socket path too long")
        }
        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: CChar.self, capacity: maxLen) { dst in
                bytes.withUnsafeBufferPointer { src in
                    _ = memcpy(dst, src.baseAddress!, bytes.count)
                }
            }
        }
        let addrLen = socklen_t(MemoryLayout<sockaddr_un>.size)
        let connected = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                Darwin.connect(fd, sa, addrLen)
            }
        }
        guard connected == 0 else {
            Darwin.close(fd)
            setSocketPath(nil)
            throw EngineError("socket connect failed")
        }
        return fd
    }

    private func writeLine(fd: Int32, payload: [String: Any]) throws {
        var sendData = try JSONSerialization.data(withJSONObject: payload)
        sendData.append(0x0a)
        let wrote = sendData.withUnsafeBytes { raw -> Bool in
            guard let base = raw.baseAddress else { return false }
            var offset = 0
            while offset < sendData.count {
                let n = Darwin.write(fd, base.advanced(by: offset), sendData.count - offset)
                if n <= 0 { return false }
                offset += n
            }
            return true
        }
        guard wrote else {
            throw EngineError("socket write failed")
        }
    }

    private func ipc(_ payload: [String: Any]) async throws -> Data {
        guard let sockPath = getSocketPath(), !sockPath.isEmpty else {
            throw EngineError("socket unavailable")
        }
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let fd = try self.openUnixSocket(path: sockPath)
                    defer { Darwin.close(fd) }
                    try self.writeLine(fd: fd, payload: payload)

                    var resp = Data()
                    var buf = [UInt8](repeating: 0, count: 4096)
                    while true {
                        let n = Darwin.read(fd, &buf, buf.count)
                        if n > 0 {
                            resp.append(buf, count: n)
                            if buf[0..<n].contains(0x0a) { break }
                        } else {
                            break
                        }
                    }
                    guard let obj = try? JSONSerialization.jsonObject(with: resp) as? [String: Any],
                          let ok = obj["ok"] as? Bool else {
                        cont.resume(throwing: EngineError("invalid daemon response"))
                        return
                    }
                    if ok, let result = obj["result"], let resultData = try? JSONSerialization.data(withJSONObject: result) {
                        cont.resume(returning: resultData)
                    } else {
                        cont.resume(throwing: EngineError((obj["error"] as? String) ?? "daemon error"))
                    }
                } catch {
                    cont.resume(throwing: error)
                }
            }
        }
    }

    func status() async throws -> DaemonStatus {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        if let data = try? await ipc(["cmd": "status"]),
           let s = try? d.decode(DaemonStatus.self, from: data) {
            if let sock = s.socket, !sock.isEmpty { setSocketPath(sock) }
            return s
        }
        let s = try await json(DaemonStatus.self, ["ctl", "status"])
        if let sock = s.socket, !sock.isEmpty { setSocketPath(sock) }
        return s
    }

    func setPaused(_ paused: Bool) async {
        let cmd = paused ? "pause" : "resume"
        if (try? await ipc(["cmd": cmd])) == nil {
            _ = try? await run(["ctl", cmd])
        }
    }

    func searchStream(
        query: String,
        limit: Int = 30,
        folder: URL? = nil,
        media: String? = nil,
        includeFolders: Bool = false,
        cancel: SearchCancellation,
        onUpdate: @escaping @Sendable (SearchProgress) -> Void
    ) async throws -> [Hit] {
        var scope: [String: Any] = [:]
        if let folder { scope["folder"] = folder.path }
        if let media { scope["media"] = media }
        if includeFolders { scope["include_folders"] = true }

        if getSocketPath() == nil {
            _ = try? await status()
        }
        if cancel.isCancelled {
            throw CancellationError()
        }

        if let sockPath = getSocketPath(), !sockPath.isEmpty {
            let payload: [String: Any] = ["cmd": "search_stream", "query": query, "limit": limit, "scope": scope]
            do {
                return try await withCheckedThrowingContinuation { cont in
                    DispatchQueue.global(qos: .userInitiated).async {
                        do {
                            let fd = try self.openUnixSocket(path: sockPath)
                            defer {
                                cancel.detach(fd: fd)
                                Darwin.close(fd)
                            }
                            guard cancel.attach(fd: fd) else {
                                cont.resume(throwing: CancellationError())
                                return
                            }
                            try self.writeLine(fd: fd, payload: payload)

                            struct StreamLine: Decodable {
                                let ok: Bool
                                let partial: Bool?
                                let hits: [Hit]?
                                let stage: String?
                                let done: Int?
                                let total: Int?
                                let error: String?
                            }
                            let decoder = JSONDecoder()
                            decoder.keyDecodingStrategy = .convertFromSnakeCase

                            var buffer = Data()
                            var chunk = [UInt8](repeating: 0, count: 4096)
                            while true {
                                let n = Darwin.read(fd, &chunk, chunk.count)
                                if n > 0 {
                                    buffer.append(chunk, count: n)
                                    while let nl = buffer.firstIndex(of: 0x0a) {
                                        let lineData = buffer.subdata(in: buffer.startIndex..<nl)
                                        buffer.removeSubrange(buffer.startIndex...nl)
                                        guard !lineData.isEmpty else { continue }
                                        let msg = try decoder.decode(StreamLine.self, from: lineData)
                                        if !msg.ok {
                                            throw EngineError(msg.error ?? "daemon error")
                                        }
                                        if msg.partial == true {
                                            onUpdate(SearchProgress(
                                                hits: msg.hits ?? [],
                                                stage: msg.stage ?? "",
                                                done: msg.done ?? 0,
                                                total: msg.total ?? 0
                                            ))
                                        } else {
                                            cont.resume(returning: msg.hits ?? [])
                                            return
                                        }
                                    }
                                } else if cancel.isCancelled {
                                    cont.resume(throwing: CancellationError())
                                    return
                                } else {
                                    cont.resume(throwing: EngineError("invalid daemon response"))
                                    return
                                }
                            }
                        } catch {
                            cont.resume(throwing: error)
                        }
                    }
                }
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                if cancel.isCancelled {
                    throw CancellationError()
                }
            }
        }
        return try await search(query: query, limit: limit, folder: folder, media: media, includeFolders: includeFolders)
    }

    func search(query: String, limit: Int = 30, folder: URL? = nil, media: String? = nil, includeFolders: Bool = false) async throws -> [Hit] {
        var scope: [String: Any] = [:]
        if let folder { scope["folder"] = folder.path }
        if let media { scope["media"] = media }
        if includeFolders { scope["include_folders"] = true }
        if let data = try? await ipc(["cmd": "search", "query": query, "limit": limit, "scope": scope]) {
            struct SearchEnvelope: Decodable { let hits: [Hit] }
            let d = JSONDecoder()
            d.keyDecodingStrategy = .convertFromSnakeCase
            if let env = try? d.decode(SearchEnvelope.self, from: data) {
                return env.hits
            }
        }
        var args = ["search", "--json", "-n", String(limit)]
        if let folder { args += ["--folder", folder.path] }
        if let media { args += ["--media", media] }
        if includeFolders { args += ["--include-folders"] }
        args += ["--", query]
        return try await json([Hit].self, args)
    }

    func recordOpened(query: String, path: String, shown: [String]) async {
        if (try? await ipc(["cmd": "opened", "query": query, "path": path, "shown": shown])) != nil {
            return
        }
        var args = ["opened", "--query", query, "--path", path]
        for h in shown { args += ["--shown", h] }
        _ = try? await run(args)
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
    var errorDescription: String? { message.isEmpty ? String(localized: "エンジンでエラーが発生しました") : message }
}

// MARK: - engine JSON types

struct SearchProgress: Sendable {
    let hits: [Hit]
    let stage: String
    let done: Int
    let total: Int
}

final class SearchCancellation: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var activeFD: Int32 = -1

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    func attach(fd: Int32) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { return false }
        activeFD = fd
        return true
    }

    func detach(fd: Int32) {
        lock.lock()
        if activeFD == fd { activeFD = -1 }
        lock.unlock()
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let fd = activeFD
        lock.unlock()
        if fd >= 0 {
            Darwin.shutdown(fd, SHUT_RDWR)
        }
    }
}

struct Hit: Codable, Identifiable, Hashable {
    let path: String
    let score: Double
    let kind: String
    let date: String?
    let weak: Bool?
    var id: String { path }
    var url: URL { URL(fileURLWithPath: path) }
    var isWeak: Bool { weak ?? false }
    var isFolder: Bool { kind == "folder" }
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
    let searchModelLoaded: Bool?
    let searchModelLoading: Bool?
    let showSearchFolders: Bool?
    let watching: [String]?
    let socket: String?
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
    var searchSemantic: Bool?
    var showSearchFolders: Bool?
    var searchEmbeddingGguf: String?
    var notify: Bool
    var collectFeedback: Bool
    var model: ModelSettings
}
