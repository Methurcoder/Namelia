import AppKit
import SwiftUI
import QuickLookThumbnailing
import UniformTypeIdentifiers

/// AppKit-managed windows shared by the menu bar, Dock, App Intents, and Finder services.
@MainActor
final class Windows: NSObject, NSWindowDelegate {
    static let shared = Windows()
    private var guideWindow: NSWindow?
    private var renamePicker: NSOpenPanel?
    private var searchWindow: NSWindow?
    private var renameWindows: [NSWindow] = []
    private var renameTasks: [ObjectIdentifier: Task<Void, Never>] = [:]
    let settingsStore = SettingsStore()
    private let updateStore = UpdateStore()
    let searchModel = SearchModel()

    func showGuide() {
        if guideWindow == nil {
            let content = NSHostingView(rootView: GuideView(
                state: .shared,
                settingsStore: settingsStore,
                chooseFiles: { [weak self] in self?.chooseFilesToRename(fromGuide: true) },
                tidy: { [weak self] in self?.tidyFolder() },
                search: { [weak self] in self?.showSearch() },
                history: { [weak self] in self?.showHistory() },
                settings: { [weak self] in self?.showSettings() },
                dropURLs: { [weak self] urls in self?.handleDrop(urls) }
            ))
            let w = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 600, height: 590),
                styleMask: [.titled, .closable, .resizable, .miniaturizable],
                backing: .buffered, defer: false
            )
            w.title = "Namelia"
            w.minSize = NSSize(width: 520, height: 480)
            w.isReleasedWhenClosed = false
            w.contentView = content
            w.center()
            guideWindow = w
        }
        NSApp.activate(ignoringOtherApps: true)
        guideWindow?.makeKeyAndOrderFront(nil)
    }

    func handleDrop(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        if urls.count == 1, let first = urls.first {
            var isDir: ObjCBool = false
            if FileManager.default.fileExists(atPath: first.path, isDirectory: &isDir), isDir.boolValue {
                tidyFolder(first)
                return
            }
        }
        let files = urls.filter { u in
            var isDir: ObjCBool = false
            return FileManager.default.fileExists(atPath: u.path, isDirectory: &isDir) && !isDir.boolValue
        }
        if !files.isEmpty {
            showRename(files)
        }
    }

    func chooseFilesToRename(fromGuide: Bool = false) {
        guard renamePicker == nil else { return }
        let panel = NSOpenPanel()
        panel.title = String(localized: "名前を付け直すファイルを選択")
        panel.prompt = String(localized: "候補を見る")
        panel.allowedContentTypes = [.image, .movie, .audio, .pdf] + ["docx", "pptx", "xlsx"].compactMap { UTType(filenameExtension: $0) }
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        renamePicker = panel

        let completion: (NSApplication.ModalResponse) -> Void = { [weak self, weak panel] response in
            self?.renamePicker = nil
            if response == .OK, let panel {
                self?.showRename(panel.urls)
            }
        }
        NSApp.activate(ignoringOtherApps: true)
        if fromGuide, let guideWindow, guideWindow.isVisible {
            panel.beginSheetModal(for: guideWindow, completionHandler: completion)
        } else {
            panel.begin(completionHandler: completion)
        }
    }

    func showSearch(query: String? = nil) {
        if searchWindow == nil {
            let w = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 780, height: 520),
                styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
                backing: .buffered, defer: false)
            w.title = String(localized: "Namelia 検索")
            w.minSize = NSSize(width: 640, height: 420)
            w.titlebarAppearsTransparent = true
            w.isReleasedWhenClosed = false
            w.contentView = NSHostingView(rootView: SearchView(model: searchModel))
            w.center()
            searchWindow = w
        }
        if let query, !query.isEmpty {
            searchModel.query = query
            Task { await searchModel.search() }
        }
        NSApp.activate(ignoringOtherApps: true)
        searchWindow?.makeKeyAndOrderFront(nil)
    }

    private var settingsWindow: NSWindow?

    func showSettings() {
        if settingsWindow == nil {
            let w = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 770, height: 560),
                styleMask: [.titled, .closable, .miniaturizable, .resizable],
                backing: .buffered, defer: false)
            w.title = String(localized: "Namelia 設定")
            w.isReleasedWhenClosed = false
            w.delegate = self
            w.contentView = NSHostingView(rootView: SettingsView(store: settingsStore, update: updateStore))
            w.contentMinSize = NSSize(width: 690, height: 440)
            w.center()
            settingsWindow = w
        }
        NSApp.activate(ignoringOtherApps: true)
        settingsWindow?.makeKeyAndOrderFront(nil)
    }

    private var historyWindow: NSWindow?
    private let historyModel = HistoryModel()

    func showHistory() {
        if historyWindow == nil {
            let w = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 680, height: 500),
                styleMask: [.titled, .closable, .resizable, .miniaturizable],
                backing: .buffered, defer: false)
            w.title = String(localized: "変更の履歴")
            w.minSize = NSSize(width: 560, height: 380)
            w.isReleasedWhenClosed = false
            w.contentView = NSHostingView(rootView: HistoryView(model: historyModel))
            w.center()
            historyWindow = w
        } else {
            Task { await historyModel.load() }
        }
        NSApp.activate(ignoringOtherApps: true)
        historyWindow?.makeKeyAndOrderFront(nil)
    }

    /// Bulk dry run: list the machine-named files of a folder, preview names, apply checked ones.
    func tidyFolder(_ folder: URL? = nil) {
        guard let folder else {
            let panel = NSOpenPanel()
            panel.title = String(localized: "整理するフォルダを選択")
            panel.message = String(localized: "「IMG_1234」「スクリーンショット…」のような機械的な名前のファイルを探して、名前の候補を一覧にします。まだ何も変更しません。")
            panel.prompt = String(localized: "候補を見る")
            panel.canChooseDirectories = true
            panel.canChooseFiles = false
            panel.directoryURL = FileManager.default.urls(for: .desktopDirectory, in: .userDomainMask).first
            NSApp.activate(ignoringOtherApps: true)
            panel.begin { [weak self] r in
                if r == .OK, let u = panel.url { self?.tidyFolder(u) }
            }
            return
        }
        Task {
            do {
                let paths = try await Engine.shared.json([String].self, ["scan", "--json", folder.path])
                if paths.isEmpty {
                    let a = NSAlert()
                    a.messageText = String(localized: "名前を付け直すファイルは見つかりませんでした")
                    a.informativeText = String(localized: "「\(folder.lastPathComponent)」には「IMG_1234」「スクリーンショット…」のような機械的な名前の画像・動画・書類・音声がありません。")
                    a.runModal()
                    return
                }
                let limit = 200
                showRename(paths.prefix(limit).map { URL(fileURLWithPath: $0) }, selectable: true,
                           title: String(localized: "「\(folder.lastPathComponent)」を整理 — \(min(paths.count, limit))件"))
            } catch {
                let a = NSAlert(error: error)
                a.runModal()
            }
        }
    }

    func showRename(_ urls: [URL], selectable: Bool = false, title: String? = nil) {
        guard !urls.isEmpty else { return }
        let model = RenameModel(urls: urls, selectable: selectable)
        let w = NSWindow(
            contentRect: NSRect(
                x: 0, y: 0,
                width: selectable ? 720 : 680,
                height: selectable ? min(200 + 84 * urls.count, 720) : min(180 + 160 * urls.count, 660)
            ),
            styleMask: [.titled, .closable, .resizable, .miniaturizable],
            backing: .buffered, defer: false)
        w.title = title ?? (urls.count == 1
            ? String(localized: "名前を付ける")
            : String(localized: "\(urls.count)個のファイルに名前を付ける"))
        w.minSize = NSSize(width: 540, height: 300)
        w.isReleasedWhenClosed = false
        model.close = { [weak w] in w?.close() }
        w.contentView = NSHostingView(rootView: RenameView(model: model))
        w.center()
        w.delegate = self
        renameWindows.append(w)
        NSApp.activate(ignoringOtherApps: true)
        w.makeKeyAndOrderFront(nil)
        renameTasks[ObjectIdentifier(w)] = Task { await model.load() }
    }

    func windowWillClose(_ notification: Notification) {
        guard let window = notification.object as? NSWindow else { return }
        if window === settingsWindow {
            settingsStore.flush()
        } else {
            renameTasks.removeValue(forKey: ObjectIdentifier(window))?.cancel()
            renameWindows.removeAll { $0 === window }
        }
    }
}

