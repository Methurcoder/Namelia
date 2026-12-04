import SwiftUI
import AppKit
import Combine

@MainActor
final class RenameItem: ObservableObject, Identifiable {
    let id = UUID()
    let url: URL
    @Published var options: [String] = []
    @Published var choice = ""
    @Published var custom = ""
    @Published var useCustom = false
    @Published var loading = true
    @Published var error: String?
    @Published var result: String?
    @Published var include = true
    @Published var expanded: Bool

    init(url: URL, expanded: Bool = true) {
        self.url = url
        self.expanded = expanded
    }

    var finalName: String { (useCustom || options.isEmpty) ? custom.trimmingCharacters(in: .whitespaces) : choice }
}

@MainActor
final class RenameModel: ObservableObject {
    let items: [RenameItem]
    @Published var applying = false
    @Published var appliedCount = 0
    /// Bulk dry run of a folder: every file gets a checkbox and only checked ones are renamed.
    let selectable: Bool
    var close: () -> Void = {}
    private var itemChanges: AnyCancellable?

    init(urls: [URL], selectable: Bool = false) {
        items = urls.map { RenameItem(url: $0, expanded: !selectable) }
        self.selectable = selectable
        itemChanges = Publishers.MergeMany(items.map(\.objectWillChange)).sink { [weak self] in
            self?.objectWillChange.send()
        }
    }

    private var pending: [RenameItem] { items.filter { $0.include && $0.result == nil && !$0.loading && !$0.finalName.isEmpty } }
    var ready: Bool { !applying && !pending.isEmpty }
    var checkedCount: Int { items.filter { $0.include && $0.result == nil }.count }
    var analyzedCount: Int { items.filter { !$0.loading }.count }
    var finishedBatch: Bool { selectable && !applying && appliedCount > 0 && pending.isEmpty }

    func setAll(_ on: Bool) {
        for item in items where item.result == nil { item.include = on }
        objectWillChange.send()
    }

    func load() async {
        // A few at a time: the model runs locally, and a large folder should not start
        // dozens of analyses at once.
        await withTaskGroup(of: Void.self) { group in
            var next = 0
            let width = min(2, items.count)
            for _ in 0..<width {
                let item = items[next]; next += 1
                group.addTask { await self.propose(item) }
            }
            while await group.next() != nil && !Task.isCancelled {
                if next < items.count {
                    let item = items[next]; next += 1
                    group.addTask { await self.propose(item) }
                }
            }
        }
    }

    private func propose(_ item: RenameItem) async {
        guard !Task.isCancelled else { return }
        let cancel = SearchCancellation()
        do {
            let r = try await withTaskCancellationHandler {
                try await Engine.shared.json([NameProposal].self, ["name", "--json", item.url.path], cancel: cancel)
            } onCancel: {
                cancel.cancel()
            }
            if let p = r.first {
                if let e = p.error { item.error = e }
                item.options = p.options ?? (p.name.map { [$0] } ?? [])
                item.choice = item.options.first ?? ""
                item.custom = (item.choice as NSString).deletingPathExtension
            }
        } catch is CancellationError {
            return
        } catch {
            item.error = error.localizedDescription
        }
        item.loading = false
    }

    func apply() async {
        applying = true
        for item in pending {
            do {
                let out = try await Engine.shared.run(["rename", item.url.path, "--to", item.finalName])
                item.result = URL(fileURLWithPath: String(decoding: out, as: UTF8.self)
                    .trimmingCharacters(in: .whitespacesAndNewlines)).lastPathComponent
                appliedCount += 1
            } catch {
                item.error = error.localizedDescription
            }
        }
        applying = false
        objectWillChange.send()
        if !selectable && items.allSatisfy({ $0.result != nil || !$0.include }) {
            try? await Task.sleep(nanoseconds: 600_000_000)
            close()
        }
    }
}

struct RenameView: View {
    @ObservedObject var model: RenameModel

    var body: some View {
        VStack(spacing: 0) {
            if model.selectable {
                HStack(spacing: 10) {
                    Text("変更前と提案名を確認して、変えたいものだけチェックしてください。")
                        .font(.callout)
                    Spacer()
                    Text("選択中: \(model.checkedCount) / \(model.items.count)件")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                    Button("すべて選択") { model.setAll(true) }.buttonStyle(.link)
                    Button("すべて解除") { model.setAll(false) }.buttonStyle(.link)
                }
                .padding(.horizontal, 18).padding(.vertical, 10)
                Divider()
            }

            if model.finishedBatch {
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(NameliaTheme.ok)
                    Text("\(model.appliedCount)件の名前を変更しました。履歴からいつでも元に戻せます。")
                        .font(.callout)
                    Spacer()
                    Button("変更の履歴を見る") { Windows.shared.showHistory() }
                }
                .padding(.horizontal, 18).padding(.vertical, 10)
                .background(NameliaTheme.ok.opacity(0.10))
                Divider()
            }

            ScrollView {
                VStack(spacing: 10) {
                    ForEach(model.items) { item in
                        RenameRow(item: item, selectable: model.selectable, onToggle: { model.objectWillChange.send() })
                    }
                }
                .padding(16)
            }

            Divider()
            HStack {
                if model.selectable && model.analyzedCount < model.items.count {
                    ProgressView(value: Double(model.analyzedCount), total: Double(model.items.count))
                        .frame(width: 120)
                        .tint(NameliaTheme.accent)
                    Text("\(model.analyzedCount) / \(model.items.count) 件を解析").font(.caption).foregroundStyle(.secondary)
                } else {
                    Text("AI の候補から選ぶか、自分で入力できます。あとから「変更の履歴」で取り消せます。")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(model.finishedBatch ? String(localized: "閉じる") : String(localized: "キャンセル")) { model.close() }
                    .keyboardShortcut(.cancelAction)
                if !model.finishedBatch {
                    Button(model.selectable ? String(localized: "\(model.checkedCount)件の名前を変更") : String(localized: "名前を変更")) { Task { await model.apply() } }
                        .buttonStyle(.borderedProminent)
                        .tint(NameliaTheme.accent)
                        .keyboardShortcut(.defaultAction)
                        .disabled(!model.ready)
                }
            }
            .padding(14)
        }
        .frame(minWidth: 540, minHeight: 280)
    }
}

