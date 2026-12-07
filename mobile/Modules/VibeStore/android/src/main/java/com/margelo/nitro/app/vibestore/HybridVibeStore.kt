package com.margelo.nitro.app.vibestore

import com.margelo.nitro.renderer.AndroidHost
import java.io.File
import android.widget.EditText
import android.text.style.ReplacementSpan
import android.graphics.Canvas
import android.graphics.Paint
import android.content.res.Configuration
import android.graphics.Color
import org.json.JSONArray

private class FileChipSpan(private val background: Int) : ReplacementSpan() {
  override fun getSize(paint: Paint, text: CharSequence, start: Int, end: Int, fm: Paint.FontMetricsInt?): Int =
    kotlin.math.ceil(paint.measureText(text, start, end).toDouble()).toInt()

  override fun draw(canvas: Canvas, text: CharSequence, start: Int, end: Int, x: Float,
                    top: Int, y: Int, bottom: Int, paint: Paint) {
    val oldColor = paint.color
    val width = paint.measureText(text, start, end)
    paint.color = background
    canvas.drawRoundRect(x - 1, top.toFloat() + 1, x + width + 1, bottom.toFloat() - 1, 5f, 5f, paint)
    paint.color = oldColor
    canvas.drawText(text, start, end, x, y.toFloat(), paint)
  }
}

class HybridVibeStore : HybridVibeStoreSpec() {
  companion object : HybridVibeStoreSpec.Companion {
    // The app's private files: no other app can read them.
    private val folder: File by lazy {
      File(AndroidHost.activity.filesDir, "VibeStore").apply { mkdirs() }
    }

    private fun file(key: String, secret: Boolean = false): File {
      val safe = key.map { if (it.isLetterOrDigit() || it in "-_.") it else '_' }.joinToString("")
      return File(folder, if (secret) "secret-$safe" else safe)
    }

    private fun readFile(target: File): String? = if (target.exists()) target.readText() else null

    private fun writeFile(target: File, value: String) {
      val temp = File(target.parentFile, target.name + ".tmp")
      temp.writeText(value)
      temp.renameTo(target)
    }

    override fun read(key: String): String? = readFile(file(key))
    override fun write(key: String, value: String) = writeFile(file(key), value)
    override fun remove(key: String) { file(key).delete() }
    override fun readSecret(key: String): String? = readFile(file(key, true))
    override fun writeSecret(key: String, value: String) = writeFile(file(key, true), value)
    override fun removeSecret(key: String) { file(key, true).delete() }

    override fun caret(): String? {
      val editor = AndroidHost.activity.currentFocus as? EditText ?: return null
      val layout = editor.layout ?: return null
      val offset = editor.selectionEnd.coerceIn(0, editor.text.length)
      val line = layout.getLineForOffset(offset)
      val x = layout.getPrimaryHorizontal(offset) + editor.totalPaddingLeft - editor.scrollX
      val y = layout.getLineBottom(line) + editor.totalPaddingTop - editor.scrollY
      return "$x,$y"
    }

    override fun moveCaret(offset: Double) {
      val editor = AndroidHost.activity.currentFocus as? EditText ?: return
      editor.setSelection(offset.toInt().coerceIn(0, editor.text.length))
    }

    override fun rawKeyboard() {
      val editor = AndroidHost.activity.currentFocus as? EditText ?: return
      // A visible-password variation is what keyboards honour for "no suggestions".
      editor.inputType = android.text.InputType.TYPE_CLASS_TEXT or
        android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
        android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
        android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE
      val imm = editor.context.getSystemService(android.content.Context.INPUT_METHOD_SERVICE)
        as? android.view.inputmethod.InputMethodManager
      imm?.restartInput(editor)
    }

    override fun highlightFiles(tokens: String) {
      val editor = AndroidHost.activity.currentFocus as? EditText ?: return
      val text = editor.text ?: return
      text.getSpans(0, text.length, FileChipSpan::class.java).forEach { text.removeSpan(it) }
      val dark = editor.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
      val color = if (dark) Color.rgb(59, 69, 99) else Color.rgb(232, 237, 255)
      val values = JSONArray(tokens)
      for (i in 0 until values.length()) {
        val token = values.getString(i)
        if (token.isEmpty()) continue
        var start = 0
        while (start < text.length) {
          val found = text.indexOf(token, start)
          if (found < 0) break
          val end = found + token.length
          if (end == text.length || text[end].isWhitespace()) {
            text.setSpan(FileChipSpan(color), found, end, android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
          }
          start = end
        }
      }
    }
  }
}
