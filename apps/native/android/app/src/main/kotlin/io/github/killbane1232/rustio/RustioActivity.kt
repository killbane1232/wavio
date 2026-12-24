package io.github.killbane1232.rustio

import android.Manifest
import android.app.NativeActivity
import android.content.ComponentName
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.database.Cursor
import android.graphics.PixelFormat
import android.media.MediaRouter2
import android.media.audiofx.AudioEffect
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Network
import android.net.Uri
import android.view.HapticFeedbackConstants
import android.view.WindowManager
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.Settings
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.window.OnBackInvokedDispatcher
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat.Type
import androidx.media3.common.util.UnstableApi
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference

private const val PICK_IMPORT_FOLDER = 0x5741
private const val PICK_IMPORT_BACKUP = 0x5742

@UnstableApi
class RustioActivity : NativeActivity() {
    @Volatile private var service: PlaybackService? = null
    private val pending = ArrayDeque<(PlaybackService) -> Unit>()
    private val loader = Executors.newSingleThreadExecutor()
    private val updates = UpdateInstaller(this)
    private val sources by lazy { Sources(applicationContext) }
    private var bound = false
    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            val connected = (binder as PlaybackService.LocalBinder).service
            service = connected
            while (pending.isNotEmpty()) pending.removeFirst()(connected)
        }
        override fun onServiceDisconnected(name: ComponentName) {
            service = null
        }
    }

    private val edits = ArrayList<String>()
    private var back = false
    private var insets = List(4) { 0f }
    private var resized = false
    private var typing = false
    private lateinit var editor: Editor

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        updates.restore(state)
        loader.execute { pruneInstalledUpdates(applicationContext) }
        window.setFormat(PixelFormat.RGBA_8888)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        editor = Editor(this) { text -> synchronized(edits) { edits.add(text) } }
        addContentView(editor, ViewGroup.LayoutParams(1, 1))
        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { _, snapshot ->
            val bars = snapshot.getInsets(Type.systemBars() or Type.displayCutout() or Type.ime())
            val dp = resources.displayMetrics.density
            synchronized(edits) {
                insets = listOf(bars.left / dp, bars.top / dp, bars.right / dp, bars.bottom / dp)
                resized = true
            }
            snapshot
        }
        ViewCompat.requestApplyInsets(window.decorView)
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT
            ) { synchronized(edits) { back = true } }
        }
        val intent = Intent(this, PlaybackService::class.java).setAction(PlaybackService.LOCAL_BIND)
        bound = bindService(intent, connection, Context.BIND_AUTO_CREATE)
    }

    override fun onSaveInstanceState(state: Bundle) {
        updates.save(state)
        super.onSaveInstanceState(state)
    }

    override fun onDestroy() {
        if (monitoring) runCatching {
            getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(callback)
        }
        super.onDestroy()
        loader.shutdownNow()
        if (bound) unbindService(connection)
        pending.clear()
        service = null
    }

    @Volatile private var requestingAudio = false

    // Rust polls only while the system dialog is open. Never re-prompt on denial.
    fun localAccess(request: Boolean): Int {
        val permission = if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO
            else Manifest.permission.READ_EXTERNAL_STORAGE
        if (checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) return 1
        if (requestingAudio) return 0
        if (!request) return -1
        requestingAudio = true
        runOnUiThread {
            runCatching { requestPermissions(arrayOf(permission), 1) }
                .onFailure { requestingAudio = false }
        }
        return 0
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, permissions, results)
        if (code == 1) requestingAudio = false
    }

    fun tapFeedback() {
        runOnUiThread { window.decorView.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK) }
    }

    fun keepScreen(on: Boolean) {
        runOnUiThread {
            if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    fun downloadDirs(): String = getExternalFilesDirs(null)
        .filterNotNull().filter { it.canWrite() }.joinToString("\n") { it.absolutePath }

    private val choosingFolder = Any()
    private val folderResult = AtomicReference<Any?>()

    fun chooseImportSource(backup: Boolean): Boolean {
        if (isFinishing || isDestroyed || !folderResult.compareAndSet(null, choosingFolder)) return false
        runOnUiThread {
            try {
                // Downloads itself cannot be granted as a tree on Android 11+.
                val intent = if (backup) {
                    Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        // Some providers classify JSON exports as text or binary data.
                        putExtra(Intent.EXTRA_MIME_TYPES, arrayOf(
                            "application/json", "text/json", "text/plain", "application/octet-stream"
                        ))
                    }
                } else Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                startActivityForResult(intent, if (backup) PICK_IMPORT_BACKUP else PICK_IMPORT_FOLDER)
            } catch (_: Exception) {
                folderResult.set("Cannot open the Android document picker")
            }
        }
        return true
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (updates.onResult(requestCode, resultCode)) return
        val backup = requestCode == PICK_IMPORT_BACKUP
        if (!backup && requestCode != PICK_IMPORT_FOLDER) return
        val selected = data?.data
        val result: Any = when {
            resultCode == RESULT_CANCELED -> ""
            resultCode != RESULT_OK || selected == null ||
                selected.scheme != ContentResolver.SCHEME_CONTENT -> "Invalid document selection"
            !backup && !DocumentsContract.isTreeUri(selected) -> "Invalid folder selection"
            else -> ImportFolder(applicationContext.contentResolver, selected, backup)
        }
        folderResult.compareAndSet(choosingFolder, result)
    }

    // JNI returns null while waiting, an empty string on cancellation, or the tree/error.
    fun pollImportFolder(): Any? {
        val result = folderResult.get() ?: return null
        if (result === choosingFolder || !folderResult.compareAndSet(result, null)) return null
        return result
    }

    fun setHttp3(enabled: Boolean) {
        expo.modules.httpstack.HttpStack.configure(applicationContext, enabled)
    }

    private external fun networkChanged(state: Int)
    private var monitoring = false
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = networkChanged(-1)
        override fun onLost(network: Network) = networkChanged(0)
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            val kind = when {
                caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> 2
                caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> 1
                caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> 3
                else -> -1
            }
            // A LAN without internet is still usable for a home music server.
            val validated = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
            networkChanged(if (validated && kind > 0) kind + 10 else kind)
        }
    }

    fun monitorNetwork() {
        runOnUiThread {
            if (isDestroyed || monitoring) return@runOnUiThread
            val manager = getSystemService(ConnectivityManager::class.java) ?: return@runOnUiThread
            networkChanged(0)
            monitoring = runCatching { manager.registerDefaultNetworkCallback(callback) }.isSuccess
        }
    }

    fun openEqualizer(): Boolean = runCatching {
        val intent = Intent(AudioEffect.ACTION_DISPLAY_AUDIO_EFFECT_CONTROL_PANEL)
            .putExtra(AudioEffect.EXTRA_AUDIO_SESSION, service?.audioSession ?: 0)
            .putExtra(AudioEffect.EXTRA_PACKAGE_NAME, packageName)
            .putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_MUSIC)
        startActivity(intent)
    }.isSuccess

    fun buttons(left: String, right: String) = dispatch { it.buttons(left, right) }
    fun pollAction(): String? = service?.actions?.poll()

    fun updateDirectory(): String = if (updates.supported) updates.directory.absolutePath else ""
    fun installUpdate(versionCode: Int): Boolean = updates.start(versionCode)
    fun pollUpdateInstall(): Int = updates.poll()

    fun openRelease(url: String): Boolean {
        if (isFinishing || isDestroyed) return false
        val uri = android.net.Uri.parse(url)
        if (uri.scheme != "https" || uri.host != "github.com") return false
        return runCatching { startActivity(Intent(Intent.ACTION_VIEW, uri)) }.isSuccess
    }

    fun selectOutput(): Boolean {
        if (isFinishing || isDestroyed) return false
        if (Build.VERSION.SDK_INT >= 34 && runCatching {
                MediaRouter2.getInstance(this).showSystemOutputSwitcher()
            }.getOrDefault(false)) return true
        fun settings(action: String) = runCatching {
            applicationContext.startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.isSuccess
        if (Build.VERSION.SDK_INT >= 29 && settings(Settings.Panel.ACTION_VOLUME)) return true
        return settings(Settings.ACTION_SOUND_SETTINGS) || settings(Settings.ACTION_BLUETOOTH_SETTINGS)
    }

    fun readInput(show: Boolean): String? {
        if (show != typing) {
            typing = show
            runOnUiThread {
                val manager = getSystemService(InputMethodManager::class.java) ?: return@runOnUiThread
                if (show) {
                    editor.requestFocus()
                    manager.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT)
                } else {
                    manager.hideSoftInputFromWindow(editor.windowToken, 0)
                    editor.clearFocus()
                }
            }
        }
        return synchronized(edits) {
            if (!resized && !back && edits.isEmpty()) return@synchronized null
            val message = JSONArray().put(JSONArray(insets)).put(back).put(JSONArray(edits))
            resized = false
            back = false
            edits.clear()
            message.toString()
        }
    }

    // Only the binder reference crosses the service boundary. Queue data stays in process.
    private fun dispatch(command: (PlaybackService) -> Unit) {
        runOnUiThread {
            if (!isDestroyed) service?.let(command) ?: pending.addLast(command)
        }
    }

    fun setQueue(json: String, version: Long, index: Int, repeat: Int, preserve: Boolean) {
        loader.execute {
            val list = runCatching { sources.parse(json) }.getOrNull()
            dispatch {
                if (list == null || index !in list.indices) it.failed(version, index)
                else it.replace(list, version, index, repeat, preserve)
            }
        }
    }

    fun control(action: String, millis: Long) {
        loader.execute { dispatch { it.control(action, millis) } }
    }

    fun playback(): LongArray = service?.snapshot ?: LongArray(7)
}

