package dev.winisland.receive

import android.app.Activity
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.*
import android.provider.OpenableColumns
import android.text.format.Formatter
import android.view.*
import android.widget.*
import java.io.*
import javax.net.ssl.SSLException
import kotlin.concurrent.thread

class ShareActivity : Activity() {
    private lateinit var title: TextView
    private lateinit var detail: TextView
    private lateinit var primary: Button
    private lateinit var cancel: Button
    private lateinit var bar: ProgressBar
    private var worker: Thread? = null
    private var sender: Sender? = null
    private val expected by lazy { pin }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        if (saved == null) Updates.schedule(this)
        val page = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(dp(24),dp(54),dp(24),dp(48))
        }
        fun add(v: View, height: Int = -2) {
            page.addView(v, LinearLayout.LayoutParams(-1, if (height < 0) height else dp(height)).apply {
                topMargin = dp(14)
            })
        }
        fun text(size: Int, color: Int) = TextView(this).apply {
            gravity = Gravity.CENTER
            textSize = size.toFloat()
            setTextColor(color)
            setLineSpacing(0f,1.12f)
            if (size > 20) typeface = Typeface.create("sans-serif-medium",Typeface.NORMAL)
            add(this)
        }
        fun button(accent: Boolean) = Button(this).apply {
            styleAction(accent)
            add(this)
        }
        text(15,mint).text = "WinIsland"
        add(IslandMark(this),112)
        title = text(25,white)
        detail = text(16,subtle)
        bar = ProgressBar(this,null,android.R.attr.progressBarStyleHorizontal).apply {
            visibility = View.GONE
            add(this,12)
        }
        primary = button(true)
        cancel = button(false).apply {
            text = "Cancel"
            setOnClickListener { finish() }
        }
        val outer = FrameLayout(this)
        outer.addView(page,FrameLayout.LayoutParams(minOf(dp(520),resources.displayMetrics.widthPixels),-2,Gravity.CENTER))
        setContentView(IslandScroll(this).apply { isFillViewport = true; addView(outer) })
        if (expected.isEmpty()) {
            title.text = "Pair your PC first"
            detail.text = "Open Phone connection on your PC and scan its QR code in WinIsland. Then share your files again."
            primary.text = "Open WinIsland"
            primary.setOnClickListener { startActivity(Intent(this,MainActivity::class.java)); finish() }
            return
        }
        preview()
    }

    @Suppress("DEPRECATION")
    private fun selection(): List<SharedFile> {
        val uris = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> throw ShareProblem("Choose a file from the Android Share menu.")
        }.ifEmpty {
            val clip = intent.clipData
            if (clip == null) emptyList() else (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
        }
        val single = uris.singleOrNull()
        if (single != null && (single.scheme.equals("https",true) || single.scheme.equals("http",true))) {
            return listOf(sharedText(single.toString()))
        }
        if (uris.isEmpty()) {
            val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
            if (text.isBlank()) throw ShareProblem("This app did not share a readable file.")
            return listOf(sharedText(text))
        }
        if (uris.size !in 1..128) throw ShareProblem("Choose up to 128 files at once.")
        val cache = SharedFileCache()
        return uris.mapIndexed { i, uri ->
            if (uri.scheme != "content" || uri.authority.isNullOrBlank() ||
                uri.authority?.substringAfterLast('@') == "$packageName.updates") throw IOException()
            var name = "file-" + (i+1)
            var size: Long? = null
            runCatching {
                contentResolver.query(uri,arrayOf(OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE),null,null,null)
                    ?.use { c ->
                        if (c.moveToFirst()) {
                            val n = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            val s = c.getColumnIndex(OpenableColumns.SIZE)
                            if (n >= 0 && !c.isNull(n)) name = c.getString(n)
                            if (s >= 0 && !c.isNull(s)) size = c.getLong(s)
                        }
                    }
            }
            val open = { contentResolver.openInputStream(uri) ?: throw IOException() }
            val safeName = windowsName(name,i+1)
            val length = size?.takeIf { it >= 0 } ?: contentResolver.openAssetFileDescriptor(uri,"r")?.use { descriptor ->
                // A provider may already be streaming data into this descriptor.
                // Count from it directly instead of opening the same URI again.
                descriptor.length.takeIf { it >= 0 }
                    ?: return@mapIndexed cache.measure(safeName, descriptor.createInputStream(), open)
            } ?: return@mapIndexed cache.measure(safeName, open = open)
            if (length !in 0..(1L shl 42)) throw ShareProblem("This file is too large.")
            SharedFile(safeName,length,open = open)
        }
    }

    private fun preview() {
        title.text = "Preparing files…"
        primary.visibility = View.GONE
        worker = thread(name = "WinIsland shared files") {
            val files = runCatching { selection() }
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                val selection = files.getOrElse {
                    title.text = "Can't open selection"
                    detail.text = (it as? ShareProblem)?.message ?: "Choose the files again in your Files or Photos app."
                    cancel.text = "Close"
                    return@runOnUiThread
                }
                val pc = settings.getString("pc",null)?.takeIf { it.isNotBlank() } ?: "paired PC"
                title.text = "Send to $pc?"
                val total = Formatter.formatShortFileSize(this, selection.sumOf { it.size })
                val more = if (selection.size > 3) "\n+ " + (selection.size - 3) + " more" else ""
                detail.text = selection.take(3).joinToString("\n") { it.name } + more + "\n\n$total"
                primary.visibility = View.VISIBLE
                primary.text = if (selection.size == 1) "Send file" else "Send " + selection.size + " files"
                selection.singleOrNull()?.takeIf { it.fileType == "text/uri-list" }?.let {
                    detail.text = it.open().bufferedReader().use { reader -> reader.readText() }.take(160)
                    primary.text = "Send link"
                }
                primary.setOnClickListener { send(selection) }
            }
        }
    }

    private fun send(files: List<SharedFile>) {
        val transfer = Sender(applicationContext, expected)
        sender = transfer
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        primary.visibility = View.GONE
        title.text = "Finding your PC…"
        detail.text = "Keep WinIsland open while sending."
        bar.visibility = View.VISIBLE
        bar.isIndeterminate = true
        worker = thread(name = "WinIsland send") {
            var last = -1
            val result = runCatching {
                transfer.use {
                    it.send(files) { index, percent ->
                        val step = index * 101 + percent
                        if (step != last) runOnUiThread {
                            title.text = "Sending " + (index + 1) + " of " + files.size
                            detail.text = files[index].name + "  ·  $percent%"
                            bar.isIndeterminate = false
                            bar.progress = percent
                        }
                        last = step
                    }
                }
            }
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                bar.visibility = View.GONE
                val error = result.exceptionOrNull()
                if (error == null) {
                    title.text = if (files.size == 1) "File sent" else "Sent " + files.size + " files"
                    detail.text = "Saved to the folder selected on your PC."
                    if (files.singleOrNull()?.fileType == "text/uri-list") {
                        title.text = "Link sent"
                        detail.text = "Choose Open or Copy on your PC."
                    }
                    cancel.visibility = View.GONE
                    primary.text = "Done"
                    primary.visibility = View.VISIBLE
                    primary.setOnClickListener { finish() }
                } else {
                    title.text = "Couldn't finish sending"
                    detail.text = when (error) {
                        is ShareProblem -> error.message
                        is SSLException -> "Check that this phone is still paired in WinIsland on your PC."
                        else -> "Check your Wi-Fi and file access. Open WinIsland v0.3.2 or later on your PC and enable Auto-receive in Phone connection."
                    }
                    primary.text = "Try again"
                    primary.visibility = View.VISIBLE
                }
            }
        }
    }

    override fun onDestroy() {
        worker?.interrupt()
        val active = sender
        if (active != null) thread { active.close() }
        super.onDestroy()
    }
}
