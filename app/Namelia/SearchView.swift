import SwiftUI
import AppKit

@MainActor
final class SearchModel: ObservableObject {
    @Published var query = ""
    @Published var hits: [Hit] = []
    @Published var busy = false
    @Published var message: String?

    func search() async {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            hits = try await Engine.shared.json([Hit].self, ["search", "--json", "-n", "30", q])
            if hits.isEmpty { message = "「\(q)」に一致するファイルはありません" }
        } catch {
            hits = []
            message = error.localizedDescription
        }
    }

    func opened(_ hit: Hit) {
        let shown = hits.map(\.path)
        var args = ["opened", "--query", query, "--path", hit.path]
        for s in shown { args += ["--shown", s] }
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
            Divider()
            if let m = model.message {
                Text(m).foregroundStyle(.secondary).padding()
                Spacer()
            } else if model.hits.isEmpty {
                VStack(spacing: 6) {
                    Image(systemName: "photo.on.rectangle.angled").font(.largeTitle).foregroundStyle(.tertiary)
                    Text("自然な言葉で画像・動画を探せます（日本語 / English）").foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(model.hits, selection: $selection) { hit in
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
