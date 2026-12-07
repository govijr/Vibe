import AVFoundation
import UIKit

/// A full-screen camera that reads the first QR code it sees.
final class ScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
  private let session: AVCaptureSession
  private let output = AVCaptureMetadataOutput()
  private let sessionQueue = DispatchQueue(label: "vibe.codescanner.session")
  private var finish: ((Result<String?, Error>) -> Void)?

  /// Fails when there's no usable camera, as in the iOS Simulator.
  init?(finish: @escaping (Result<String?, Error>) -> Void) {
    let session = AVCaptureSession()
    guard let camera = AVCaptureDevice.default(for: .video),
      let input = try? AVCaptureDeviceInput(device: camera),
      session.canAddInput(input)
    else { return nil }
    session.addInput(input)
    self.session = session
    self.finish = finish
    super.init(nibName: nil, bundle: nil)
    guard session.canAddOutput(output) else { return nil }
    session.addOutput(output)
    guard output.availableMetadataObjectTypes.contains(.qr) else { return nil }
    output.setMetadataObjectsDelegate(self, queue: .main)
    output.metadataObjectTypes = [.qr]
    modalPresentationStyle = .fullScreen
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .black
    let preview = AVCaptureVideoPreviewLayer(session: session)
    preview.videoGravity = .resizeAspectFill
    preview.frame = view.bounds
    view.layer.addSublayer(preview)

    let frame = UIView()
    frame.layer.borderColor = UIColor.white.withAlphaComponent(0.9).cgColor
    frame.layer.borderWidth = 2
    frame.layer.cornerRadius = 20
    frame.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(frame)

    let hint = UILabel()
    hint.text = "Point at the code in Vibe's Pair a phone dialog"
    hint.textColor = .white
    hint.font = .systemFont(ofSize: 15, weight: .medium)
    hint.textAlignment = .center
    hint.numberOfLines = 0
    hint.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(hint)

    let close = UIButton(type: .system)
    close.setTitle("Cancel", for: .normal)
    close.setTitleColor(.white, for: .normal)
    close.titleLabel?.font = .systemFont(ofSize: 17, weight: .semibold)
    close.addTarget(self, action: #selector(cancel), for: .touchUpInside)
    close.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(close)

    NSLayoutConstraint.activate([
      frame.centerXAnchor.constraint(equalTo: view.centerXAnchor),
      frame.centerYAnchor.constraint(equalTo: view.centerYAnchor),
      frame.widthAnchor.constraint(equalTo: view.widthAnchor, multiplier: 0.68),
      frame.heightAnchor.constraint(equalTo: frame.widthAnchor),
      hint.topAnchor.constraint(equalTo: frame.bottomAnchor, constant: 28),
      hint.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 32),
      hint.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -32),
      close.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
      close.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 20),
      close.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
    ])
  }

  override func viewDidLayoutSubviews() {
    super.viewDidLayoutSubviews()
    view.layer.sublayers?.first { $0 is AVCaptureVideoPreviewLayer }?.frame = view.bounds
  }

  override func viewWillAppear(_ animated: Bool) {
    super.viewWillAppear(animated)
    let session = session
    sessionQueue.async { session.startRunning() }
  }

  override func viewDidDisappear(_ animated: Bool) {
    super.viewDidDisappear(animated)
    let session = session
    sessionQueue.async { session.stopRunning() }
    // Swiped away or dismissed by the system: count it as a cancel.
    done(.success(nil))
  }

  override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

  func metadataOutput(
    _ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection
  ) {
    guard finish != nil,
      let code = objects.compactMap({ $0 as? AVMetadataMachineReadableCodeObject }).first,
      let text = code.stringValue
    else { return }
    UINotificationFeedbackGenerator().notificationOccurred(.success)
    done(.success(text))
    dismiss(animated: true)
  }

  @objc private func cancel() {
    done(.success(nil))
    dismiss(animated: true)
  }

  private func done(_ result: Result<String?, Error>) {
    guard let finish else { return }
    self.finish = nil
    finish(result)
  }
}
