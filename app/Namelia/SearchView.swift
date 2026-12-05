import SwiftUI
import AppKit
import UniformTypeIdentifiers

enum SearchMedia: String, CaseIterable {
    case all, image, video, document, audio

    var label: String {
        switch self {
        case .all: String(localized: "すべての種類")
        case .image: String(localized: "画像のみ")
        case .video: String(localized: "動画のみ")
        case .document: String(localized: "書類のみ")
        case .audio: String(localized: "音声のみ")
        }
    }
}

enum SearchOrder: String, CaseIterable {
    case relevance, nameAscending, nameDescending

    var label: String {
        switch self {
        case .relevance: String(localized: "関連度順")
        case .nameAscending: String(localized: "名前順（昇順）")
        case .nameDescending: String(localized: "名前順（降順）")
        }
    }
}

private struct SearchExpansion: OptionSet {
    let rawValue: Int

    static let files = Self(rawValue: 1 << 0)
    static let otherExtensions = Self(rawValue: 1 << 1)

    var label: String {
        if contains([.files, .otherExtensions]) {
            return String(localized: "ファイルとその他の拡張子も含めて検索")
        }
        if contains(.files) {
            return String(localized: "ファイルも含めて検索")
        }
        return String(localized: "その他の拡張子も含めて検索")
    }

    // Keep the button available when the engine keeps an inferred media restriction.
    static func hasMediaHint(_ query: String) -> Bool {
        let query = query.folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
        if query.hasPrefix("ocr:") || query.hasPrefix("text:") { return false }
        return [
            "pdf", "書類", "資料", "文書", "ドキュメント", "document", "スプレッドシート", "word", "excel", "powerpoint",
            "音声", "音源", "録音", "ボイスメモ", "音楽", "audio", "recording", "voice memo", "podcast",
            "動画", "ビデオ", "video", "movie", "録画", "画面収録", "clip",
            "写真", "画像", "スクショ", "スクリーンショット", "photo", "picture", "image", "screenshot",
        ].contains(where: query.contains)
    }

    static func suggested(for query: String, media: SearchMedia) -> Self {
        let query = query.folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
        let namesFiles = query.contains("ファイル") || query.range(
            of: #"\bfiles?\b"#, options: .regularExpression
        ) != nil
        let namesOtherExtensions = query.range(
            of: #"(?<!カタ)(?<!ブ)ログ(?!イン|アウト)|\b(?:logs?|stdout|stderr|oom|trace|jsonl|ndjson|csv)\b|(?:^|[\s「(])\.[a-z][a-z0-9]{0,11}\b"#,
            options: .regularExpression
        ) != nil || (query.contains("計算") && ["ズレ", "ずれ", "不一致", "誤差"].contains(where: query.contains))
        var suggestion: Self = []
        if namesFiles || (media != .all && namesOtherExtensions) {
            suggestion.insert(.files)
        }
        if namesOtherExtensions {
            suggestion.insert(.otherExtensions)
        }
        return suggestion
    }
}

@MainActor
final class SearchModel: ObservableObject {
    @Published var query = ""
    @Published var folder: URL?
    @Published var media = SearchMedia.all
    @Published var includeFolders = false
    @Published var order = SearchOrder.relevance
    @Published private(set) var hits: [Hit] = []
    @Published private(set) var busy = false
    @Published private(set) var stage: String?
    @Published var message: String?
    @Published private(set) var moreImagesError: String?
    @Published private var visualCursor: SearchVisualCursor?
    private var requestID = UUID()
    private var activeCancel: SearchCancellation?
    private var submittedQuery = ""
    private var expandedQuery = ""
    @Published private var expansion: SearchExpansion = []
    @Published private var visibleCount = 10

    var displayedHits: [Hit] {
        if order == .relevance {
            return Array(hits.prefix(visibleCount))
        }
        let ordered = hits.sorted { a, b in
            let byName = a.url.lastPathComponent.localizedStandardCompare(b.url.lastPathComponent)
            if byName == .orderedSame { return a.path < b.path }
            return byName == (order == .nameAscending ? .orderedAscending : .orderedDescending)
        }
        return Array(ordered.prefix(visibleCount))
    }

