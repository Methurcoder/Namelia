import AppKit
import SwiftUI
import QuickLookThumbnailing
import UniformTypeIdentifiers

/// AppKit-managed windows shared by the menu bar, Dock, App Intents, and Finder services.
@MainActor
final class Windows {
    static let shared = Windows()
    private var guideWindow: NSWindow?
    private var renamePicker: NSOpenPanel?
    private var searchWindow: NSWindow?
    private var renameWindows: [NSWindow] = []
    let searchModel = SearchModel()

    func showGuide() {
        if guideWindow == nil {
            let content = NSHostingView(rootView: GuideView(
                state: .shared,
                chooseFiles: { [weak self] in self?.chooseFilesToRename(fromGuide: true) },
                tidy: { [weak self] in self?.tidyFolder() },
                search: { [weak self] in self?.showSearch() },
                settings: { [weak self] in self?.showSettings() }
            ))
            let w = NSWindow(
                contentRect: NSRect(origin: .zero, size: content.fittingSize),
                styleMask: [.titled, .closable], backing: .buffered, defer: false
            )
            w.title = "Nameliaの使い方"
            w.isReleasedWhenClosed = false
            w.contentView = content
            w.center()
            guideWindow = w
        }
        NSApp.activate(ignoringOtherApps: true)
        guideWindow?.makeKeyAndOrderFront(nil)
    }

    func chooseFilesToRename(fromGuide: Bool = false) {
        guard renamePicker == nil else { return }
        let panel = NSOpenPanel()
        panel.title = "名前を付け直すファイルを選択"
        panel.prompt = "候補を見る"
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
                contentRect: NSRect(x: 0, y: 0, width: 680, height: 480),
                styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
                backing: .buffered, defer: false)
            w.title = "Namelia 検索"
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
                contentRect: NSRect(x: 0, y: 0, width: 560, height: 470),
                styleMask: [.titled, .closable, .miniaturizable],
                backing: .buffered, defer: false)
            w.title = "Namelia 設定"
            w.isReleasedWhenClosed = false
            w.contentView = NSHostingView(rootView: SettingsView())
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
                contentRect: NSRect(x: 0, y: 0, width: 640, height: 480),
                styleMask: [.titled, .closable, .resizable, .miniaturizable],
                backing: .buffered, defer: false)
            w.title = "変更の履歴"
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
            panel.title = "整理するフォルダを選択"
            panel.message = "「IMG_1234」「スクリーンショット…」のような機械的な名前のファイルを探して、名前の候補を一覧にします。まだ何も変更しません。"
            panel.prompt = "候補を見る"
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
                    a.messageText = "名前を付け直すファイルは見つかりませんでした"
                    a.informativeText = "「\(folder.lastPathComponent)」には「IMG_1234」「スクリーンショット…」のような機械的な名前の画像・動画・書類・音声がありません。"
                    a.runModal()
                    return
                }
                let limit = 200
                showRename(paths.prefix(limit).map { URL(fileURLWithPath: $0) }, selectable: true,
                           title: "「\(folder.lastPathComponent)」を整理 — \(min(paths.count, limit))件")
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
            contentRect: NSRect(x: 0, y: 0, width: 660, height: min(160 + 150 * urls.count, selectable ? 720 : 640)),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered, defer: false)
        w.title = title ?? (urls.count == 1 ? "名前を付ける" : "\(urls.count)個のファイルに名前を付ける")
        w.isReleasedWhenClosed = false
        model.close = { [weak w] in w?.close() }
        w.contentView = NSHostingView(rootView: RenameView(model: model))
        w.center()
        renameWindows.append(w)
        NSApp.activate(ignoringOtherApps: true)
        w.makeKeyAndOrderFront(nil)
        Task { await model.load() }
    }
}

struct Thumbnail: View {
    let url: URL
    var size: CGFloat = 48
    @State private var image: NSImage?

    var body: some View {
        Group {
            if let image {
                Image(nsImage: image).resizable().scaledToFit()
            } else {
                Image(nsImage: NSWorkspace.shared.icon(forFile: url.path)).resizable().scaledToFit()
            }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: 6))
        .task(id: url) {
            let req = QLThumbnailGenerator.Request(
                fileAt: url, size: CGSize(width: size * 2, height: size * 2),
                scale: NSScreen.main?.backingScaleFactor ?? 2, representationTypes: .thumbnail)
            if let rep = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: req) {
                image = rep.nsImage
            }
        }
    }
}
