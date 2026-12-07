internal import NitroModules
import UIKit

final class HybridCodeScanner: HybridCodeScannerSpec {
  static func scan() throws -> any Promise<String?> {
    // Bridges a UIKit presentation; ScannerViewController finishes exactly once.
    let promise = Promise_swift__Optional_swift__String_.pending()
    DispatchQueue.main.async {
      CameraAccess.request { granted in
        guard granted else {
          promise.reject(error: ScannerError.cameraDenied)
          return
        }
        guard let presenter = UIApplication.shared.topViewController else {
          promise.reject(error: ScannerError.noWindow)
          return
        }
        guard let scanner = ScannerViewController(finish: { result in
          switch result {
          case .success(let text): promise.resolve(result: text)
          case .failure(let error): promise.reject(error: error)
          }
        }) else {
          promise.reject(error: ScannerError.noCamera)
          return
        }
        presenter.present(scanner, animated: true)
      }
    }
    return promise
  }
}
