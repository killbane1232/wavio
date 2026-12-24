package io.github.killbane1232.rustio

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.core.content.pm.PackageInfoCompat
import java.io.File
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

private const val INSTALL_PERMISSION = 0x5743
private const val INSTALL_APK = 0x5744
private const val PENDING_PERMISSION = "rustio.update.permission"
private val updateName = Regex("""update-([1-9][0-9]*)(?:\.apk|-[A-Za-z0-9_-]+\.part)""")

private val Context.updateDirectory get() = File(cacheDir, "rustio-updates")
private fun Context.installedCode() =
    PackageInfoCompat.getLongVersionCode(packageManager.getPackageInfo(packageName, 0))

class UpdateProvider : FileProvider()

class UpdateCleanup : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) pruneInstalledUpdates(context)
    }
}

internal fun pruneInstalledUpdates(context: Context) {
    val installed = runCatching { context.installedCode() }.getOrNull() ?: return
    pruneInstalledUpdates(context.updateDirectory, installed)
}

internal fun pruneInstalledUpdates(directory: File, installed: Long) {
    // Rust removes partial downloads on cancellation. A killed process may leave one behind.
    val stale = System.currentTimeMillis() - TimeUnit.DAYS.toMillis(1)
    for (file in directory.listFiles() ?: return) {
        val code = updateName.matchEntire(file.name)?.groupValues?.get(1)?.toIntOrNull() ?: continue
        val abandoned = file.extension == "part" && file.lastModified() < stale
        if ((code <= installed || abandoned) && file.isFile) file.delete()
    }
}

internal class UpdateInstaller(private val activity: Activity) {
    val supported: Boolean get() = activity.packageName == "io.github.killbane1232.rustio"
    val directory: File get() = activity.updateDirectory
    private val pending = AtomicInteger(0)
    private val result = AtomicInteger(0)
    private var request = 0

    fun start(code: Int): Boolean {
        if (code <= 0 || !supported ||
            activity.isFinishing || activity.isDestroyed || !pending.compareAndSet(0, code)) return false
        result.set(0)
        activity.runOnUiThread { launch(askPermission = true) }
        return true
    }

    fun poll(): Int = result.getAndSet(0)

    private fun finish(status: Int) {
        request = 0
        result.set(status)
        pending.set(0)
    }

    private fun launch(askPermission: Boolean) {
        try {
            check(!activity.isFinishing && !activity.isDestroyed)
            val code = pending.get()
            val apk = File(directory, "update-$code.apk")
            check(code > activity.installedCode() && apk.isFile)
            val manager = activity.packageManager
            val archive = checkNotNull(manager.getPackageArchiveInfo(apk.absolutePath, 0))
            check(archive.packageName == activity.packageName &&
                PackageInfoCompat.getLongVersionCode(archive) == code.toLong())
            if (!manager.canRequestPackageInstalls()) {
                if (!askPermission) return finish(-2)
                request = INSTALL_PERMISSION
                val uri = Uri.fromParts("package", activity.packageName, null)
                activity.startActivityForResult(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, uri), request)
                return
            }
            val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.updates", apk)
            val intent = Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                .putExtra(Intent.EXTRA_RETURN_RESULT, true)
            request = INSTALL_APK
            activity.startActivityForResult(intent, request)
        } catch (_: Exception) {
            finish(-1)
        }
    }

    fun onResult(code: Int, resultCode: Int): Boolean {
        if (request == 0 || code != request) return false
        if (code == INSTALL_PERMISSION) launch(askPermission = false)
        else finish(if (resultCode == Activity.RESULT_FIRST_USER) -1 else 1)
        return true
    }

    fun save(state: Bundle) {
        if (request == INSTALL_PERMISSION) state.putInt(PENDING_PERMISSION, pending.get())
    }

    fun restore(state: Bundle?) {
        val code = state?.getInt(PENDING_PERMISSION) ?: return
        if (code > 0 && pending.compareAndSet(0, code)) request = INSTALL_PERMISSION
    }
}