struct Thumbnail: View {
    let url: URL
    var size: CGFloat = 48
    var cornerRadius: CGFloat = 6
    var kind: String? = nil
    @State private var image: NSImage?

    var body: some View {
        Group {
            if let image {
                Image(nsImage: image).resizable().scaledToFit()
            } else if kind == "folder" {
                ZStack {
                    RoundedRectangle(cornerRadius: cornerRadius)
                        .fill(NameliaTheme.gold.opacity(0.16))
                    Image(systemName: "folder.fill")
                        .font(.system(size: size * 0.44, weight: .semibold))
                        .foregroundStyle(NameliaTheme.gold)
                }
            } else if kind == "audio" || ["mp3", "m4a", "wav", "aac", "flac", "ogg", "opus", "aiff", "wma"].contains(url.pathExtension.lowercased()) {
                ZStack {
                    RoundedRectangle(cornerRadius: cornerRadius)
                        .fill(NameliaTheme.accent.opacity(0.14))
                    Image(systemName: "waveform")
                        .font(.system(size: size * 0.42, weight: .semibold))
                        .foregroundStyle(NameliaTheme.accent)
                }
            } else {
                Image(nsImage: NSWorkspace.shared.icon(forFile: url.path)).resizable().scaledToFit()
            }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: cornerRadius))
        .task(id: url) {
            image = nil
            if kind == "folder" { return }
            let req = QLThumbnailGenerator.Request(
                fileAt: url, size: CGSize(width: size * 2, height: size * 2),
                scale: NSScreen.main?.backingScaleFactor ?? 2, representationTypes: .thumbnail)
            if let rep = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: req) {
                image = rep.nsImage
            }
        }
    }
}