struct RenameRow: View {
    @ObservedObject var item: RenameItem
    var selectable = false
    var onToggle: () -> Void = {}
    @State private var showPreview = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 12) {
                if selectable && item.result == nil {
                    Toggle("", isOn: Binding(get: { item.include }, set: { item.include = $0; onToggle() }))
                        .toggleStyle(.checkbox)
                        .labelsHidden()
                }
                Button {
                    showPreview.toggle()
                } label: {
                    Thumbnail(url: item.url, size: selectable ? 48 : 74)
                }
                .buttonStyle(.plain)
                .help("クリックしてプレビュー")
                .popover(isPresented: $showPreview, arrowEdge: .leading) {
                    VStack(spacing: 8) {
                        Thumbnail(url: item.url, size: 240, cornerRadius: 10)
                        Text(item.url.lastPathComponent)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: 240)
                    }
                    .padding(12)
                }

                VStack(alignment: .leading, spacing: 4) {
                    if selectable {
                        // Compact Diff row
                        Text(item.url.lastPathComponent)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .strikethrough(item.include && item.result == nil)
                            .lineLimit(1).truncationMode(.middle)
                        if item.loading {
                            HStack(spacing: 6) {
                                ProgressView().controlSize(.small)
                                Text("解析中…").font(.callout).foregroundStyle(.secondary)
                            }
                        } else if let r = item.result {
                            Label(r, systemImage: "checkmark.circle.fill")
                                .font(.callout.weight(.medium))
                                .foregroundStyle(NameliaTheme.ok)
                        } else if !item.finalName.isEmpty {
                            HStack(spacing: 5) {
                                Image(systemName: "arrow.right")
                                    .font(.caption)
                                    .foregroundStyle(NameliaTheme.accent)
                                Text(item.finalName)
                                    .font(.headline)
                                    .lineLimit(1).truncationMode(.middle)
                            }
                        }
                    } else {
                        Text(item.url.lastPathComponent)
                            .font(.headline)
                            .lineLimit(1).truncationMode(.middle)
                    }
                }

                Spacer(minLength: 8)

                if selectable && !item.loading && item.result == nil {
                    Button {
                        withAnimation(.easeInOut(duration: 0.15)) { item.expanded.toggle() }
                    } label: {
                        Label(item.expanded ? String(localized: "閉じる") : String(localized: "候補を変更"), systemImage: item.expanded ? "chevron.up" : "chevron.down")
                            .font(.caption)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }

            if (!selectable || item.expanded) && item.result == nil && !item.loading {
                VStack(alignment: .leading, spacing: 8) {
                    if !item.options.isEmpty {
                        Picker("", selection: Binding(
                            get: { item.useCustom ? "__custom__" : item.choice },
                            set: { v in
                                if v == "__custom__" { item.useCustom = true } else { item.useCustom = false; item.choice = v }
                            })) {
                            ForEach(item.options, id: \.self) { Text($0).tag($0) }
                            Text("自分で入力").tag("__custom__")
                        }
                        .pickerStyle(.radioGroup)
                        .labelsHidden()
                    }
                    if item.useCustom || item.options.isEmpty {
                        TextField("新しい名前（拡張子は自動）", text: $item.custom)
                            .textFieldStyle(.roundedBorder)
                            .onAppear { if item.options.isEmpty { item.useCustom = true } }
                    }
                    if let e = item.error {
                        Text(e).font(.caption).foregroundStyle(.red).lineLimit(3)
                    }
                }
                .padding(.leading, selectable ? 78 : 86)
            } else if !selectable && item.loading {
                HStack { ProgressView().controlSize(.small); Text("解析中…").foregroundStyle(.secondary) }
                    .padding(.leading, 86)
            } else if !selectable, let r = item.result {
                Label(r, systemImage: "checkmark.circle.fill").foregroundStyle(NameliaTheme.ok)
                    .padding(.leading, 86)
            } else if let e = item.error {
                Text(e).font(.caption).foregroundStyle(.red).lineLimit(3)
                    .padding(.leading, selectable ? 78 : 86)
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10).fill(Color.primary.opacity(0.035)))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.primary.opacity(0.08)))
        .opacity(selectable && !item.include && item.result == nil ? 0.45 : 1)
    }
}