    var hasMoreHits: Bool { hits.count > visibleCount }
    var canContinueImages: Bool {
        !busy && visualCursor != nil && query.trimmingCharacters(in: .whitespacesAndNewlines) == submittedQuery
    }
    var canShowMore: Bool { hasMoreHits || canContinueImages }

    func showMoreHits() async {
        if hasMoreHits {
            visibleCount += 10
            return
        }
        guard canContinueImages, let cursor = visualCursor else { return }
        let id = UUID()
        let cancel = SearchCancellation()
        requestID = id
        activeCancel = cancel
        message = nil
        moreImagesError = nil
        stage = String(localized: "追加の画像を確認中…")
        busy = true

        do {
            let page = try await Engine.shared.searchMoreImages(cursor: cursor, cancel: cancel) { [weak self] update in
                Task { @MainActor in
                    guard let self, self.requestID == id, self.busy else { return }
                    self.stage = Self.progressLabel(update)
                }
            }
            guard requestID == id else { return }
            visualCursor = page.visualCursor
            let previousCount = hits.count
            mergeAdditionalHits(page.hits)
            if hits.count > previousCount { visibleCount += 10 }
        } catch is CancellationError {
            guard requestID == id else { return }
        } catch {
            guard requestID == id else { return }
            moreImagesError = error.localizedDescription
        }
        guard requestID == id else { return }
        stage = nil
        activeCancel = nil
        busy = false
        showEmptyMessage()
    }

    private func mergeAdditionalHits(_ additions: [Hit]) {
        guard !additions.isEmpty else { return }
        var combined = hits
        var positions = Dictionary(hits.enumerated().map { ($1.path, $0) }, uniquingKeysWith: { first, _ in first })
        for hit in additions {
            if let index = positions[hit.path] {
                if hit.score > combined[index].score { combined[index] = hit }
            } else {
                positions[hit.path] = combined.count
                combined.append(hit)
            }
        }
        hits = combined.enumerated().sorted {
            if $0.element.score != $1.element.score { return $0.element.score > $1.element.score }
            return $0.offset < $1.offset
        }.map(\.element)
    }

    private func showEmptyMessage() {
        if hits.isEmpty {
            message = visualCursor == nil
                ? String(localized: "この範囲で「\(submittedQuery)」に一致するファイルはありません")
                : String(localized: "確認した画像では「\(submittedQuery)」に一致するものはありません")
        }
    }

    func stop(keepHits: Bool = true) {
        activeCancel?.cancel()
        activeCancel = nil
        requestID = UUID()
        busy = false
        stage = nil
        if !keepHits {
            hits = []
            visualCursor = nil
            moreImagesError = nil
        } else if visualCursor != nil {
            showEmptyMessage()
        }
    }

    private func applyUpdate(id: UUID, update: SearchProgress) {
        guard requestID == id, busy else { return }
        hits = update.hits
        stage = Self.progressLabel(update)
    }

    private static func progressLabel(_ update: SearchProgress) -> String? {
        // The engine also serves the Japanese CLI. Use its counters to format GUI progress
        // in the app's language and fall back to the generic status for an unknown stage.
        switch update.stage.components(separatedBy: " (").first {
        case "文字を読み取り中…":
            String(localized: "文字を読み取り中… (\(update.done)/\(update.total))")
        case "AIで候補を絞り込み中…":
            String(localized: "AIで候補を絞り込み中…")
        case "AIで確認中…", "AIで候補を確認中…":
            String(localized: "AIで候補を確認中… (\(update.done)/\(update.total))")
        case "意味検索で照合中…":
            String(localized: "意味検索で照合中…")
        case "追加ファイルを検索中…":
            String(localized: "追加ファイルを検索中…")
        case "画像の内容を確認中…":
            String(localized: "画像の内容を確認中… (\(update.done)/\(update.total))")
        case "検索インデックスを作成中…":
            String(localized: "検索インデックスを作成中… (\(update.done)/\(update.total))")
        default:
            nil
        }
    }

