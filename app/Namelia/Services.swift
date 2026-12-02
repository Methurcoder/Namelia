import AppKit

/// Finder context-menu services (declared in Info.plist → NSServices):
///   「Nameliaで名前を付ける…」 and 「Nameliaで元の名前に戻す」.
final class ServiceProvider: NSObject {
    private func fileURLs(_ pboard: NSPasteboard) -> [URL] {
        (pboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL]) ?? []
    }

    @objc func renameFiles(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        let urls = fileURLs(pboard)
        DispatchQueue.main.async { Windows.shared.showRename(urls) }
    }

    @objc func restoreFiles(_ pboard: NSPasteboard, userData: String?, error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        let urls = fileURLs(pboard)
        Task {
            var done: [String] = []
            var failed: [String] = []
            for u in urls {
                do {
                    let out = try await Engine.shared.run(["restore", u.path])
                    let line = String(decoding: out, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                    done.append(line.components(separatedBy: "/").last ?? line)
                } catch {
                    failed.append("\(u.lastPathComponent): \(error.localizedDescription)")
                }
            }
            if !done.isEmpty { Notifier.post(String(localized: "元の名前に戻しました"), done.joined(separator: "\n")) }
            if !failed.isEmpty { Notifier.post(String(localized: "戻せませんでした"), failed.joined(separator: "\n")) }
        }
    }
}
