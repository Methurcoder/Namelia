import SwiftUI
import AppKit
import CoreServices
import UserNotifications

enum NameliaTheme {
    static let accent = Color(red: 0.784, green: 0.063, blue: 0.180) // #C8102E Camellia Crimson
    static let gold = Color(red: 0.855, green: 0.655, blue: 0.220)   // #DAA738 Warm Gold
    static let ok = Color(red: 0.18, green: 0.68, blue: 0.42)
}

@main
struct NameliaApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var state = AppState.shared

    var body: some Scene {
        MenuBarExtra {
            MenuContent().environmentObject(state)
        } label: {
            Image(state.menuBarIcon).accessibilityLabel("Namelia")
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private let services = ServiceProvider()

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.servicesProvider = services
        NSUpdateDynamicServices()
        Engine.shared.startDaemon()
        Task { @MainActor in AppState.shared.startPolling() }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert]) { _, _ in }
    }

    func applicationShouldOpenUntitledFile(_ sender: NSApplication) -> Bool {
        let event = NSAppleEventManager.shared().currentAppleEvent
        let reason = event?.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
        return reason != OSType(keyAELaunchedAsLogInItem) && reason != OSType(keyAELaunchedAsServiceItem)
    }

    func applicationOpenUntitledFile(_ sender: NSApplication) -> Bool {
        Windows.shared.showGuide()
        return true
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if hasVisibleWindows { return true }
        Windows.shared.showGuide()
        return false
    }

    /// namelia://search?q=…  ·  namelia://rename?path=…  ·  namelia://settings
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls where url.scheme == "namelia" {
            let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
            switch url.host {
            case "search":
                Task { @MainActor in Windows.shared.showSearch(query: items.first { $0.name == "q" }?.value) }
            case "rename":
                let paths = items.filter { $0.name == "path" }.compactMap(\.value).map { URL(fileURLWithPath: $0) }
                Task { @MainActor in Windows.shared.showRename(paths) }
            case "settings":
                Task { @MainActor in Windows.shared.showSettings() }
            default:
                break
            }
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Task { @MainActor in
            await Windows.shared.settingsStore.finishSaving()
            await Engine.shared.stopDaemon()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}

@MainActor
final class AppState: ObservableObject {
    static let shared = AppState()
    @Published var paused = false
    @Published var modelLabel = "d1-2B"
    @Published var modelLoaded = false
    @Published var searchModelLoaded = false
    @Published var searchModelLoading = false
    @Published var showSearchFolders = true
    @Published var searchOtherExtensions = false
    @Published var watchDirs: [String] = []
    @Published var engineReady = false
    @Published var statusLine = String(localized: "起動中…")
    private var timer: Timer?
    var menuBarIcon: String { paused ? "MenuBarIconPaused" : "MenuBarIcon" }

    func startPolling() {
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { _ in
            Task { @MainActor in AppState.shared.refresh() }
        }
    }

    func refresh() {
        Task {
            do {
                let s = try await Engine.shared.status()
                paused = s.paused
                modelLabel = s.mode == "advanced" ? "d1-2B" : "d1-omni-600M"
                modelLoaded = s.modelLoaded
                searchModelLoaded = s.searchModelLoaded ?? s.modelLoaded
                searchModelLoading = s.searchModelLoading ?? false
                showSearchFolders = s.showSearchFolders ?? true
                searchOtherExtensions = s.searchOtherExtensions ?? false
                watchDirs = s.watching ?? []
                engineReady = true
                let watching = s.paused ? String(localized: "一時停止中") : String(localized: "監視中")
                let activity = s.modelLoaded ? String(localized: "モデル使用中") : String(localized: "待機")
                statusLine = "\(watching) · \(modelLabel) · \(activity)"
            } catch {
                engineReady = false
                statusLine = String(localized: "エンジン起動中…")
            }
        }
    }

    func setPaused(_ v: Bool) {
        paused = v
        Task {
            await Engine.shared.setPaused(v)
            refresh()
        }
    }

    func undoLast() {
        Task {
            do {
                let out = try await Engine.shared.run(["restore", "--last", "1"])
                let text = String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                Notifier.post(String(localized: "元に戻しました"), text.isEmpty ? String(localized: "元に戻す操作はありません") : (text.components(separatedBy: "/").last ?? text))
            } catch {
                Notifier.post(String(localized: "元に戻せませんでした"), error.localizedDescription)
            }
        }
    }
}

struct MenuContent: View {
    @EnvironmentObject var state: AppState

    var body: some View {
        Text(state.statusLine)
        Divider()
        Button("検索…") { Windows.shared.showSearch() }
            .keyboardShortcut("f")
        Button("ファイルの名前を付け直す…") { Windows.shared.chooseFilesToRename() }
        Button("フォルダをまとめて整理…") { Windows.shared.tidyFolder() }
        Divider()
        Button("変更の履歴…") { Windows.shared.showHistory() }
        Button("直前の変更を元に戻す") { state.undoLast() }
        Toggle("一時停止", isOn: Binding(get: { state.paused }, set: { state.setPaused($0) }))
        Divider()
        Button("ホーム・使い方…") { Windows.shared.showGuide() }
        Button("設定…") { Windows.shared.showSettings() }
            .keyboardShortcut(",")
        Button("Nameliaを終了") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

enum Notifier {
    static func post(_ title: String, _ body: String) {
        let c = UNMutableNotificationContent()
        c.title = title
        c.body = body
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil))
    }
}
