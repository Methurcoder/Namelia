import SwiftUI
import AppKit
import UniformTypeIdentifiers

struct GuideView: View {
    @ObservedObject var state: AppState
    let chooseFiles: () -> Void
    let tidy: () -> Void
    let search: () -> Void
    let history: () -> Void
    let settings: () -> Void
    let dropURLs: ([URL]) -> Void

    @State private var recent: [HistoryEntry] = []
    @State private var dropTargeted = false
    @State private var guideExpanded = false
    @State private var guideHovered = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                // Header
                HStack(spacing: 12) {
                    Image(nsImage: NSApp.applicationIconImage)
                        .resizable()
                        .frame(width: 44, height: 44)
                        .clipShape(RoundedRectangle(cornerRadius: 10))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Namelia")
                            .font(.title2.bold())
                        Text("画像・動画・書類・音声に、完全ローカルで名前を付ける")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button {
                        state.setPaused(!state.paused)
                    } label: {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(state.paused ? Color.orange : NameliaTheme.ok)
                                .frame(width: 8, height: 8)
                            Text(state.paused ? String(localized: "一時停止中") : String(localized: "監視中 · \(state.modelLabel)"))
                                .font(.caption.weight(.medium))
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(Capsule().fill(Color.primary.opacity(0.06)))
                    }
                    .buttonStyle(.plain)
                    .help(state.paused ? String(localized: "クリックして自動監視を再開") : String(localized: "クリックして自動監視を一時停止"))
                }

                // Hero Drop Zone + Primary Actions
                VStack(alignment: .leading, spacing: 12) {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: "sparkles")
                            .font(.title3)
                            .foregroundStyle(NameliaTheme.accent)
                            .padding(.top, 2)
                        VStack(alignment: .leading, spacing: 4) {
                            Text("まずは、散らかったフォルダから")
                                .font(.headline)
                            Text("「IMG_1234」「スクリーンショット…」などのファイルを一覧で提案します。チェックした分だけ変更され、いつでも履歴から戻せます。ここにファイルやフォルダをドロップしても始められます。")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }

