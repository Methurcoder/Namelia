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

    init(url: URL) { self.url = url }

    var finalName: String { useCustom ? custom.trimmingCharacters(in: .whitespaces) : choice }
}

@MainActor
final class RenameModel: ObservableObject {
    @Published var items: [RenameItem]
    @Published var applying = false
    var close: () -> Void = {}

    init(urls: [URL]) { items = urls.map(RenameItem.init) }

    var ready: Bool { !applying && items.contains { !$0.loading && !$0.finalName.isEmpty && $0.result == nil } }

    func load() async {
        await withTaskGroup(of: Void.self) { group in
            for item in items {
                group.addTask { await self.propose(item) }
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
        for item in items where item.result == nil && !item.finalName.isEmpty {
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
        if items.allSatisfy({ $0.result != nil }) {
            try? await Task.sleep(nanoseconds: 600_000_000)
            close()
        }
    }
}

struct RenameView: View {
    @ObservedObject var model: RenameModel

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(spacing: 14) {
                    ForEach(model.items) { item in
                        RenameRow(item: item)
                        if item.id != model.items.last?.id { Divider() }
                    }
                }
                .padding(18)
            }
            Divider()
            HStack {
                Text("AI の候補から選ぶか、自分で入力できます。あとから「元の名前に戻す」で取り消せます。")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("キャンセル") { model.close() }.keyboardShortcut(.cancelAction)
                Button("名前を変更") { Task { await model.apply() } }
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

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            Thumbnail(url: item.url, size: 84)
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
    }
}
