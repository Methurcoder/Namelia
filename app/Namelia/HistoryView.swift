import SwiftUI
import AppKit

struct HistoryEntry: Decodable, Identifiable, Equatable {
    let id: Int64
    let action: String
    let from: String?
    let to: String?
    let dir: String?
    let current: String
    let exists: Bool
    let ts: Int64
    let undone: Bool
}

@MainActor
final class HistoryModel: ObservableObject {
    @Published var entries: [HistoryEntry] = []
    @Published var loading = true
    @Published var error: String?
    @Published var working: Int64?
    @Published var filterText = ""
    @Published var onlyRestorable = false

    var filteredEntries: [HistoryEntry] {
        let q = filterText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return entries.filter { e in
            if onlyRestorable && (e.undone || !e.exists) { return false }
            if q.isEmpty { return true }
            return (e.from ?? "").lowercased().contains(q)
                || (e.to ?? "").lowercased().contains(q)
                || (e.dir ?? "").lowercased().contains(q)
        }
    }

    func load() async {
        do {
            entries = try await Engine.shared.json([HistoryEntry].self, ["history", "--json", "-n", "500"])
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        loading = false
    }

    func restore(_ e: HistoryEntry) async {
        working = e.id
        do {
            _ = try await Engine.shared.run(["restore", "--id", String(e.id)])
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
        working = nil
        await load()
        AppState.shared.refresh()
    }

    /// Entries made to the same file after this one are undone together with it.
    func laterChanges(after e: HistoryEntry) -> Int {
        let key = e.current
        return entries.filter { $0.id > e.id && !$0.undone && $0.current == key }.count
    }
}

struct HistoryView: View {
    @ObservedObject var model: HistoryModel

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 10) {
                HStack(alignment: .firstTextBaseline) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("変更の履歴").font(.title3.bold())
                        Text("Nameliaが変えた名前や形式は、すべてここから元に戻せます。ファイルを上書きすることはありません。")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button { Task { await model.load() } } label: { Image(systemName: "arrow.clockwise") }
                        .help("再読み込み")
                }
                HStack(spacing: 10) {
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass").foregroundStyle(.secondary).font(.caption)
                        TextField("履歴を絞り込み…", text: $model.filterText)
                            .textFieldStyle(.plain)
                        if !model.filterText.isEmpty {
                            Button { model.filterText = "" } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary).font(.caption)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 8).padding(.vertical, 5)
                    .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.06)))
                    Toggle("復元可能のみ", isOn: $model.onlyRestorable)
                        .toggleStyle(.checkbox)
                }
            }
            .padding(16)
            Divider()
            if model.loading {
                Spacer(); ProgressView(); Spacer()
            } else if model.filteredEntries.isEmpty {
                Spacer()
                VStack(spacing: 8) {
                    Image(systemName: "clock.arrow.circlepath").font(.largeTitle).foregroundStyle(.secondary)
                    Text(model.entries.isEmpty ? String(localized: "まだ変更はありません") : String(localized: "条件に一致する履歴はありません"))
                        .foregroundStyle(.secondary)
                }
                Spacer()
            } else {
                List(model.filteredEntries) { e in
                    HistoryRow(entry: e, model: model)
                }
                .listStyle(.inset)
            }
            if let e = model.error {
                Divider()
                Text(e).font(.caption).foregroundStyle(.red).padding(8)
            }
        }
        .frame(minWidth: 560, minHeight: 380)
        .task { await model.load() }
    }
}

private struct HistoryRow: View {
    let entry: HistoryEntry
    @ObservedObject var model: HistoryModel

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: entry.action == "convert" ? "arrow.triangle.2.circlepath" : "pencil")
                .foregroundStyle(entry.undone ? Color.secondary : NameliaTheme.accent)
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(entry.from ?? "?").foregroundStyle(.secondary).strikethrough(!entry.undone)
                        .lineLimit(1).truncationMode(.middle)
                    Image(systemName: "arrow.right").font(.caption).foregroundStyle(.secondary)
                    Text(entry.to ?? "?").fontWeight(entry.undone ? .regular : .medium)
                        .strikethrough(entry.undone)
                        .lineLimit(1).truncationMode(.middle)
                }
                HStack(spacing: 6) {
                    Text(entry.action == "convert" ? String(localized: "形式変換") : String(localized: "名前変更"))
                        .font(.caption2.weight(.medium))
                        .padding(.horizontal, 6).padding(.vertical, 1)
                        .background(Capsule().fill(Color.primary.opacity(0.07)))
                    Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
            }
            Spacer(minLength: 8)
            if entry.undone {
                Text("元に戻しました").font(.caption).foregroundStyle(.secondary)
            } else if model.working == entry.id {
                ProgressView().controlSize(.small)
            } else {
                if entry.exists {
                    Button { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: entry.current)]) } label: {
                        Image(systemName: "folder")
                    }
                    .buttonStyle(.borderless)
                    .help("Finderで表示")
                }
                Button("元に戻す") { Task { await model.restore(entry) } }
                    .disabled(!entry.exists || model.working != nil)
                    .help(model.laterChanges(after: entry) > 0
                        ? String(localized: "このあとの変更もまとめて元に戻します")
                        : String(localized: "この変更の前の名前に戻します"))
            }
        }
        .padding(.vertical, 4)
        .opacity(entry.undone ? 0.6 : 1)
    }

    private var subtitle: String {
        let date = Date(timeIntervalSince1970: TimeInterval(entry.ts))
        let f = RelativeDateTimeFormatter()
        f.locale = Locale(identifier: "ja_JP")
        let when = f.localizedString(for: date, relativeTo: Date())
        let dir = (entry.dir ?? "").replacingOccurrences(of: NSHomeDirectory(), with: "~")
        return "\(when) · \(dir)"
    }
}
