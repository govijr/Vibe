import { Android, iOS, type HybridObject } from 'nitro-core'

export * from '#nitro/CodeScanner'

/** Reads one QR code with the camera, in a full-screen scanner. */
@iOS({ language: 'swift', implementation: { className: 'HybridCodeScanner' } })
@Android({ language: 'kotlin', implementation: { className: 'HybridCodeScanner' } })
export declare class CodeScanner extends HybridObject {
  /**
   * Opens the scanner and resolves with the first QR code's text, or with
   * undefined when the person closes it. Rejects when no camera is available
   * or camera access is denied.
   */
  static scan(): Promise<string | undefined>
}
