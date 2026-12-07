package com.margelo.nitro.app.codescanner

import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import com.margelo.nitro.core.Promise
import com.margelo.nitro.renderer.AndroidHost
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers

class HybridCodeScanner : HybridCodeScannerSpec() {
  companion object : HybridCodeScannerSpec.Companion {
    private val main = CoroutineScope(Dispatchers.Main)

    override fun scan(): Promise<String?> = Promise.async(main) {
      val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
      // Resolves null when the person closes the scanner.
      GmsBarcodeScanning.getClient(AndroidHost.activity, options).startScan().awaitOrNull()?.rawValue
    }
  }
}
