import SwiftUI
import AppKit
import UniformTypeIdentifiers

enum SearchMedia: String, CaseIterable {
    case all, image, video, document, audio

    var label: String {
        switch self {
        case .all: "すべての種類"
        case .image: "画像のみ"
        case .video: "動画のみ"
        case .document: "書類のみ"
        case .audio: "音声のみ"
        }
    }
}

enum SearchOrder: String, CaseIterable {
    case relevance, nameAscending, nameDescending

    var label: String {
        switch self {
        case .relevance: "関連度順"
        case .nameAscending: "名前順（昇順）"
        case .nameDescending: "名前順（降順）"
        }
    }
}

@MainActor
final class SearchModel: ObservableObject {
    @Published var query = ""
    @Published var folder: URL?
    @Published var media = SearchMedia.all
    @Published var order = SearchOrder.relevance
    @Published private(set) var hits: [Hit] = []
    @Published private(set) var busy = false
    @Published var message: String?
    private var requestID = UUID()
    private var submittedQuery = ""

    var displayedHits: [Hit] {
        guard order != .relevance else { return hits }
        return hits.sorted { a, b in
            let byName = a.url.lastPathComponent.localizedStandardCompare(b.url.lastPathComponent)
            if byName == .orderedSame { return a.path < b.path }
            return byName == (order == .nameAscending ? .orderedAscending : .orderedDescending)
        }
    }

    func search() async {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = UUID()
        requestID = id
        hits = []
        message = nil
        busy = !q.isEmpty
        guard busy else { return }

        var args = ["search", "--json", "-n", "30"]
        if let folder { args += ["--folder", folder.path] }
        if media != .all { args += ["--media", media.rawValue] }
        args += ["--", q]
        do {
            let results = try await Engine.shared.json([Hit].self, args)
            guard requestID == id else { return }
            hits = results
            submittedQuery = q
            if hits.isEmpty { message = "この範囲で「\(q)」に一致するファイルはありません" }
        } catch {
            guard requestID == id else { return }
            message = error.localizedDescription
        }
        busy = false
    }

    func opened(_ hit: Hit) {
        var args = ["opened", "--query", submittedQuery, "--path", hit.path]
        if order == .relevance {
            for h in hits { args += ["--shown", h.path] }
        }
        Task { try? await Engine.shared.run(args) }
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
    @State private var selection: Hit.ID?
    @FocusState private var focused: Bool
    @State private var choosingFolder = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).font(.title2)
                TextField("例：Amazonの請求書、海の写真、先週の会議メモ", text: $model.query)
                    .textFieldStyle(.plain)
                    .font(.title2)
                    .focused($focused)
                    .onSubmit { Task { await model.search() } }
                if model.busy { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 16)
            .padding(.top, 30)
            .padding(.bottom, 12)
            HStack(spacing: 10) {
                Menu {
                    Button("すべてのフォルダ") { model.folder = nil }
                    Button("フォルダを選択…") { choosingFolder = true }
                } label: {
                    Label(model.folder?.lastPathComponent ?? "すべてのフォルダ", systemImage: "folder")
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .help(model.folder?.path ?? "検索するフォルダを選択")
                .frame(maxWidth: 190, alignment: .leading)
                Picker("ファイルの種類", selection: $model.media) {
                    ForEach(SearchMedia.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
                Spacer(minLength: 8)
                Picker("並び順", selection: $model.order) {
                    ForEach(SearchOrder.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                .labelsHidden()
                .fixedSize()
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 10)
            Divider()
            if let m = model.message {
                Text(m).foregroundStyle(.secondary).padding()
                Spacer()
            } else if model.busy {
                Spacer()
            } else if model.hits.isEmpty {
                VStack(spacing: 6) {
                    Image(systemName: "photo.on.rectangle.angled").font(.largeTitle).foregroundStyle(.tertiary)
                    Text("自然な言葉で画像・動画を探せます（日本語 / English）").foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(model.displayedHits, selection: $selection) { hit in
                    HitRow(hit: hit)
                }
                .contextMenu(forSelectionType: Hit.ID.self) { ids in
                    if let hit = model.hits.first(where: { ids.contains($0.id) }) {
                        Button("開く") { open(hit) }
                        Button("Finderで表示") { reveal(hit) }
                        Divider()
                        Button("名前を付け直す…") { Windows.shared.showRename([hit.url]) }
                        Button("元の名前に戻す") { model.restore(hit) }
                    }
                } primaryAction: { ids in
                    if let hit = model.hits.first(where: { ids.contains($0.id) }) { open(hit) }
                }
            }
        }
        .frame(minWidth: 520, minHeight: 360)
        .onAppear { focused = true }
        .onChange(of: model.folder) { _, _ in Task { await model.search() } }
        .onChange(of: model.media) { _, _ in Task { await model.search() } }
        .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { result in
            switch result {
            case .success(let url): model.folder = url
            case .failure(let error): model.message = error.localizedDescription
            }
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
            Thumbnail(url: hit.url, size: 44)
            VStack(alignment: .leading, spacing: 2) {
                Text(hit.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                Text(hit.url.deletingLastPathComponent().path.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
            }
            Spacer()
            Text("\(Int((hit.score * 100).rounded()))%")
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
        .padding(.vertical, 3)
    }
}
