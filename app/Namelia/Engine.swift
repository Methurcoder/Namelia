import Foundation
import Darwin
import os

/// Bridge to the embedded Rust engine (`Contents/MacOS/namelia-engine`).
/// The engine runs as a resident daemon; one-shot commands talk to it over its local socket.
final class Engine: @unchecked Sendable {
    static let shared = Engine()

    let binary: URL = Bundle.main.url(forAuxiliaryExecutable: "namelia-engine")
        ?? URL(fileURLWithPath: NSHomeDirectory() + "/.local/bin/namelia")

    @MainActor private var daemon: Process?
    @MainActor private var quitting = false
    @MainActor private var starting = false
    @MainActor private var restart: Task<Void, Never>?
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

    @MainActor
    func startDaemon() {
        guard !quitting, !starting, daemon?.isRunning != true else { return }
        starting = true
        Task { @MainActor in
            defer { starting = false }
            // A CLI daemon can already own this profile. Check it without spawning another engine.
            if (try? await status()) != nil {
                scheduleDaemonCheck()
            } else if !quitting {
                launchDaemon()
            }
        }
    }

    @MainActor
    private func scheduleDaemonCheck() {
        guard !quitting else { return }
        restart?.cancel()
        restart = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(10)) }
            catch { return }
            self?.startDaemon()
        }
    }

    @MainActor
    private func launchDaemon() {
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
        p.terminationHandler = { [weak self] exited in
            Task { @MainActor in
                guard let self, self.daemon === exited else { return }
                self.daemon = nil
                self.setSocketPath(nil)
                self.scheduleDaemonCheck()
            }
        }
        do {
            try p.run()
            daemon = p
        } catch {
            NSLog("Namelia: cannot start engine: \(error)")
            scheduleDaemonCheck()
        }
    }

    @MainActor
    func stopDaemon() async {
        quitting = true
        restart?.cancel()
        defer { setSocketPath(nil) }
        guard let daemon, daemon.isRunning else { return }
        // The daemon validates its PID. A CLI daemon sharing this profile stays running.
        _ = try? await ipc(["cmd": "shutdown", "pid": daemon.processIdentifier], timeout: 2)
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while daemon.isRunning && ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(50))
        }
        // If IPC was unavailable, the engine will notice the app's exit and stop itself.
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

    private enum IPCUnavailable: Error { case connection }

    private func openUnixSocket(path sockPath: String, readTimeout: Int = 20) throws -> Int32 {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw IPCUnavailable.connection
        }
        var noSigPipe: Int32 = 1
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        var sendTimeout = timeval(tv_sec: 5, tv_usec: 0)
        var receiveTimeout = timeval(tv_sec: readTimeout, tv_usec: 0)
        let timeoutLength = socklen_t(MemoryLayout<timeval>.size)
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &sendTimeout, timeoutLength)
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &receiveTimeout, timeoutLength)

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
            throw IPCUnavailable.connection
        }
        return fd
    }

    private func requestLine(_ payload: [String: Any]) throws -> Data {
        var data = try JSONSerialization.data(withJSONObject: payload)
        data.append(0x0a)
        return data
    }

    private func writeLine(fd: Int32, data sendData: Data) throws {
        let wrote = sendData.withUnsafeBytes { raw -> Bool in
            guard let base = raw.baseAddress else { return false }
            var offset = 0
            while offset < sendData.count {
                let n = Darwin.write(fd, base.advanced(by: offset), sendData.count - offset)
                if n < 0 && errno == EINTR { continue }
                if n <= 0 { return false }
                offset += n
            }
            return true
        }
        guard wrote else {
            throw EngineError("socket write failed")
        }
    }

    private func ipc(_ payload: [String: Any], timeout: Int = 20) async throws -> Data {
        guard let sockPath = getSocketPath(), !sockPath.isEmpty else {
            throw EngineError("socket unavailable")
        }
        let line = try requestLine(payload)
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let fd = try self.openUnixSocket(path: sockPath, readTimeout: timeout)
                    defer { Darwin.close(fd) }
                    try self.writeLine(fd: fd, data: line)

                    var resp = Data()
                    var buf = [UInt8](repeating: 0, count: 4096)
                    while true {
                        let n = Darwin.read(fd, &buf, buf.count)
                        if n > 0 {
                            resp.append(buf, count: n)
                            if buf[0..<n].contains(0x0a) { break }
                        } else if n < 0 && errno == EINTR {
                            continue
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
        includeFiles: Bool = false,
        includeOtherExtensions: Bool = false,
        cancel: SearchCancellation,
        onUpdate: @escaping @Sendable (SearchProgress) -> Void
    ) async throws -> SearchPage {
        var scope: [String: Any] = [:]
        if let folder { scope["folder"] = folder.path }
        if let media { scope["media"] = media }
        if includeFolders { scope["include_folders"] = true }
        if includeFiles { scope["include_files"] = true }
        if includeOtherExtensions { scope["include_other_extensions"] = true }

        if let sockPath = try await searchSocket(cancel: cancel) {
            do {
                return try await receiveSearchStream(
                    ["cmd": "search_stream", "query": query, "limit": limit, "scope": scope, "continue_images": true],
                    socket: sockPath, cancel: cancel, onUpdate: onUpdate
                )
            } catch is IPCUnavailable {
                // No request reached the daemon, so the CLI may handle this search.
            }
        }
        let hits = try await searchCommand(
            query: query, limit: limit, folder: folder, media: media,
            includeFolders: includeFolders, includeFiles: includeFiles,
            includeOtherExtensions: includeOtherExtensions, cancel: cancel
        )
        return SearchPage(hits: hits, visualCursor: nil)
    }

    func searchMoreImages(
        cursor: SearchVisualCursor,
        cancel: SearchCancellation,
        onUpdate: @escaping @Sendable (SearchProgress) -> Void
    ) async throws -> SearchPage {
        guard let sockPath = try await searchSocket(cancel: cancel) else {
            throw EngineError(String(localized: "検索エンジンに接続できませんでした。"))
        }
        let payload = ["id": cursor.id, "offset": cursor.offset, "remaining": cursor.remaining] as [String: Any]
        return try await receiveSearchStream(["cmd": "search_more_images", "cursor": payload],
                                             socket: sockPath, cancel: cancel, onUpdate: onUpdate)
    }

    private func searchSocket(cancel: SearchCancellation) async throws -> String? {
        guard !cancel.isCancelled else { throw CancellationError() }
        if let path = getSocketPath(), !path.isEmpty { return path }

        // A URL can open the search window before the app-owned daemon binds its socket.
        // CLI fallback would return results without an image continuation in that case.
        await startDaemon()
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        repeat {
            guard !cancel.isCancelled else { throw CancellationError() }
            _ = try? await status()
            if let path = getSocketPath(), !path.isEmpty { return path }
            try await Task.sleep(for: .milliseconds(100))
        } while ContinuousClock.now < deadline
        return nil
    }

    private func receiveSearchStream(
        _ payload: [String: Any],
        socket sockPath: String,
        cancel: SearchCancellation,
        onUpdate: @escaping @Sendable (SearchProgress) -> Void
    ) async throws -> SearchPage {
        let line = try requestLine(payload)
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    // A cold model download can take up to 15 minutes.
                    let fd = try self.openUnixSocket(path: sockPath, readTimeout: 960)
                    defer {
                        cancel.detach(fd: fd)
                        Darwin.close(fd)
                    }
                    guard cancel.attach(fd: fd) else {
                        cont.resume(throwing: CancellationError())
                        return
                    }
                    try self.writeLine(fd: fd, data: line)

                    struct StreamLine: Decodable {
                        let ok: Bool
                        let partial: Bool?
                        let hits: [Hit]?
                        let visualCursor: SearchVisualCursor?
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
                                    cont.resume(returning: SearchPage(hits: msg.hits ?? [], visualCursor: msg.visualCursor))
                                    return
                                }
                            }
                        } else if cancel.isCancelled {
                            cont.resume(throwing: CancellationError())
                            return
                        } else if n < 0 && errno == EINTR {
                            continue
                        } else {
                            cont.resume(throwing: EngineError("search connection ended before a result arrived"))
                            return
                        }
                    }
                } catch {
                    cont.resume(throwing: error)
                }
            }
        }
    }

    func search(
        query: String,
        limit: Int = 30,
        folder: URL? = nil,
        media: String? = nil,
        includeFolders: Bool = false,
        includeFiles: Bool = false,
        includeOtherExtensions: Bool = false
    ) async throws -> [Hit] {
        var scope: [String: Any] = [:]
        if let folder { scope["folder"] = folder.path }
        if let media { scope["media"] = media }
        if includeFolders { scope["include_folders"] = true }
        if includeFiles { scope["include_files"] = true }
        if includeOtherExtensions { scope["include_other_extensions"] = true }
        if let data = try? await ipc(["cmd": "search", "query": query, "limit": limit, "scope": scope]) {
            struct SearchEnvelope: Decodable { let hits: [Hit] }
            let d = JSONDecoder()
            d.keyDecodingStrategy = .convertFromSnakeCase
            if let env = try? d.decode(SearchEnvelope.self, from: data) {
                return env.hits
            }
        }
        return try await searchCommand(
            query: query, limit: limit, folder: folder, media: media,
            includeFolders: includeFolders, includeFiles: includeFiles, includeOtherExtensions: includeOtherExtensions
        )
    }

    private func searchCommand(
        query: String, limit: Int, folder: URL?, media: String?, includeFolders: Bool,
        includeFiles: Bool, includeOtherExtensions: Bool, cancel: SearchCancellation? = nil
    ) async throws -> [Hit] {
        var args = ["search", "--json", "-n", String(limit)]
        if let folder { args += ["--folder", folder.path] }
        if let media { args += ["--media", media] }
        if includeFolders { args += ["--include-folders"] }
        if includeFiles { args += ["--include-files"] }
        if includeOtherExtensions { args += ["--include-other-extensions"] }
        args += ["--", query]
        let data = try await run(args, cancel: cancel)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode([Hit].self, from: data)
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
    func run(_ args: [String], input: Data? = nil, cancel: SearchCancellation? = nil) async throws -> Data {
        if cancel?.isCancelled == true { throw CancellationError() }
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
                if cancel?.attach(process: p) == false, p.isRunning { p.terminate() }
                defer { cancel?.detach(process: p) }

                let stderr = OSAllocatedUnfairLock(initialState: Data())
                let inputFailure = OSAllocatedUnfairLock(initialState: String?.none)
                let group = DispatchGroup()
                if let inPipe, let input {
                    DispatchQueue.global().async(group: group) {
                        let writer = inPipe.fileHandleForWriting
                        defer { try? writer.close() }
                        do {
                            let fd = writer.fileDescriptor
                            guard Darwin.fcntl(fd, F_SETNOSIGPIPE, 1) != -1 else {
                                throw EngineError("could not configure engine input pipe")
                            }
                            try writer.write(contentsOf: input)
                        } catch {
                            inputFailure.withLock { $0 = error.localizedDescription }
                        }
                    }
                }
                DispatchQueue.global().async(group: group) {
                    let data = err.fileHandleForReading.readDataToEndOfFile()
                    stderr.withLock { $0 = data }
                }
                let data = out.fileHandleForReading.readDataToEndOfFile()
                group.wait()
                p.waitUntilExit()
                if cancel?.isCancelled == true {
                    cont.resume(throwing: CancellationError())
                } else if p.terminationStatus != 0 {
                    cont.resume(throwing: EngineError(String(decoding: stderr.withLock { $0 }, as: UTF8.self)))
                } else if let error = inputFailure.withLock({ $0 }) {
                    cont.resume(throwing: EngineError(error))
                } else {
                    cont.resume(returning: data)
                }
            }
        }
    }

    func json<T: Decodable>(_ type: T.Type, _ args: [String], cancel: SearchCancellation? = nil) async throws -> T {
        let data = try await run(args, cancel: cancel)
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
    private var activeProcess: Process?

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

    func attach(process: Process) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { return false }
        activeProcess = process
        return true
    }

    func detach(process: Process) {
        lock.lock()
        if activeProcess === process { activeProcess = nil }
        lock.unlock()
    }

    func cancel() {
        lock.lock()
        defer { lock.unlock() }
        cancelled = true
        if activeFD >= 0 {
            // Detach must finish before the reader can close and release this descriptor.
            Darwin.shutdown(activeFD, SHUT_RDWR)
        }
        if let process = activeProcess, process.isRunning { process.terminate() }
    }
}

struct SearchVisualCursor: Decodable, Sendable {
    let id: String
    let offset: Int
    let remaining: Int
}

struct SearchPage: Sendable {
    let hits: [Hit]
    let visualCursor: SearchVisualCursor?
}

struct Hit: Codable, Identifiable, Hashable, Sendable {
    let path: String
    let score: Double
    let kind: String
    let date: String?
    let weak: Bool?
    let snippet: String?
    var id: String { path }
    var url: URL { URL(fileURLWithPath: path) }
    var isWeak: Bool { weak ?? false }
    var isFolder: Bool { kind == "folder" }
    var isExtra: Bool { kind == "other" }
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
    let searchOtherExtensions: Bool?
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
    var searchModelChoicePending: Bool?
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
    var searchOtherExtensions: Bool?
    var searchEmbeddingGguf: String?
    var notify: Bool
    var collectFeedback: Bool
    var model: ModelSettings
}
