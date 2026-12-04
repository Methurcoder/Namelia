import SwiftUI
import AppKit

struct AvailableUpdate: Decodable {
    let tag: String
    let releaseUrl: URL
    let canInstall: Bool
}

@MainActor
final class UpdateStore: ObservableObject {
    @Published private(set) var available: AvailableUpdate?
    @Published private(set) var busy = false
    @Published private(set) var installing = false
    @Published private(set) var message: String?
    @Published private(set) var failed = false

    func check() async {
        guard !busy else { return }
        busy = true
        available = nil
        failed = false
        message = String(localized: "アップデートを確認しています…")
        defer { busy = false }
        do {
            available = try await Engine.shared.json(AvailableUpdate?.self, ["update-check"])
            message = available == nil ? String(localized: "最新版を使用しています。") : nil
        } catch {
            message = error.localizedDescription
            failed = true
        }
    }

    func install(_ update: AvailableUpdate) async {
        guard !busy else { return }
        busy = true
        installing = true
        failed = false
        message = String(localized: "アップデートをダウンロードして検証しています…")
        do {
            try await Engine.shared.run([
                "update-prepare", update.tag, Bundle.main.bundleURL.path,
                String(ProcessInfo.processInfo.processIdentifier)
            ])
            NSApp.terminate(nil)
        } catch {
            message = error.localizedDescription
            failed = true
            busy = false
            installing = false
        }
    }
}


struct UpdateView: View {
    @ObservedObject var store: UpdateStore

    private var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—"
    }

    var body: some View {
        Form {
            Section("Nameliaのバージョン") {
                LabeledContent("現在のバージョン", value: version)
                HStack {
                    Button("アップデートを確認") { Task { await store.check() } }
                        .disabled(store.busy)
                    if store.busy { ProgressView().controlSize(.small) }
                }
                if let message = store.message, !store.installing {
                    Text(message)
                        .foregroundStyle(store.failed ? Color.red : Color.secondary)
                        .textSelection(.enabled)
                }
            }
            if let available = store.available {
                Section("利用できるアップデート") {
                    LabeledContent("新しいバージョン", value: available.tag)
                    if available.canInstall {
                        Button("アップデートして再起動") { Task { await store.install(available) } }
                            .disabled(store.busy)
                    }
                    Link("更新内容とダウンロードを開く", destination: available.releaseUrl)
                }
            }
        }
        .formStyle(.grouped)
    }
}
