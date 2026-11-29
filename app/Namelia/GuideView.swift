import SwiftUI

struct GuideView: View {
    @ObservedObject var state: AppState
    let chooseFiles: () -> Void
    let search: () -> Void
    let settings: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Nameliaの使い方")
                .font(.title2.bold())
                .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 6) {
                Label { Text("画面上部のメニューバー") } icon: { Image(state.menuBarIcon) }
                    .font(.headline)
                Text("画面上部にあるこのアイコンから、検索、直前の変更の取り消し、監視の一時停止、設定ができます。")
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 6) {
                Label("ファイルの名前を付け直す", systemImage: "pencil")
                    .font(.headline)
                Text("画像や動画を選び、AIの候補を使うか、自分で名前を入力できます。Finderで右クリックして「Nameliaで名前を付ける…」からも開けます。")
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
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 520, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
    }
}
