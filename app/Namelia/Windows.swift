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
        panel.allowedContentTypes = [.image, .movie]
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

    func showRename(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        let model = RenameModel(urls: urls)
        let w = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 620, height: min(160 + 150 * urls.count, 640)),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered, defer: false)
        w.title = urls.count == 1 ? "名前を付ける" : "\(urls.count)個のファイルに名前を付ける"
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
