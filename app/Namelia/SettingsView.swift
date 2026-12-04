import SwiftUI
import AppKit
import Combine
import ServiceManagement

@MainActor
final class SettingsStore: ObservableObject {
    @Published var settings: NameliaSettings? {
        didSet {
            if loaded, settings != oldValue, let settings {
                scheduleSave(settings)
            }
        }
    }
    @Published var error: String?
    @Published var saved = false
    private var loaded = false
    private var loading = false
    private var pending: NameliaSettings?
    private var debounce: Task<Void, Never>?
    private var writer: Task<Void, Never>?
    private var hideSaved: Task<Void, Never>?

    func load() async {
        guard !loaded, !loading else { return }
        loading = true
        defer { loading = false }
        error = nil
        do {
            settings = try await Engine.shared.json(NameliaSettings.self, ["config", "json"])
            loaded = true
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func scheduleSave(_ settings: NameliaSettings) {
        pending = settings
        debounce?.cancel()
        debounce = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(500)) }
            catch { return }
            self?.flush()
        }
    }

    func flush() {
        debounce?.cancel()
        debounce = nil
        guard writer == nil, pending != nil else { return }
        writer = Task { [weak self] in
            guard let self else { return }
            while let snapshot = pending {
                pending = nil
                await save(snapshot)
            }
            writer = nil
        }
    }

    func finishSaving() async {
        flush()
        await writer?.value
    }

    func completeSearchSetup(mode: String) async throws {
        guard var snapshot = settings else {
            throw EngineError(error ?? String(localized: "設定を読み込めませんでした。"))
        }
        snapshot.mode = mode
        snapshot.searchModelChoicePending = false
        settings = snapshot
        // Keep the request pending even when retrying the same selection after a failed save.
        pending = snapshot
        await finishSaving()
        if let error { throw EngineError(error) }
    }

    private func save(_ s: NameliaSettings) async {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        do {
            try await Engine.shared.run(["config", "apply-json"], input: try e.encode(s))
            error = nil
            AppState.shared.showSearchFolders = s.showSearchFolders ?? true
            AppState.shared.searchOtherExtensions = s.searchOtherExtensions ?? false
            AppState.shared.refresh()
            saved = true
            hideSaved?.cancel()
            hideSaved = Task { [weak self] in
                do { try await Task.sleep(for: .milliseconds(1_500)) }
                catch { return }
                self?.saved = false
            }
        } catch {
            saved = false
            self.error = error.localizedDescription
        }
    }
}

private enum SettingsSection: String, CaseIterable, Identifiable {
    case general, naming, models, conversion, search, updates

    var id: Self { self }

    var title: LocalizedStringKey {
        switch self {
        case .general: "一般"
        case .naming: "命名"
        case .models: "モデル"
        case .conversion: "形式変換"
        case .search: "検索と学習"
        case .updates: "アップデート"
        }
    }

    var icon: String {
        switch self {
        case .general: "gearshape"
        case .naming: "character.cursor.ibeam"
        case .models: "cpu"
        case .conversion: "arrow.triangle.2.circlepath"
        case .search: "magnifyingglass"
        case .updates: "arrow.down.circle"
        }
    }
}

struct SettingsView: View {
    @ObservedObject var store: SettingsStore
    @ObservedObject var update: UpdateStore
    @State private var selection: SettingsSection? = .general

    var body: some View {
        HStack(spacing: 0) {
            List(SettingsSection.allCases, selection: $selection) { section in
                Label(section.title, systemImage: section.icon)
                    .tag(section)
            }
            .listStyle(.sidebar)
            .accessibilityLabel("設定項目")
            .frame(width: 178)

            Divider()

            Group {
                if let binding = Binding($store.settings) {
                    detail(selection ?? .general, binding)
                } else if let error = store.error {
                    VStack(spacing: 12) {
                        Text("設定を読み込めません: \(error)")
                        Button("再試行") { Task { await store.load() } }
                    }
                    .padding()
                } else {
                    ProgressView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if update.installing, let message = update.message {
                    HStack {
                        ProgressView().controlSize(.small)
                        Text(message)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity)
                    .background(.bar)
                } else if store.settings != nil && (store.error != nil || store.saved) {
                    HStack {
                        Spacer()
                        if let error = store.error {
                            Text(error).foregroundStyle(.red)
                        } else {
                            Label("保存しました", systemImage: "checkmark.circle.fill")
                                .foregroundStyle(NameliaTheme.ok)
                        }
                    }
                    .font(.caption)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.bar)
                }
            }
        }
        .tint(NameliaTheme.accent)
        .task { await store.load() }
    }

    @ViewBuilder
    private func detail(_ section: SettingsSection, _ settings: Binding<NameliaSettings>) -> some View {
        switch section {
        case .general: GeneralTab(s: settings)
        case .naming: NamingTab(s: settings)
        case .models: ModelTab(s: settings)
        case .conversion: ConvertTab(s: settings)
        case .search: SearchTab(s: settings)
        case .updates: UpdateView(store: update)
        }
    }
}

// MARK: - tabs

