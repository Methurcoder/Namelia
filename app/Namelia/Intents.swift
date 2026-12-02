import AppIntents
import UniformTypeIdentifiers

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
