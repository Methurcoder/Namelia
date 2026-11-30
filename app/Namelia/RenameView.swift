import SwiftUI
import AppKit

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

    init(url: URL) { self.url = url }

    var finalName: String { useCustom ? custom.trimmingCharacters(in: .whitespaces) : choice }
}

@MainActor
final class RenameModel: ObservableObject {
    @Published var items: [RenameItem]
    @Published var applying = false
    /// Bulk dry run of a folder: every file gets a checkbox and only checked ones are renamed.
    let selectable: Bool
    var close: () -> Void = {}

    init(urls: [URL], selectable: Bool = false) {
        items = urls.map(RenameItem.init)
        self.selectable = selectable
    }

    private var pending: [RenameItem] { items.filter { $0.include && $0.result == nil && !$0.loading && !$0.finalName.isEmpty } }
    var ready: Bool { !applying && !pending.isEmpty }
    var checkedCount: Int { items.filter { $0.include && $0.result == nil }.count }
    var analyzedCount: Int { items.filter { !$0.loading }.count }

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
            while await group.next() != nil {
                if next < items.count {
                    let item = items[next]; next += 1
                    group.addTask { await self.propose(item) }
                }
            }
        }
    }

    private func propose(_ item: RenameItem) async {
        do {
            let r = try await Engine.shared.json([NameProposal].self, ["name", "--json", item.url.path])
            if let p = r.first {
                if let e = p.error { item.error = e }
                item.options = p.options ?? (p.name.map { [$0] } ?? [])
                item.choice = item.options.first ?? ""
                item.custom = (item.choice as NSString).deletingPathExtension
            }
        } catch {
            item.error = error.localizedDescription
        }
        item.loading = false
        objectWillChange.send()
    }

    func apply() async {
        applying = true
        for item in pending {
            do {
                let out = try await Engine.shared.run(["rename", item.url.path, "--to", item.finalName])
                item.result = URL(fileURLWithPath: String(decoding: out, as: UTF8.self)
                    .trimmingCharacters(in: .whitespacesAndNewlines)).lastPathComponent
            } catch {
                item.error = error.localizedDescription
            }
        }
        applying = false
        objectWillChange.send()
        if items.allSatisfy({ $0.result != nil || !$0.include }) {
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
                HStack {
                    Text("名前の付け方を確認して、変えたいものだけチェックしてください。")
                        .font(.callout)
                    Spacer()
                    Button("すべて選択") { model.setAll(true) }.buttonStyle(.link)
                    Button("すべて解除") { model.setAll(false) }.buttonStyle(.link)
                }
                .padding(.horizontal, 18).padding(.vertical, 10)
                Divider()
            }
            ScrollView {
                VStack(spacing: 14) {
                    ForEach(model.items) { item in
                        RenameRow(item: item, selectable: model.selectable, onToggle: { model.objectWillChange.send() })
                        if item.id != model.items.last?.id { Divider() }
                    }
                }
                .padding(18)
            }
            Divider()
            HStack {
                if model.selectable && model.analyzedCount < model.items.count {
                    ProgressView(value: Double(model.analyzedCount), total: Double(model.items.count))
                        .frame(width: 120)
                    Text("\(model.analyzedCount) / \(model.items.count) 件を解析").font(.caption).foregroundStyle(.secondary)
                } else {
                    Text("AI の候補から選ぶか、自分で入力できます。あとから「変更の履歴」で取り消せます。")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("キャンセル") { model.close() }.keyboardShortcut(.cancelAction)
                Button(model.selectable ? "\(model.checkedCount)件の名前を変更" : "名前を変更") { Task { await model.apply() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!model.ready)
            }
            .padding(14)
        }
        .frame(minWidth: 520, minHeight: 240)
    }
}

struct RenameRow: View {
    @ObservedObject var item: RenameItem
    var selectable = false
    var onToggle: () -> Void = {}

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            if selectable && item.result == nil {
                Toggle("", isOn: Binding(get: { item.include }, set: { item.include = $0; onToggle() }))
                    .toggleStyle(.checkbox).labelsHidden()
                    .padding(.top, 30)
            }
            Thumbnail(url: item.url, size: selectable ? 64 : 84)
            VStack(alignment: .leading, spacing: 8) {
                Text(item.url.lastPathComponent).font(.headline).lineLimit(1).truncationMode(.middle)
                if item.loading {
                    HStack { ProgressView().controlSize(.small); Text("解析中…").foregroundStyle(.secondary) }
                } else if let r = item.result {
                    Label(r, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                } else {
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
                            .onAppear { item.useCustom = true }
                    }
                    if let e = item.error {
                        Text(e).font(.caption).foregroundStyle(.red).lineLimit(3)
                    }
                }
            }
            Spacer(minLength: 0)
        }
        .opacity(selectable && !item.include && item.result == nil ? 0.45 : 1)
    }
}
