internal import NitroModules
import Foundation
import Security

final class HybridVibeStore: HybridVibeStoreSpec {
  /// Application Support/VibeStore, excluded from backups: it's a cache.
  private static let folder: URL = {
    let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
    var folder = base.appendingPathComponent("VibeStore", isDirectory: true)
    try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try? folder.setResourceValues(values)
    return folder
  }()

  private static func file(_ key: String) -> URL {
    // Keys are app-chosen, but keep them to one safe path component.
    let safe = key.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" || $0 == "." ? $0 : "_" }
    return folder.appendingPathComponent(String(safe))
  }

  static func read(key: String) throws -> String? {
    guard let data = try? Data(contentsOf: file(key)) else { return nil }
    return String(data: data, encoding: .utf8)
  }

  static func write(key: String, value: String) throws {
    try Data(value.utf8).write(to: file(key), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
  }

  static func remove(key: String) throws {
    try? FileManager.default.removeItem(at: file(key))
  }

  private static func query(_ key: String) -> [String: Any] {
    [kSecClass as String: kSecClassGenericPassword,
     kSecAttrService as String: "vibe",
     kSecAttrAccount as String: key]
  }

  static func readSecret(key: String) throws -> String? {
    var request = query(key)
    request[kSecReturnData as String] = true
    request[kSecMatchLimit as String] = kSecMatchLimitOne
    var item: CFTypeRef?
    guard SecItemCopyMatching(request as CFDictionary, &item) == errSecSuccess, let data = item as? Data else {
      return nil
    }
    return String(data: data, encoding: .utf8)
  }

  static func writeSecret(key: String, value: String) throws {
    SecItemDelete(query(key) as CFDictionary)
    var item = query(key)
    item[kSecValueData as String] = Data(value.utf8)
    item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
    let status = SecItemAdd(item as CFDictionary, nil)
    if status != errSecSuccess {
      throw NSError(domain: "VibeStore", code: Int(status),
                    userInfo: [NSLocalizedDescriptionKey: "Could not save to the Keychain (\(status))."])
    }
  }

  static func removeSecret(key: String) throws {
    SecItemDelete(query(key) as CFDictionary)
  }
}

#if canImport(UIKit)
import UIKit

private extension UIView {
  func focusedTextView() -> UITextView? {
    if let editor = self as? UITextView, editor.isFirstResponder { return editor }
    for child in subviews {
      if let editor = child.focusedTextView() { return editor }
    }
    return nil
  }
}

extension HybridVibeStore {
  private static func focusedEditor() -> UITextView? {
    UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
      .flatMap { $0.windows }.compactMap { $0.focusedTextView() }.first
  }

  static func caret() throws -> String? {
    guard let editor = focusedEditor(), let range = editor.selectedTextRange else { return nil }
    let rect = editor.caretRect(for: range.end)
    // UITextView's bounds origin changes as its contents scroll.
    let x = rect.minX - editor.bounds.minX
    let y = rect.maxY - editor.bounds.minY
    return "\(x),\(y)"
  }

  static func moveCaret(offset: Double) throws {
    guard let editor = focusedEditor() else { return }
    let location = max(0, min(Int(offset), (editor.text as NSString? ?? "").length))
    editor.selectedRange = NSRange(location: location, length: 0)
  }

  static func rawKeyboard() throws {
    guard let editor = focusedEditor() else { return }
    editor.autocapitalizationType = .none
    editor.autocorrectionType = .no
    editor.spellCheckingType = .no
    editor.smartQuotesType = .no
    editor.smartDashesType = .no
    editor.smartInsertDeleteType = .no
    editor.keyboardType = .asciiCapable
    if #available(iOS 17.0, *) { editor.inlinePredictionType = .no }
    // Traits are read when the keyboard attaches; make it read them again.
    editor.reloadInputViews()
  }

  static func highlightFiles(tokens: String) throws {
    guard let editor = focusedEditor(), editor.markedTextRange == nil,
          let data = tokens.data(using: .utf8),
          let values = try? JSONDecoder().decode([String].self, from: data) else { return }
    let text = editor.text as NSString? ?? ""
    let storage = editor.textStorage
    // Remove the earlier plain highlight and draw a rounded layer behind each
    // laid-out text fragment. The actual editable string stays unchanged.
    if storage.length > 0 {
      storage.removeAttribute(.backgroundColor, range: NSRange(location: 0, length: storage.length))
    }
    let manager = editor.layoutManager
    let container = editor.textContainer
    manager.ensureLayout(for: container)
    let path = UIBezierPath()
    for token in Set(values) where !token.isEmpty {
      var start = 0
      while start < text.length {
        let range = text.range(of: token, options: [], range: NSRange(location: start, length: text.length - start))
        if range.location == NSNotFound { break }
        let end = range.location + range.length
        if end == text.length || (UnicodeScalar(text.character(at: end)).map { CharacterSet.whitespacesAndNewlines.contains($0) } ?? false) {
          let glyphs = manager.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
          manager.enumerateEnclosingRects(forGlyphRange: glyphs, withinSelectedGlyphRange: NSRange(location: NSNotFound, length: 0), in: container) { rect, _ in
            let chip = rect.offsetBy(dx: editor.textContainerInset.left, dy: editor.textContainerInset.top).insetBy(dx: -1, dy: 1)
            path.append(UIBezierPath(roundedRect: chip, cornerRadius: 5))
          }
        }
        start = end
      }
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    editor.layer.sublayers?.filter { $0.name == "vibe.file.chips" }.forEach { $0.removeFromSuperlayer() }
    if !path.isEmpty {
      let layer = CAShapeLayer()
      layer.name = "vibe.file.chips"
      layer.path = path.cgPath
      layer.fillColor = (editor.traitCollection.userInterfaceStyle == .dark
        ? UIColor(red: 0.40, green: 0.48, blue: 0.72, alpha: 0.32)
        : UIColor(red: 0.67, green: 0.74, blue: 1, alpha: 0.32)).cgColor
      // UITextView draws its text in a private content subview, which can cover
      // background sublayers. A translucent overlay keeps the glyphs visible.
      editor.layer.addSublayer(layer)
    }
    CATransaction.commit()
  }
}
#else
extension HybridVibeStore {
  static func caret() throws -> String? { nil }
  static func moveCaret(offset: Double) throws {}
  static func rawKeyboard() throws {}
  static func highlightFiles(tokens: String) throws {}
}
#endif
