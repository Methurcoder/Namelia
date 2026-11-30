import SwiftUI
import AppKit
import CoreServices
import UserNotifications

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

    func applicationWillTerminate(_ notification: Notification) {
        Engine.shared.stopDaemon()
    }
}

@MainActor
final class AppState: ObservableObject {
    static let shared = AppState()
    @Published var paused = false
    @Published var statusLine = "起動中…"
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
                let s = try await Engine.shared.json(DaemonStatus.self, ["ctl", "status"])
                paused = s.paused
                let model = s.mode == "advanced" ? "d1-2B" : "d1-omni-600M"
                statusLine = "\(s.paused ? "一時停止中" : "監視中") · \(model) · \(s.modelLoaded ? "モデル使用中" : "待機")"
            } catch {
                statusLine = "エンジン起動中…"
            }
        }
    }

    func setPaused(_ v: Bool) {
        paused = v
        Task {
            _ = try? await Engine.shared.run(["ctl", v ? "pause" : "resume"])
            refresh()
        }
    }

    func undoLast() {
        Task {
            do {
                let out = try await Engine.shared.run(["restore", "--last", "1"])
                let text = String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                Notifier.post("元に戻しました", text.isEmpty ? "元に戻す操作はありません" : (text.components(separatedBy: "/").last ?? text))
            } catch {
                Notifier.post("元に戻せませんでした", error.localizedDescription)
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
        Button("使い方…") { Windows.shared.showGuide() }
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