private struct GeneralTab: View {
    @Binding var s: NameliaSettings
    @State private var loginItem = SMAppService.mainApp.status == .enabled
    @State private var cliMessage: String?

    var body: some View {
        Form {
            Section("監視・検索するフォルダ") {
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
                Toggle("新しい画像・動画・書類・音声に自動で名前を付ける", isOn: $s.autoRename)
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
        panel.prompt = String(localized: "監視する")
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
            cliMessage = String(localized: "~/.local/bin/namelia を作成しました")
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

    private var isEnglish: Bool {
        if s.nameLanguage == "en" { return true }
        if s.nameLanguage == "ja" { return false }
        return !Locale.preferredLanguages.first.orEmpty.hasPrefix("ja")
    }

    static func sample(_ t: String, _ sep: String, _ words: [String], ext: String = "pdf") -> String {
        let name = words.joined(separator: sep)
        let out = t.replacingOccurrences(of: "{date}", with: "2026-11-29")
            .replacingOccurrences(of: "{ymd}", with: "20261129")
            .replacingOccurrences(of: "{name}", with: name)
        return out + "." + ext
    }

    private func formatExample(_ template: String) -> String {
        let words = isEnglish ? ["Invoice", "Yamada", "Oct"] : ["請求書", "山田商店", "10月分"]
        return Self.sample(template, sep, words)
    }

    private var previewRows: [(String, String)] {
        let t = template.wrappedValue
        if isEnglish {
            return [
                ("IMG_5501.jpg", Self.sample(t, sep, ["Starbucks", "Coffee"], ext: "jpg")),
                ("download (1).pdf", Self.sample(t, sep, ["Invoice", "Yamada", "Oct"], ext: "pdf")),
                ("New Recording 3.m4a", Self.sample(t, sep, ["Launch", "Prep", "Memo"], ext: "m4a")),
            ]
        }
        return [
            ("IMG_5501.jpg", Self.sample(t, sep, ["スターバックス", "コーヒー"], ext: "jpg")),
            ("download (1).pdf", Self.sample(t, sep, ["請求書", "山田商店", "10月分"], ext: "pdf")),
            ("新規録音 3.m4a", Self.sample(t, sep, ["新製品", "発売日", "準備メモ"], ext: "m4a")),
        ]
    }

    var body: some View {
        Form {
            Section("仕上がりプレビュー") {
                ForEach(previewRows, id: \.0) { old, new in
                    HStack(spacing: 8) {
                        Text(old)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .strikethrough()
                            .lineLimit(1)
                        Image(systemName: "arrow.right")
                            .font(.caption2)
                            .foregroundStyle(NameliaTheme.accent)
                        Text(new)
                            .font(.caption.monospaced().weight(.semibold))
                            .lineLimit(1).truncationMode(.middle)
                    }
                }
            }
            Section {
                Picker("名前の言語", selection: $s.nameLanguage) {
                    Text("システムに合わせる").tag("auto")
                    Text("日本語").tag("ja")
                    Text("English").tag("en")
                }
                Picker("形式", selection: template) {
                    ForEach(Self.presets, id: \.self) { t in
                        Text(formatExample(t)).tag(t)
                    }
                    if !Self.presets.contains(template.wrappedValue) {
                        Text("カスタム: \(formatExample(template.wrappedValue))").tag(template.wrappedValue)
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

private extension Optional where Wrapped == String {
    var orEmpty: String { self ?? "" }
}

private struct ModelTab: View {
    @Binding var s: NameliaSettings
    @State private var showAdvanced = false
    var body: some View {
        Form {
            Section("命名モデル") {
                Picker("命名モデル", selection: Binding(
                    get: { s.namingMode ?? "standard" },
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
                Toggle("検索画面に対象フォルダを表示", isOn: Binding(
                    get: { s.showSearchFolders ?? true }, set: { s.showSearchFolders = $0 }
                ))
                Toggle("意味検索を使う（検索用データをこのMacに保存）", isOn: Binding(
                    get: { s.searchSemantic ?? true }, set: { s.searchSemantic = $0 }
                ))
                Toggle("常に .log などの拡張子を検索に含める", isOn: Binding(
                    get: { s.searchOtherExtensions ?? false }, set: { s.searchOtherExtensions = $0 }
                ))
                Toggle("検索時に画像も見て判断する（文字のない写真に有効）", isOn: $s.searchUseImages)
                Toggle("OCRの文字列を保存して検索を速くする", isOn: $s.storeOcrText)
                Stepper("AIが比較する候補数: \(s.searchRerankTop)", value: $s.searchRerankTop, in: 10...200, step: 10)
                    .disabled((s.searchSemantic ?? true) && !s.searchUseImages)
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
                Text("データはこのMac内に保存されます。意味検索ではファイル名とOCRの埋め込みを使います。")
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
                exportMessage = String(decoding: out, as: UTF8.self).components(separatedBy: " ").first.map { String(localized: "\($0)件を書き出しました") }
            } catch {
                exportMessage = error.localizedDescription
            }
        }
    }
}