    fileprivate func expansionSuggestion(alwaysIncludeOtherExtensions: Bool) -> SearchExpansion {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return [] }
        var suggestion = SearchExpansion.suggested(for: q, media: media)
        if q == expandedQuery {
            suggestion.subtract(expansion)
        }
        let scopeIncludesExtras = suggestion.contains(.files) || (q == expandedQuery && expansion.contains(.files))
            || (media == .all && !SearchExpansion.hasMediaHint(q))
        if alwaysIncludeOtherExtensions && scopeIncludesExtras {
            suggestion.remove(.otherExtensions)
        }
        return suggestion
    }

    fileprivate func expand(_ additions: SearchExpansion) async {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if q != expandedQuery {
            expansion = []
            expandedQuery = q
        }
        expansion.formUnion(additions)
        if additions.contains(.files), media != .all {
            media = .all
        } else {
            await search()
        }
    }

    func resetExpansionForNewQuery() {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if q != submittedQuery && visualCursor != nil {
            visualCursor = nil
            moreImagesError = nil
            stop()
        }
        if !expansion.isEmpty, q != expandedQuery {
            expansion = []
            expandedQuery = ""
        }
    }

    func changeMedia() async {
        if media != .all {
            expansion.remove(.files)
        }
        await search()
    }

    func search() async {
        activeCancel?.cancel()
        activeCancel = nil
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = UUID()
        requestID = id
        visibleCount = 10
        hits = []
        stage = nil
        message = nil
        visualCursor = nil
        moreImagesError = nil
        busy = !q.isEmpty
        guard busy else { return }

        let cancel = SearchCancellation()
        activeCancel = cancel
        submittedQuery = q
        let expansion = q == expandedQuery ? self.expansion : []

        do {
            let results = try await Engine.shared.searchStream(
                query: q,
                limit: 50,
                folder: folder,
                media: media == .all ? nil : media.rawValue,
                includeFolders: includeFolders,
                includeFiles: expansion.contains(.files),
                includeOtherExtensions: expansion.contains(.otherExtensions),
                cancel: cancel
            ) { [weak self] update in
                Task { @MainActor in self?.applyUpdate(id: id, update: update) }
            }
            guard requestID == id else { return }
            hits = results.hits
            if q == query.trimmingCharacters(in: .whitespacesAndNewlines) {
                visualCursor = results.visualCursor
            }
            stage = nil
            activeCancel = nil
            AppState.shared.searchModelLoaded = true
            AppState.shared.searchModelLoading = false
            AppState.shared.refresh()
            showEmptyMessage()
        } catch is CancellationError {
            guard requestID == id else { return }
            stage = nil
            activeCancel = nil
        } catch {
            guard requestID == id else { return }
            stage = nil
            activeCancel = nil
            message = error.localizedDescription
        }
        if requestID == id {
            busy = false
        }
    }

    func clear() {
        stop(keepHits: false)
        query = ""
        submittedQuery = ""
        expandedQuery = ""
        expansion = []
        includeFolders = false
        message = nil
    }

    func opened(_ hit: Hit) {
        if busy {
            stop(keepHits: true)
        }
        let shown = order == .relevance ? hits.map(\.path) : []
        Task { await Engine.shared.recordOpened(query: submittedQuery, path: hit.path, shown: shown) }
    }

    func restore(_ hit: Hit) {
        Task {
            do {
                try await Engine.shared.run(["restore", hit.path])
                await search()
            } catch {
                message = error.localizedDescription
            }
        }
    }
}

struct SearchView: View {
    @ObservedObject var model: SearchModel
    @ObservedObject private var appState = AppState.shared
    @State private var selection: Hit.ID?
    @FocusState private var focused: Bool
    @State private var choosingFolder = false

    private var moreHitsButton: some View {
        Button("もっと見る") { Task { await model.showMoreHits() } }
            .help(model.hasMoreHits
                ? String(localized: "検索結果を10件表示")
                : String(localized: "未確認の画像を最大40枚追加で調べます"))
    }

    private static let sampleQueries = [
        String(localized: "請求書"),
        String(localized: "スクリーンショット"),
        String(localized: "会議メモ"),
        String(localized: "海の写真"),
    ]

