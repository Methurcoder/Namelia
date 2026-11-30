import AppIntents
import UniformTypeIdentifiers

/// Spotlight / Shortcuts / Siri: 「Nameliaで検索」 with the query typed right in Spotlight.
struct SearchFilesIntent: AppIntent {
    static let title: LocalizedStringResource = "Nameliaで検索"
    static let description = IntentDescription("画像・動画・書類・音声を自然な言葉で検索します。")
    static let openAppWhenRun: Bool = true

    @Parameter(title: "検索内容", requestValueDialog: "何を探しますか？")
    var query: String

    static var parameterSummary: some ParameterSummary {
        Summary("Nameliaで\(\.$query)を検索")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        Windows.shared.showSearch(query: query)
        return .result()
    }
}

/// Shortcuts / Quick Actions: name files with Namelia.
struct RenameFilesIntent: AppIntent {
    static let title: LocalizedStringResource = "Nameliaで名前を付ける"
    static let description = IntentDescription("AI が提案する名前から選んでファイル名を変更します。")
    static let openAppWhenRun: Bool = true

    @Parameter(title: "ファイル", supportedContentTypes: [.image, .movie, .audio, .pdf])
    var files: [IntentFile]

    @MainActor
    func perform() async throws -> some IntentResult {
        Windows.shared.showRename(files.compactMap(\.fileURL))
        return .result()
    }
}

struct NameliaShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: SearchFilesIntent(),
            phrases: [
                "\(.applicationName)で検索",
                "\(.applicationName)で探す",
                "Search \(.applicationName)",
            ],
            shortTitle: "Nameliaで検索",
            systemImageName: "magnifyingglass")
        AppShortcut(
            intent: RenameFilesIntent(),
            phrases: ["\(.applicationName)で名前を付ける"],
            shortTitle: "Nameliaで名前を付ける",
            systemImageName: "character.cursor.ibeam")
    }
}
