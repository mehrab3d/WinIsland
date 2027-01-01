package dev.winisland.receive

import android.app.DownloadManager
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.StatFs
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import java.io.IOException
import java.io.OutputStream

private const val DEFAULT_NAME = "Downloads / WinIsland"
private const val ACCESS = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
internal const val FOLDER_KEY = "receiveTree"

// Querying reclaimable space can involve scanning app caches. Only do that
// when the batch (including its reserve) won't fit in immediately free space.
internal inline fun availableForBatch(required: Long, free: Long, allocatable: () -> Long): Long =
    if (free >= required) free else runCatching(allocatable).getOrDefault(free)

private fun Uri.directory(): Uri = DocumentsContract.buildDocumentUriUsingTree(this, DocumentsContract.getTreeDocumentId(this))

private fun ContentResolver.folderName(tree: Uri): String {
    val columns = arrayOf(Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_FLAGS)
    return query(tree.directory(), columns, null, null, null)?.use {
        if (!it.moveToFirst() || it.getString(1) != Document.MIME_TYPE_DIR ||
            it.getInt(2) and Document.FLAG_DIR_SUPPORTS_CREATE == 0) throw IOException("Folder unavailable")
        it.getString(0)?.takeIf(String::isNotBlank)
    } ?: throw IOException("Folder unavailable")
}

internal data class ReceiveFolder(val tree: Uri?, val label: String) {
    fun open(): Intent = if (tree == null) Intent(DownloadManager.ACTION_VIEW_DOWNLOADS)
        else Intent(Intent.ACTION_VIEW).setDataAndType(tree.directory(), Document.MIME_TYPE_DIR)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)

    fun available(context: Context, required: Long): Long {
        val storage = context.getSystemService(StorageManager::class.java)
        if (tree == null) {
            val volume = Environment.getExternalStorageDirectory()
            val free = StatFs(volume.absolutePath).availableBytes
            return availableForBatch(required, free) {
                storage.getAllocatableBytes(storage.getUuidForPath(volume))
            }
        }
        context.contentResolver.folderName(tree) // Check permission before accepting a new batch.
        // A provider may be remote or on removable storage. Only check a
        // known volume, otherwise let the provider report write failures.
        if (tree.authority == "com.android.externalstorage.documents") {
            val id = DocumentsContract.getTreeDocumentId(tree).substringBefore(':')
            val dir = when {
                id == "primary" -> Environment.getExternalStorageDirectory()
                Build.VERSION.SDK_INT >= 30 -> storage.storageVolumes.firstOrNull { it.uuid.equals(id,true) }?.directory
                else -> null
            }
            if (dir != null) return runCatching { StatFs(dir.absolutePath).availableBytes }.getOrDefault(Long.MAX_VALUE)
        }
        return Long.MAX_VALUE
    }

    fun write(resolver: ContentResolver, name: String, mime: String, copy: (OutputStream) -> Unit): Uri {
        // Always request a new document. The provider resolves duplicate names
        // and returns the URI of the new file, never an existing file we found.
        val uri = if (tree != null) {
            DocumentsContract.createDocument(resolver, tree.directory(), mime, name)
        } else {
            resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                put(MediaStore.MediaColumns.MIME_TYPE, mime)
                put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/WinIsland/")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            })
        } ?: throw IOException("Could not create file")
        var complete = false
        try {
            resolver.openOutputStream(uri,"w")?.use(copy) ?: throw IOException("Could not open file")
            if (tree == null) {
                val values = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
                if (resolver.update(uri,values,null,null) != 1) throw IOException("Could not finish file")
            }
            complete = true
            return uri
        } finally {
            if (!complete) runCatching {
                if (tree == null) resolver.delete(uri,null,null) else DocumentsContract.deleteDocument(resolver,uri)
            }
        }
    }

    companion object {
        fun current(context: Context): ReceiveFolder = with(context.settings) {
            ReceiveFolder(getString(FOLDER_KEY,null)?.let(Uri::parse), getString("receiveName",null) ?: DEFAULT_NAME)
        }

        fun last(context: Context): ReceiveFolder = with(context.settings) {
            ReceiveFolder(getString("lastTree",null)?.let(Uri::parse), getString("lastFolder",null) ?: DEFAULT_NAME)
        }

        // Keep the old grant only while an outstanding batch needs it. An
        // offer can overlap a previous batch or a Wi-Fi reconnection.
        private val active = mutableMapOf<Uri, Int>()

        @Synchronized fun begin(context: Context): ReceiveFolder {
            val folder = current(context)
            folder.tree?.let { active[it] = (active[it] ?: 0) + 1 }
            return folder
        }

        @Synchronized fun end(context: Context, folder: ReceiveFolder) {
            val tree = folder.tree ?: return
            val count = active[tree] ?: return
            if (count > 1) active[tree] = count - 1 else {
                active.remove(tree)
                if (tree != current(context).tree) release(context,tree)
            }
        }

        // A process killed mid-transfer cannot run end(). Only the receive
        // picker persists tree permissions in this app.
        @Synchronized fun clearUnusedGrants(context: Context) {
            val selected = current(context).tree
            context.contentResolver.persistedUriPermissions.forEach {
                val tree = it.uri
                if (DocumentsContract.isTreeUri(tree) && tree != selected && tree !in active) release(context,tree)
            }
        }

        fun select(context: Context, tree: Uri?) {
            val resolver = context.contentResolver
            val label = tree?.let { resolver.folderName(it) }
            synchronized(this) {
                val old = current(context).tree
                if (tree != null) resolver.takePersistableUriPermission(tree, ACCESS)
                context.settings.edit().putString(FOLDER_KEY, tree?.toString()).putString("receiveName",label)
                    .remove("folderError").apply()
                if (old != null && old != tree && old !in active) release(context,old)
            }
        }

        private fun release(context: Context, tree: Uri) {
            runCatching { context.contentResolver.releasePersistableUriPermission(tree, ACCESS) }
        }
    }
}
