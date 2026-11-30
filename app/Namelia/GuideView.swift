import SwiftUI

struct GuideView: View {
    @ObservedObject var state: AppState
    let chooseFiles: () -> Void
    let tidy: () -> Void
    let search: () -> Void
    let settings: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Nameliaの使い方")
                .font(.title2.bold())
                .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 10) {
                Label("まずは、散らかったフォルダから", systemImage: "sparkles")
                    .font(.headline)
                Text("デスクトップやスクリーンショットのフォルダから「IMG_1234」「スクリーンショット…」のようなファイルを探し、AIが付ける名前を一覧で見せます。チェックしたものだけ変更され、あとから「変更の履歴」でいつでも戻せます。")
                    .foregroundStyle(.secondary)
                Button(action: tidy) {
                    Label("フォルダを整理してみる…", systemImage: "wand.and.stars")
                        .padding(.horizontal, 6).padding(.vertical, 2)
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }

            VStack(alignment: .leading, spacing: 6) {
                Label { Text("画面上部のメニューバー") } icon: { Image(state.menuBarIcon) }
                    .font(.headline)
                Text("画面上部にあるこのアイコンから、検索、変更の履歴、監視の一時停止、設定ができます。新しく保存された画像・書類・録音には、自動で名前が付きます。")
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 6) {
                Label("ファイルの名前を付け直す", systemImage: "pencil")
                    .font(.headline)
                Text("画像・動画・PDF・音声を選び、AIの候補を使うか、自分で名前を入力できます。Finderで右クリックして「Nameliaで名前を付ける…」からも開けます。")
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 6) {
                Label("最初の検索・解析", systemImage: "clock")
                    .font(.headline)
                Text("最初はAIや文字認識の準備に時間がかかることがあります。続けて使うと速くなります。しばらく使っていないと、次の操作でも準備が入ることがあります。")
                    .foregroundStyle(.secondary)
            }

            Divider()
            HStack {
                Button("検索…", action: search)
                Button("設定…", action: settings)
                Spacer()
                Button("ファイルを選ぶ…", action: chooseFiles)
            }
        }
        .padding(24)
        .frame(width: 520, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
