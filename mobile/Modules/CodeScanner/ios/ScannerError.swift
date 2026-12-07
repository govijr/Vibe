import Foundation

enum ScannerError: LocalizedError {
  case cameraDenied
  case noCamera
  case noWindow

  var errorDescription: String? {
    switch self {
    case .cameraDenied: "Vibe can't use the camera. Allow it in Settings > Privacy & Security > Camera."
    case .noCamera: "This device has no camera to scan with. Paste the pairing link instead."
    case .noWindow: "The scanner couldn't open."
    }
  }
}