// Only the application resolver survives the picker. No persistent grant or write access.
private class ImportFolder(
    private val resolver: ContentResolver,
    private val selected: Uri,
    private val backup: Boolean
) {
    private val files = ConcurrentHashMap.newKeySet<String>()

    fun scan(): Any = Scan()

    fun open(key: String): Int {
        require(key in files)
        val uri = if (backup) selected else DocumentsContract.buildDocumentUriUsingTree(selected, key)
        return checkNotNull(resolver.openFileDescriptor(uri, "r")).use { it.detachFd() }
    }

    // Keep document IDs opaque. All provider requests remain scoped to the selected tree.
    private inner class Scan : AutoCloseable {
        private val root = if (backup) "wavio-backup-selected.json"
            else DocumentsContract.getTreeDocumentId(selected)
        private val seen = hashSetOf(root)
        private val pending = ArrayDeque<Pair<String, String>>().apply { add(root to "") }
        private val columns = arrayOf(
            Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE
        )
        private var cursor: Cursor? = null
        private var prefix = ""

        fun page(): String? {
            val rows = cursor ?: run {
                if (pending.isEmpty()) return null
                val (parent, path) = pending.removeLast()
                if (backup) {
                    // This capability grants a single file, never its parent or siblings.
                    files.add(root)
                    return JSONArray().put(JSONArray().put(root).put(root).put(JSONObject.NULL)).toString()
                }
                prefix = path
                val uri = DocumentsContract.buildChildDocumentsUriUsingTree(selected, parent)
                checkNotNull(resolver.query(uri, columns, null, null, null)).also { cursor = it }
            }
            val idColumn = rows.getColumnIndexOrThrow(Document.COLUMN_DOCUMENT_ID)
            val nameColumn = rows.getColumnIndexOrThrow(Document.COLUMN_DISPLAY_NAME)
            val typeColumn = rows.getColumnIndexOrThrow(Document.COLUMN_MIME_TYPE)
            val sizeColumn = rows.getColumnIndex(Document.COLUMN_SIZE)
            val page = JSONArray()
            for (i in 0 until 256) {
                if (!rows.moveToNext()) {
                    // A cloud provider may have returned an incomplete listing.
                    check(!rows.extras.getBoolean(DocumentsContract.EXTRA_LOADING))
                    close()
                    break
                }
                val id = rows.getString(idColumn) ?: continue
                val name = rows.getString(nameColumn) ?: continue
                if (name.isEmpty() || name == "." || name == ".." ||
                    '/' in name || '\\' in name || '\u0000' in name) continue
                if (id.isEmpty() || !seen.add(id)) continue
                val path = prefix + name
                if (rows.getString(typeColumn) == Document.MIME_TYPE_DIR) {
                    pending.addLast(id to "$path/")
                } else {
                    files.add(id)
                    val size = if (sizeColumn < 0 || rows.isNull(sizeColumn)) null
                        else rows.getLong(sizeColumn).takeIf { it >= 0 }
                    page.put(JSONArray().put(id).put(path).put(size ?: JSONObject.NULL))
                }
            }
            return page.toString()
        }

        override fun close() {
            cursor?.close()
            cursor = null
        }
    }
}

private class Editor(context: Context, private val edit: (String) -> Unit) : View(context) {
    init {
        isFocusableInTouchMode = true
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection {
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        info.imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        return object : BaseInputConnection(this, true) {
            private var composing = 0

            override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
                repeat(composing) { edit("\b") }
                composing = Character.codePointCount(text, 0, text.length)
                if (text.isNotEmpty()) edit(text.toString())
                return true
            }

            override fun finishComposingText(): Boolean {
                composing = 0
                return true
            }

            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                setComposingText(text, newCursorPosition)
                return finishComposingText()
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                repeat(beforeLength.coerceIn(0, 1024)) { edit("\b") }
                composing = 0
                return true
            }

            override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int) =
                deleteSurroundingText(beforeLength, afterLength)

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) {
                    when (event.keyCode) {
                        KeyEvent.KEYCODE_DEL -> edit("\b")
                        KeyEvent.KEYCODE_ENTER -> edit("\n")
                        else -> return super.sendKeyEvent(event)
                    }
                }
                return true
            }

            override fun performEditorAction(actionCode: Int): Boolean {
                edit("\n")
                return true
            }
        }
    }
}