    @ViewBuilder
    private func expansionButton(_ expansion: SearchExpansion) -> some View {
        let button = Button {
            Task { await model.expand(expansion) }
        } label: {
            Label(expansion.label, systemImage: "magnifyingglass")
        }
        if #available(macOS 26.0, *) {
            button.buttonStyle(.glass).buttonBorderShape(.capsule)
        } else {
            button.buttonStyle(.bordered).buttonBorderShape(.capsule)
        }
    }

    private var selectedHit: Hit? {
        guard let selection else { return model.displayedHits.first }
        return model.displayedHits.first(where: { $0.id == selection }) ?? model.displayedHits.first
    }

    private func matchesFolder(_ dir: String, _ folder: URL?) -> Bool {
        guard let folder else { return false }
        return URL(fileURLWithPath: dir).standardizedFileURL.path == folder.standardizedFileURL.path
    }

    private var clusteredFolder: (url: URL, count: Int)? {
        let hits = model.displayedHits
        guard !model.includeFolders, hits.count >= 3, !hits.contains(where: \.isFolder) else {
            return nil
        }
        let home = URL(fileURLWithPath: NSHomeDirectory()).standardizedFileURL.path
        var excluded: Set<String> = [home, "/"]
        for sub in ["Desktop", "Downloads", "Documents", "Pictures", "Movies", "Music"] {
            excluded.insert(URL(fileURLWithPath: home).appendingPathComponent(sub).standardizedFileURL.path)
        }
        for dir in appState.watchDirs {
            excluded.insert(URL(fileURLWithPath: dir).standardizedFileURL.path)
        }
        if let scopeDir = model.folder {
            excluded.insert(scopeDir.standardizedFileURL.path)
        }

        var counts: [String: (url: URL, count: Int)] = [:]
        for hit in hits {
            var cur = hit.url.deletingLastPathComponent().standardizedFileURL
            for _ in 0..<5 {
                let p = cur.path
                if p == "/" || excluded.contains(p) { break }
                if !cur.lastPathComponent.hasPrefix(".") {
                    counts[p, default: (cur, 0)].count += 1
                }
                let parent = cur.deletingLastPathComponent().standardizedFileURL
                if parent.path == p { break }
                cur = parent
            }
        }
        let best = counts.values
            .filter { $0.count >= 3 && Double($0.count) / Double(hits.count) >= 0.30 }
            .max { a, b in
                if a.count != b.count { return a.count < b.count }
                return a.url.path.count < b.url.path.count
            }
        return best.map { ($0.url, $0.count) }
    }

    var body: some View {
        VStack(spacing: 0) {
            // Search box
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(NameliaTheme.accent)
                    .font(.title2)
                TextField("例：Amazonの請求書、海の写真、先週の会議メモ", text: $model.query)
                    .textFieldStyle(.plain)
                    .font(.title2)
                    .focused($focused)
                    .onSubmit { Task { await model.search() } }
                if model.busy {
                    ProgressView().controlSize(.small)
                    Button {
                        stopSearch()
                    } label: {
                        Image(systemName: "stop.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .help("検索を停止")
                } else if !model.query.isEmpty {
                    Button {
                        model.clear()
                        selection = nil
                        focused = true
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .help("クリア")
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 30)
            .padding(.bottom, 10)

            // Scope strip: registered folders + change button
            if appState.showSearchFolders {
                HStack(spacing: 6) {
                    Text("検索対象:")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize()

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ScopeChip(title: String(localized: "登録済みすべて"), active: model.folder == nil) {
                                model.folder = nil
                            }

                            if appState.watchDirs.isEmpty {
                                Text("登録済みフォルダなし")
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                            } else {
                                ForEach(appState.watchDirs, id: \.self) { dir in
                                    let url = URL(fileURLWithPath: dir)
                                    let selected = matchesFolder(dir, model.folder)
                                    ScopeChip(
                                        title: url.lastPathComponent.isEmpty ? dir : url.lastPathComponent,
                                        icon: "folder",
                                        active: selected,
                                        helpText: dir.replacingOccurrences(of: NSHomeDirectory(), with: "~")
                                    ) {
                                        model.folder = selected ? nil : url
                                    }
                                }
                            }

                            if let custom = model.folder, !appState.watchDirs.contains(where: { matchesFolder($0, custom) }) {
                                ScopeChip(
                                    title: custom.lastPathComponent,
                                    icon: "folder",
                                    trailingIcon: "xmark",
                                    active: true,
                                    helpText: custom.path.replacingOccurrences(of: NSHomeDirectory(), with: "~")
                                ) {
                                    model.folder = nil
                                }
                            }

                            Button {
                                choosingFolder = true
                            } label: {
                                Image(systemName: "folder.badge.plus")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 4)
                            }
                            .buttonStyle(.borderless)
                            .help("別のフォルダに絞り込む")
                        }
                        .padding(.vertical, 1)
                    }

                    Button("変更…") { Windows.shared.showSettings() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .help("監視・検索対象フォルダを変更")
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 6)
            }

            // Filter & sort bar
            HStack(spacing: 10) {
                Picker("ファイルの種類", selection: $model.media) {
                    ForEach(SearchMedia.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()

                if model.includeFolders {
                    ScopeChip(
                        title: String(localized: "フォルダ含む"),
                        icon: "folder.fill",
                        trailingIcon: "xmark",
                        active: true,
                        helpText: String(localized: "検索結果にフォルダを含めるのを解除")
                    ) {
                        model.includeFolders = false
                    }
                }

                Spacer(minLength: 8)

                if !model.hits.isEmpty {
                    Text("\(model.hits.count)件")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }

                Picker("並び順", selection: $model.order) {
                    ForEach(SearchOrder.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 10)

            Divider()

            // Body
            if let m = model.message {
                VStack(spacing: 10) {
                    Image(systemName: "magnifyingglass").font(.largeTitle).foregroundStyle(.tertiary)
                    Text(m).foregroundStyle(.secondary)
                    Text("登録済みフォルダ外のファイルは検索対象に含まれません")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                    HStack(spacing: 8) {
                        Button("検索対象フォルダを変更…") { Windows.shared.showSettings() }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        if model.canContinueImages {
                            moreHitsButton
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                        }
                        if model.folder != nil {
                            Button("登録済みすべてで探す") { model.folder = nil }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.busy && model.hits.isEmpty {
                VStack(spacing: 10) {
                    ProgressView()
                    Text(model.stage ?? ((appState.searchModelLoading || !appState.searchModelLoaded)
                        ? String(localized: "AIモデルを準備して検索中…")
                        : String(localized: "検索中…")))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    Button("停止") { stopSearch() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.hits.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: "photo.on.rectangle.angled")
                        .font(.system(size: 36))
                        .foregroundStyle(.tertiary)
                    Text("自然な言葉で画像・動画・書類・音声を探せます（日本語 / English）")
                        .foregroundStyle(.secondary)
                    HStack(spacing: 8) {
                        ForEach(Self.sampleQueries, id: \.self) { q in
                            Button(q) {
                                model.query = q
                                Task { await model.search() }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 0) {
                    if model.busy {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(model.stage ?? String(localized: "検索中…"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Text("· ファイルを開くと検索を止めます")
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                            Spacer()
                            Button("停止") { stopSearch() }
                                .buttonStyle(.bordered)
                                .controlSize(.mini)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 7)
                        .background(NameliaTheme.accent.opacity(0.08))
                        Divider()
                    } else if !model.displayedHits.isEmpty && model.displayedHits.allSatisfy(\.isWeak) {
                        HStack(spacing: 8) {
                            Image(systemName: "info.circle.fill")
                                .foregroundStyle(NameliaTheme.gold)
                            Text("強い一致は見つかりませんでした — もしかしてこれらですか？（弱い一致）")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button("対象フォルダを変更…") { Windows.shared.showSettings() }
                                .buttonStyle(.bordered)
                                .controlSize(.mini)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .background(NameliaTheme.gold.opacity(0.12))
                        Divider()
                    }

                    HStack(spacing: 0) {
                        List(selection: $selection) {
                            ForEach(model.displayedHits) { hit in
                                HitRow(hit: hit).tag(hit.id)
                            }
                            if model.canShowMore {
                                moreHitsButton
                                    .frame(maxWidth: .infinity)
                                    .listRowSeparator(.hidden)
                            }
                        }
                        .contextMenu(forSelectionType: Hit.ID.self) { ids in
                            if let hit = model.hits.first(where: { ids.contains($0.id) }) {
                                if hit.isFolder {
                                    Button("Finderで開く") { open(hit) }
                                    Button("このフォルダ内で検索") {
                                        model.includeFolders = false
                                        model.folder = hit.url
                                    }
                                } else {
                                    Button("開く") { open(hit) }
                                    Button("Finderで表示") { reveal(hit) }
                                    if !hit.isExtra {
                                        Divider()
                                        Button("名前を付け直す…") { Windows.shared.showRename([hit.url]) }
                                        Button("元の名前に戻す") { model.restore(hit) }
                                    }
                                }
                            }
                        } primaryAction: { ids in
                            if let hit = model.hits.first(where: { ids.contains($0.id) }) { open(hit) }
                        }
                        // Inset, not an overlay: the list scrolls its last row (もっと見る) above the bar,
                        // and the bar stays out of the inspector.
                        .safeAreaInset(edge: .bottom, spacing: 0) {
                            if let cluster = clusteredFolder {
                                HStack(spacing: 10) {
                                    Image(systemName: "folder.fill")
                                        .foregroundStyle(NameliaTheme.gold)
                                    Text("\(cluster.url.lastPathComponent) に\(cluster.count)件集中")
                                        .font(.caption.weight(.medium))
                                        .lineLimit(1)
                                    Button("フォルダを含めて検索") {
                                        model.includeFolders = true
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .tint(NameliaTheme.accent)
                                    .controlSize(.small)
                                    Button("開く") {
                                        NSWorkspace.shared.open(cluster.url)
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 8)
                                .background(.ultraThinMaterial, in: Capsule())
                                .overlay(Capsule().stroke(Color.primary.opacity(0.12), lineWidth: 1))
                                .shadow(color: .black.opacity(0.20), radius: 10, y: 4)
                                .padding(.bottom, 14)
                            }
                        }

                        if let hit = selectedHit {
                            Divider()
                            HitInspector(
                                hit: hit,
                                open: { open(hit) },
                                reveal: { reveal(hit) },
                                rename: { Windows.shared.showRename([hit.url]) },
                                restore: { model.restore(hit) },
                                searchInFolder: hit.isFolder ? {
                                    model.includeFolders = false
                                    model.folder = hit.url
                                } : nil
                            )
                            .frame(width: 245)
                        }
                    }
                }
            }
            if let error = model.moreImagesError {
                Text(error).font(.caption).foregroundStyle(.secondary)
                    .padding(.horizontal, 16).padding(.bottom, 8)
            }
            let expansion = model.expansionSuggestion(alwaysIncludeOtherExtensions: appState.searchOtherExtensions)
            if !expansion.isEmpty {
                expansionButton(expansion)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
            }
        }
        .frame(minWidth: 640, minHeight: 420)
        .onAppear {
            focused = true
            appState.refresh()
        }
        .onChange(of: model.displayedHits) { _, visibleHits in
            if let sel = selection, visibleHits.contains(where: { $0.id == sel }) {
                return
            }
            selection = visibleHits.first?.id
        }
        .onChange(of: appState.showSearchFolders) { _, show in
            if !show && model.folder != nil {
                model.folder = nil
            }
        }
        .onChange(of: model.query) { _, _ in model.resetExpansionForNewQuery() }
        .onChange(of: model.folder) { _, _ in Task { await model.search() } }
        .onChange(of: model.media) { _, _ in Task { await model.changeMedia() } }
        .onChange(of: model.includeFolders) { _, _ in Task { await model.search() } }
        .onChange(of: appState.searchOtherExtensions) { _, _ in
            if !model.query.isEmpty { Task { await model.search() } }
        }
        .onKeyPress(.escape) {
            if !model.query.isEmpty {
                model.clear()
                selection = nil
                focused = true
                return .handled
            }
            return .ignored
        }
        .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { result in
            switch result {
            case .success(let url): model.folder = url
            case .failure(let error): model.message = error.localizedDescription
            }
        }
    }

    private func stopSearch() {
        let hadHits = !model.hits.isEmpty
        model.stop(keepHits: true)
        if !hadHits {
            model.message = String(localized: "検索を停止しました")
        }
    }

    private func open(_ hit: Hit) {
        model.opened(hit)
        NSWorkspace.shared.open(hit.url)
    }

    private func reveal(_ hit: Hit) {
        model.opened(hit)
        NSWorkspace.shared.activateFileViewerSelecting([hit.url])
    }
}

struct HitRow: View {
    let hit: Hit

    var body: some View {
        HStack(spacing: 12) {
            Thumbnail(url: hit.url, size: 44, kind: hit.kind)
            VStack(alignment: .leading, spacing: 2) {
                Text(hit.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                Text(hit.url.deletingLastPathComponent().path.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
                if let snippet = hit.snippet {
                    Text(snippet)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer()
            if hit.isWeak {
                WeakMatchBadge()
            }
            Text("\(Int((hit.score * 100).rounded()))%")
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
        .padding(.vertical, 3)
    }
}

private struct WeakMatchBadge: View {
    var body: some View {
        Text("弱い一致")
            .font(.caption2.weight(.medium))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Capsule().fill(NameliaTheme.gold.opacity(0.16)))
            .foregroundStyle(NameliaTheme.gold)
    }
}

private struct ScopeChip: View {
    let title: String
    var icon: String? = nil
    var trailingIcon: String? = nil
    let active: Bool
    var helpText: String? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if let icon {
                    Image(systemName: icon).font(.caption2)
                }
                Text(title).lineLimit(1)
                if let trailingIcon {
                    Image(systemName: trailingIcon).font(.caption2)
                }
            }
            .font(.caption.weight(active ? .semibold : .regular))
            .padding(.horizontal, 9)
            .padding(.vertical, 4)
            .background(Capsule().fill(active ? NameliaTheme.accent : Color.primary.opacity(0.08)))
            .foregroundStyle(active ? Color.white : Color.primary)
        }
        .buttonStyle(.plain)
        .help(helpText ?? title)
    }
}

private struct HitInspector: View {
    let hit: Hit
    let open: () -> Void
    let reveal: () -> Void
    let rename: () -> Void
    let restore: () -> Void
    var searchInFolder: (() -> Void)? = nil

    private var kindLabel: String {
        switch hit.kind {
        case "folder": String(localized: "フォルダ")
        case "image": String(localized: "画像")
        case "video": String(localized: "動画")
        case "document": String(localized: "書類")
        case "audio": String(localized: "音声")
        default: String(localized: "ファイル")
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Spacer()
                    Thumbnail(url: hit.url, size: 150, cornerRadius: 10, kind: hit.kind)
                    Spacer()
                }
                .padding(.top, 4)

                VStack(alignment: .leading, spacing: 4) {
                    Text(hit.url.lastPathComponent)
                        .font(.headline)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(hit.url.deletingLastPathComponent().path.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }

                if let snippet = hit.snippet {
                    Text(snippet)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                }

                HStack(spacing: 6) {
                    Text(kindLabel)
                        .font(.caption2.weight(.semibold))
                        .padding(.horizontal, 7).padding(.vertical, 2)
                        .background(Capsule().fill(NameliaTheme.accent.opacity(0.15)))
                        .foregroundStyle(NameliaTheme.accent)
                    if hit.isWeak {
                        WeakMatchBadge()
                    }
                    if let d = hit.date {
                        Text(d)
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Text("\(Int((hit.score * 100).rounded()))%")
                        .font(.caption.monospacedDigit().weight(.semibold))
                        .foregroundStyle(.secondary)
                }

                ProgressView(value: min(max(hit.score, 0), 1))
                    .tint(hit.isWeak ? NameliaTheme.gold : NameliaTheme.accent)

                Divider()

                VStack(spacing: 8) {
                    if let searchInFolder, hit.isFolder {
                        Button(action: open) {
                            Label("Finderで開く", systemImage: "folder")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(NameliaTheme.accent)

                        Button(action: searchInFolder) {
                            Label("このフォルダ内で検索", systemImage: "magnifyingglass")
                                .frame(maxWidth: .infinity)
                        }
                    } else {
                        Button(action: open) {
                            Label("開く", systemImage: "arrow.up.forward.square")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(NameliaTheme.accent)

                        Button(action: reveal) {
                            Label("Finderで表示", systemImage: "folder")
                                .frame(maxWidth: .infinity)
                        }

                        if !hit.isExtra {
                            HStack(spacing: 8) {
                                Button("名前を付け直す", action: rename)
                                    .frame(maxWidth: .infinity)
                                Button("元に戻す", action: restore)
                                    .frame(maxWidth: .infinity)
                            }
                        }
                    }
                }
            }
            .padding(14)
        }
        .background(Color.primary.opacity(0.025))
    }
}
