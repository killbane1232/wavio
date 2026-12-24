package io.github.killbane1232.rustio

import android.Manifest
import android.app.NativeActivity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.graphics.PixelFormat
import android.media.MediaRouter2
import android.media.audiofx.AudioEffect
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Network
import android.view.HapticFeedbackConstants
import android.view.WindowManager
import android.os.Build
import android.os.Bundle
import android.os.IBinder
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
import java.util.concurrent.Executors

@UnstableApi
class RustioActivity : NativeActivity() {
    @Volatile private var service: PlaybackService? = null
    private val pending = ArrayDeque<(PlaybackService) -> Unit>()
    private val loader = Executors.newSingleThreadExecutor()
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
