import SwiftUI
import AppKit

private struct AvailableUpdate: Decodable {
    let tag: String
    let releaseUrl: URL
    let canInstall: Bool
}

struct UpdateView: View {
    @State private var available: AvailableUpdate?
    @State private var busy = false
    @State private var message: String?
    @State private var failed = false

    private var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—"
    }

    var body: some View {
        Form {
            Section("Nameliaのバージョン") {
                LabeledContent("現在のバージョン", value: version)
                HStack {
                    Button("アップデートを確認") { Task { await check() } }
                        .disabled(busy)
                    if busy { ProgressView().controlSize(.small) }
                }
                if let message {
                    Text(message)
                        .foregroundStyle(failed ? Color.red : Color.secondary)
                        .textSelection(.enabled)
                }
            }
            if let available {
                Section("利用できるアップデート") {
                    LabeledContent("新しいバージョン", value: available.tag)
                    if available.canInstall {
                        Button("アップデートして再起動") { Task { await install(available) } }
                            .disabled(busy)
                    }
                    Link("更新内容とダウンロードを開く", destination: available.releaseUrl)
                }
            }
        }
        .formStyle(.grouped)
    }

    @MainActor
    private func check() async {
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

    @MainActor
    private func install(_ update: AvailableUpdate) async {
        busy = true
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
        }
    }
}
