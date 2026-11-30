import SwiftUI
import AppKit
import Combine
import ServiceManagement

@MainActor
final class SettingsStore: ObservableObject {
    @Published var settings: NameliaSettings?
    @Published var error: String?
    @Published var saved = false
    private var bag = Set<AnyCancellable>()

    init() {
        $settings
            .dropFirst(2) // initial nil + loaded value
            .debounce(for: .milliseconds(500), scheduler: RunLoop.main)
            .sink { [weak self] s in
                guard let self, let s else { return }
                Task { await self.save(s) }
            }
            .store(in: &bag)
    }

    func load() async {
        do {
            settings = try await Engine.shared.json(NameliaSettings.self, ["config", "json"])
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func save(_ s: NameliaSettings) async {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        do {
            try await Engine.shared.run(["config", "apply-json"], input: try e.encode(s))
            error = nil
            saved = true
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            saved = false
            AppState.shared.refresh()
        } catch {
            self.error = error.localizedDescription
        }
    }
}

struct SettingsView: View {
    @StateObject private var store = SettingsStore()

    var body: some View {
        Group {
            if let binding = Binding($store.settings) {
                TabView {
                    GeneralTab(s: binding).tabItem { Label("一般", systemImage: "gearshape") }
                    NamingTab(s: binding).tabItem { Label("命名", systemImage: "character.cursor.ibeam") }
                    ModelTab(s: binding).tabItem { Label("モデル", systemImage: "cpu") }
                    ConvertTab(s: binding).tabItem { Label("形式変換", systemImage: "arrow.triangle.2.circlepath") }
                    SearchTab(s: binding).tabItem { Label("検索と学習", systemImage: "magnifyingglass") }
                }
                .overlay(alignment: .bottomTrailing) {
                    HStack(spacing: 6) {
                        if let e = store.error {
                            Text(e).foregroundStyle(.red)
                        } else if store.saved {
                            Label("保存しました", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                        }
                    }
                    .font(.caption)
                    .padding(10)
                }
            } else if let e = store.error {
                Text("設定を読み込めません: \(e)").padding()
            } else {
                ProgressView().padding(40)
            }
        }
        .frame(width: 560, height: 470)
        .task { await store.load() }
    }
}

// MARK: - tabs

private struct GeneralTab: View {
    @Binding var s: NameliaSettings
    @State private var loginItem = SMAppService.mainApp.status == .enabled
    @State private var cliMessage: String?

    var body: some View {
        Form {
            Section("監視するフォルダ") {
                ForEach(s.watchDirs, id: \.self) { dir in
                    HStack {
                        Image(systemName: "folder")
                        Text(dir.replacingOccurrences(of: NSHomeDirectory(), with: "~")).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Button(role: .destructive) { s.watchDirs.removeAll { $0 == dir } } label: {
                            Image(systemName: "minus.circle")
                        }
                        .buttonStyle(.borderless)
                    }
                }
                Button("フォルダを追加…") { addFolder() }
                Toggle("サブフォルダも監視する", isOn: $s.recursive)
            }
            Section("自動命名") {
                Toggle("新しい画像・動画に自動で名前を付ける", isOn: $s.autoRename)
                Toggle("「IMG_1234」「スクリーンショット…」など機械的な名前だけ変更する", isOn: $s.renameOnlyGenericNames)
                    .disabled(!s.autoRename)
                Toggle("名前を変えたら通知する", isOn: $s.notify)
            }
            Section("起動") {
                Toggle("ログイン時にNameliaを開く", isOn: $loginItem)
                    .onChange(of: loginItem) { _, on in
                        do {
                            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
                        } catch {
                            loginItem = SMAppService.mainApp.status == .enabled
                        }
                    }
                HStack {
                    Button("ターミナル用コマンド（namelia）をインストール") { installCLI() }
                    if let m = cliMessage { Text(m).font(.caption).foregroundStyle(.secondary) }
                }
            }
        }
        .formStyle(.grouped)
    }

    private func addFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = true
        panel.prompt = "監視する"
        if panel.runModal() == .OK {
            for u in panel.urls where !s.watchDirs.contains(u.path) { s.watchDirs.append(u.path) }
        }
    }

    private func installCLI() {
        let bin = URL(fileURLWithPath: NSHomeDirectory() + "/.local/bin", isDirectory: true)
        let link = bin.appendingPathComponent("namelia")
        do {
            try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
            try? FileManager.default.removeItem(at: link)
            try FileManager.default.createSymbolicLink(at: link, withDestinationURL: Engine.shared.binary)
            cliMessage = "~/.local/bin/namelia を作成しました"
        } catch {
            cliMessage = error.localizedDescription
        }
    }
}

private struct NamingTab: View {
    @Binding var s: NameliaSettings

    static let presets = ["{date}_{name}", "{ymd}_{name}", "{name}_{date}", "{name}"]

    private var sep: String { s.wordSeparator ?? "_" }

    /// The template; choosing one also turns the date on or off.
    private var template: Binding<String> {
        Binding(
            get: { s.nameTemplate ?? "{date}_{name}" },
            set: { t in
                s.nameTemplate = t
                s.datePrefix = t.contains("{date}") || t.contains("{ymd}")
            })
    }

    private func setSeparator(_ new: String) {
        // Presets follow the separator so "2026-11-29-請求書" style stays consistent.
        let t = template.wrappedValue
        if Self.presets.contains(t) || Self.presets.contains(t.replacingOccurrences(of: sep, with: "_")) {
            template.wrappedValue = t.replacingOccurrences(of: "}\(sep){", with: "}\(new == " " ? "_" : new){")
                .replacingOccurrences(of: "}_{", with: "}\(new == " " ? "_" : new){")
        }
        s.wordSeparator = new
    }

    static func sample(_ t: String, _ sep: String) -> String {
        let name = ["請求書", "山田商店", "10月分"].joined(separator: sep)
        let out = t.replacingOccurrences(of: "{date}", with: "2026-11-29")
            .replacingOccurrences(of: "{ymd}", with: "20261129")
            .replacingOccurrences(of: "{name}", with: name)
        return out + ".pdf"
    }

    var body: some View {
        Form {
            Section {
                Picker("名前の言語", selection: $s.nameLanguage) {
                    Text("システムに合わせる").tag("auto")
                    Text("日本語").tag("ja")
                    Text("English").tag("en")
                }
                Picker("形式", selection: template) {
                    ForEach(Self.presets, id: \.self) { t in
                        Text(Self.sample(t, sep)).tag(t)
                    }
                    if !Self.presets.contains(template.wrappedValue) {
                        Text("カスタム: \(Self.sample(template.wrappedValue, sep))").tag(template.wrappedValue)
                    }
                }
                Picker("単語の区切り", selection: Binding(get: { sep }, set: { setSeparator($0) })) {
                    Text("_ アンダースコア").tag("_")
                    Text("- ハイフン").tag("-")
                    Text("空白").tag(" ")
                }
                .pickerStyle(.segmented)
                TextField("カスタム形式", text: template)
                    .font(.system(.body, design: .monospaced))
                Stepper("最大 \(s.nameMaxChars) 文字", value: $s.nameMaxChars, in: 20...120, step: 5)
            } header: {
                Text("ファイル名")
            } footer: {
                Text("{date} = 2026-11-29、{ymd} = 20261129、{name} = AIが付けた名前。日付は撮影日（なければ作成日）です。")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("動画") {
                Stepper("解析するフレーム数: \(s.videoFrames)", value: $s.videoFrames, in: 1...16)
                Stepper("モデルに見せる画像の上限: \(s.model.maxImages)", value: $s.model.maxImages, in: 1...8)
            }
        }
        .formStyle(.grouped)
    }
}

private struct ModelTab: View {
    @Binding var s: NameliaSettings
    @State private var showAdvanced = false
    var body: some View {
        Form {
            Section("命名モデル") {
                Picker("命名モデル", selection: Binding(
                    get: { s.namingMode ?? "advanced" },
                    set: { s.namingMode = $0 }
                )) {
                    Text("LFM3-Omni-2B（画像・動画・音声）").tag("advanced")
                    Text("LFM2.5-VL-450M（軽量・画像と動画フレーム）").tag("standard")
                }
                .pickerStyle(.radioGroup)
            }
            Section {
                Picker("検索モデル", selection: $s.mode) {
                    Text("高精度（推奨）— d1-2B（約1.8 GB）").tag("advanced")
                    Text("軽量 — d1-omni-600M（速い・約0.9 GB、1枚だけを探す検索は苦手）").tag("standard")
                }
                .pickerStyle(.radioGroup)
            } footer: {
                Text("初めて使うモデルは自動でダウンロードされます。以降は完全にローカルで動作します。")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("メモリ") {
                Stepper("使っていない時 \(s.model.idleUnloadSecs) 秒でモデルを解放", value: $s.model.idleUnloadSecs, in: 15...3600, step: 15)
                Stepper("並列処理数: \(s.model.parallel)", value: $s.model.parallel, in: 1...8)
            }
            DisclosureGroup("詳細", isExpanded: $showAdvanced) {
                TextField("軽量モデル（Hugging Face）", text: $s.model.standard.hf)
                TextField("高精度モデル（Hugging Face）", text: $s.model.advanced.hf)
                TextField("ローカルGGUF（SFT済みモデルなど）", text: Binding(
                    get: { activeSpec.wrappedValue.gguf ?? "" },
                    set: { activeSpec.wrappedValue.gguf = $0.isEmpty ? nil : $0 }))
                TextField("ローカルmmproj", text: Binding(
                    get: { activeSpec.wrappedValue.mmproj ?? "" },
                    set: { activeSpec.wrappedValue.mmproj = $0.isEmpty ? nil : $0 }))
                TextField("llama-server", text: $s.model.llamaServer)
            }
        }
        .formStyle(.grouped)
    }

    private var activeSpec: Binding<ModelSpec> {
        s.mode == "advanced" ? $s.model.advanced : $s.model.standard
    }
}

private struct ConvertTab: View {
    @Binding var s: NameliaSettings
    var body: some View {
        Form {
            Section {
                Toggle("拡張子を変更したら、ファイルの形式も変換する", isOn: $s.convertOnExtensionChange)
            } footer: {
                Text("例：「写真.heic」を「写真.jpg」に変えると中身もJPEGに変換します。変換前のファイルはバックアップされ、失敗した場合は元の形式と拡張子に戻します。")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("バックアップ") {
                Stepper("変換前のファイルを \(s.backupKeepDays) 日間保管", value: $s.backupKeepDays, in: 1...365)
                Button("バックアップフォルダを開く") {
                    let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
                        .appendingPathComponent("Namelia/backups")
                    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                    NSWorkspace.shared.open(dir)
                }
            }
        }
        .formStyle(.grouped)
    }
}

private struct SearchTab: View {
    @Binding var s: NameliaSettings
    @State private var exportMessage: String?
    var body: some View {
        Form {
            Section("検索") {
                Toggle("検索時に画像も見て判断する（文字のない写真に有効）", isOn: $s.searchUseImages)
                Toggle("OCRの文字列を保存して検索を速くする", isOn: $s.storeOcrText)
                Stepper("AIが比較する候補数: \(s.searchRerankTop)", value: $s.searchRerankTop, in: 10...200, step: 10)
            }
            Section {
                Toggle("名前の修正や検索結果の選択を学習データとして記録する", isOn: $s.collectFeedback)
                HStack {
                    Button("学習データを書き出す…") { export() }
                    if let m = exportMessage { Text(m).font(.caption).foregroundStyle(.secondary) }
                }
            } header: {
                Text("学習")
            } footer: {
                Text("データはこのMacの中だけに保存されます。要約や埋め込みは保存しません。")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }

    private func export() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "namelia-sft.jsonl"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            do {
                let out = try await Engine.shared.run(["sft", "export", url.path])
                exportMessage = String(decoding: out, as: UTF8.self).components(separatedBy: " ").first.map { "\($0)件を書き出しました" }
            } catch {
                exportMessage = error.localizedDescription
            }
        }
    }
}
