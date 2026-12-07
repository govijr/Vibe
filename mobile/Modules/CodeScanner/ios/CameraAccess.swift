import AVFoundation
import Foundation

enum CameraAccess {
  /// Asks for camera access if it hasn't been decided, then answers on the main queue.
  static func request(_ done: @escaping (Bool) -> Void) {
    switch AVCaptureDevice.authorizationStatus(for: .video) {
    case .authorized: done(true)
    case .notDetermined:
      AVCaptureDevice.requestAccess(for: .video) { granted in
        DispatchQueue.main.async { done(granted) }
      }
    default: done(false)
    }
  }
}
