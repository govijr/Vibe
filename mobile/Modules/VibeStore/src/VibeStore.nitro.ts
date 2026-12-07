import { Android, iOS, type HybridObject } from 'nitro-core'

export * from '#nitro/VibeStore'

/**
 * Small, synchronous storage that survives app restarts: plain values in
 * the app's private files, secrets in the iOS Keychain (on Android, in the
 * app's private files, which no other app can read).
 */
@iOS({ language: 'swift', implementation: { className: 'HybridVibeStore' } })
@Android({ language: 'kotlin', implementation: { className: 'HybridVibeStore' } })
export declare class VibeStore extends HybridObject {
  /** The value saved under `key`, or undefined. */
  static read(key: string): string | undefined
  /** Saves `value` under `key`, replacing any earlier value. */
  static write(key: string, value: string): void
  static remove(key: string): void
  /** The secret saved under `key`, or undefined. */
  static readSecret(key: string): string | undefined
  static writeSecret(key: string, value: string): void
  static removeSecret(key: string): void
  /** Caret coordinates in the focused editor, or undefined if none is focused. */
  static caret(): string | undefined
  static moveCaret(offset: number): void
  /**
   * Makes the focused editor take raw keys for a terminal: no capitalization,
   * autocorrect, spell check, predictions or smart punctuation.
   */
  static rawKeyboard(): void
  /** Highlight selected file tokens in the focused editor. */
  static highlightFiles(tokens: string): void
}