                    HStack(spacing: 10) {
                        Button(action: tidy) {
                            Label("フォルダを整理してみる…", systemImage: "wand.and.stars")
                                .padding(.horizontal, 6)
                        }
                        .controlSize(.large)
                        .buttonStyle(.borderedProminent)
                        .tint(NameliaTheme.accent)
                        .keyboardShortcut(.defaultAction)

                        Button(action: chooseFiles) {
                            Label("ファイルを選ぶ…", systemImage: "doc.badge.plus")
                        }
                        .controlSize(.large)

                        Spacer()
                    }
                }
                .padding(16)
                .background(
                    RoundedRectangle(cornerRadius: 12)
                        .fill(dropTargeted ? NameliaTheme.accent.opacity(0.08) : Color.primary.opacity(0.04))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .strokeBorder(
                            dropTargeted ? NameliaTheme.accent : Color.primary.opacity(0.10),
                            style: StrokeStyle(lineWidth: dropTargeted ? 2 : 1, dash: dropTargeted ? [6, 4] : [])
                        )
                )
                .onDrop(of: [.fileURL], isTargeted: $dropTargeted) { providers in
                    loadDroppedURLs(providers)
                }

                // Recent renames (quick undo)
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Label("最近の変更", systemImage: "clock.arrow.circlepath")
                            .font(.headline)
                        Spacer()
                        Button("すべて見る →", action: history)
                            .buttonStyle(.link)
                            .font(.callout)
                    }
                    if recent.isEmpty {
                        Text("まだ変更の履歴はありません。フォルダ整理や自動命名を使うとここに表示されます。")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .padding(.vertical, 4)
                    } else {
                        VStack(spacing: 8) {
                            ForEach(recent) { e in
                                HStack(spacing: 10) {
                                    Image(systemName: e.action == "convert" ? "arrow.triangle.2.circlepath" : "pencil")
                                        .foregroundStyle(NameliaTheme.accent)
                                        .frame(width: 16)
                                    VStack(alignment: .leading, spacing: 2) {
                                        HStack(spacing: 5) {
                                            Text(e.from ?? "?")
                                                .foregroundStyle(.secondary)
                                                .strikethrough()
                                                .lineLimit(1).truncationMode(.middle)
                                            Image(systemName: "arrow.right")
                                                .font(.caption2).foregroundStyle(.secondary)
                                            Text(e.to ?? "?")
                                                .fontWeight(.medium)
                                                .lineLimit(1).truncationMode(.middle)
                                        }
                                        .font(.callout)
                                        Text((e.dir ?? "").replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1).truncationMode(.middle)
                                    }
                                    Spacer()
                                    Button("元に戻す") {
                                        Task {
                                            _ = try? await Engine.shared.run(["restore", "--id", String(e.id)])
                                            await loadRecent()
                                        }
                                    }
                                    .controlSize(.small)
                                    .disabled(!e.exists)
                                }
                                if e.id != recent.last?.id { Divider() }
                            }
                        }
                    }
                }
                .padding(14)
                .background(RoundedRectangle(cornerRadius: 12).fill(Color.primary.opacity(0.035)))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.primary.opacity(0.08)))

                VStack(alignment: .leading, spacing: 0) {
                    Button {
                        guideExpanded.toggle()
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: guideExpanded ? "chevron.down" : "chevron.right")
                                .font(.caption.weight(.semibold))
                                .frame(width: 8)
                            Label("使い方のヒント", systemImage: "questionmark.circle")
                                .font(.headline)
                        }
                        .foregroundStyle(Color.primary.opacity(guideHovered ? 0.74 : 1))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 7)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .onHover { guideHovered = $0 }
                    .accessibilityLabel("使い方のヒント")
                    .accessibilityValue(guideExpanded ? Text("展開済み") : Text("折りたたみ"))
                    .padding(.leading, 6)
                    .padding(.vertical, 7)

                    if guideExpanded {
                        VStack(alignment: .leading, spacing: 10) {
                            tipRow(icon: "menubar.rectangle", title: "メニューバー",
                                   body: "画面上部のアイコンから検索・フォルダ整理・一時停止・設定をすぐに開けます。新しく保存された画像・動画・書類・音声には自動で名前が付きます。")
                            tipRow(icon: "cursorarrow.click.2", title: "Finder 右クリック",
                                   body: "ファイルを右クリックして「Nameliaで名前を付ける…」「Nameliaで元の名前に戻す」が使えます。")
                            tipRow(icon: "clock", title: "最初の検索・解析",
                                   body: "初回はAIモデルや文字認識の準備に少し時間がかかります。続けて使うと速くなります。")
                        }
                        .padding(.horizontal, 14)
                        .padding(.bottom, 14)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 12).fill(Color.primary.opacity(0.035)))
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .strokeBorder(Color.primary.opacity(0.08))
                        .allowsHitTesting(false)
                )

                Divider()

                // Quick actions
                HStack(spacing: 10) {
                    Button { search() } label: { Label("検索…", systemImage: "magnifyingglass") }
                    Button { history() } label: { Label("変更の履歴…", systemImage: "clock.arrow.circlepath") }
                    Spacer()
                    Button { settings() } label: { Label("設定…", systemImage: "gearshape") }
                }
            }
            .padding(22)
        }
        .frame(minWidth: 520, minHeight: 480)
        .task { await loadRecent() }
    }

    private func tipRow(icon: String, title: LocalizedStringKey, body: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon)
                .foregroundStyle(.secondary)
                .frame(width: 18)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.subheadline.bold())
                Text(body).font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func loadRecent() async {
        if let list = try? await Engine.shared.json([HistoryEntry].self, ["history", "--json", "-n", "12"]) {
            recent = Array(list.filter { !$0.undone }.prefix(3))
        }
    }

    private func loadDroppedURLs(_ providers: [NSItemProvider]) -> Bool {
        let valid = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
        guard !valid.isEmpty else { return false }
        Task {
            var urls: [URL] = []
            for p in valid {
                if let url = await loadFileURL(from: p) {
                    urls.append(url)
                }
            }
            if !urls.isEmpty {
                await MainActor.run { dropURLs(urls) }
            }
        }
        return true
    }

    private func loadFileURL(from provider: NSItemProvider) async -> URL? {
        await withCheckedContinuation { cont in
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                if let data = item as? Data, let url = URL(dataRepresentation: data, relativeTo: nil) {
                    cont.resume(returning: url)
                } else if let url = item as? URL {
                    cont.resume(returning: url)
                } else {
                    cont.resume(returning: nil)
                }
            }
        }
    }
}
