package expo.modules.httpstack

import android.content.Context
import android.util.Log
import okhttp3.Interceptor
import okhttp3.Response
import java.io.IOException

/** Media3's unauthenticated OkHttp client. Requests with custom headers use
 * their own origin-bound client in Sources and never pass through Cronet. */
internal object HttpStack : Interceptor {
    const val TAG = "RustioMedia"

    fun configure(context: Context, enabled: Boolean) {
        Http3Settings.init(context)
        val changed = Http3Settings.setEnabled(enabled)
        if (enabled) CronetEngineHolder.warmUp(context, changed)
    }

    fun notifyChanged() {
        Log.d(TAG, "Media transport ${CronetEngineHolder.state.wire}")
    }

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        val lease = CronetEngineHolder.lease
        if (!Http3Settings.isEnabled() || lease == null || !request.url.isHttps ||
            request.method != "GET" || request.header("Authorization") != null) {
            return chain.proceed(request)
        }
        try {
            val response = lease.intercept(chain)
            if (!response.isRedirect) return response
            response.close()
        } catch (failure: IOException) {
            if (chain.call().isCanceled()) throw failure
        }
        // Let OkHttp apply its redirect rules, or use ordinary HTTPS on
        // networks that block QUIC. No writes are repeated.
        return chain.proceed(request)
    }
}
