package io.github.killbane1232.rustio

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import androidx.media3.common.ForwardingPlayer
import androidx.media3.session.CommandButton
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionResult
import com.google.common.util.concurrent.Futures
import java.util.concurrent.ConcurrentLinkedQueue
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import expo.modules.alacdecoder.AlacRenderersFactory
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import org.json.JSONArray
import java.io.File

@UnstableApi
class Sources(private val context: Context) {
    private val agent = context.packageManager.getPackageInfo(context.packageName, 0)
        .versionName?.let { "Rustio/$it" } ?: "Rustio"
    private val http = OkHttpClient()
    private val streaming = http.newBuilder().addInterceptor(expo.modules.httpstack.HttpStack).build()

    private fun factory(client: OkHttpClient): DefaultMediaSourceFactory {
        val network = OkHttpDataSource.Factory(client).setUserAgent(agent)
        return DefaultMediaSourceFactory(context)
            .setDataSourceFactory(DefaultDataSource.Factory(context, network))
    }

    private fun authenticated(url: String, headers: Map<String, String>): DefaultMediaSourceFactory {
        val origin = url.toHttpUrl()
        val client = http.newBuilder().addNetworkInterceptor { chain ->
            val request = chain.request()
            val target = request.url
            val trusted = target.scheme == origin.scheme &&
                target.host == origin.host && target.port == origin.port
            val builder = request.newBuilder()
            headers.forEach { (name, value) ->
                if (trusted) builder.header(name, value) else builder.removeHeader(name)
            }
            chain.proceed(builder.build())
        }.build()
        return factory(client)
    }

    fun parse(json: String): List<MediaSource> {
        val list = JSONArray(json)
        val artDir = File(context.cacheDir, "session-art")
        val plain = factory(streaming)
        val factories = mutableMapOf<Pair<String, Map<String, String>>, DefaultMediaSourceFactory>()
        return List(list.length()) { index ->
            val track = list.getJSONObject(index)
            val url = track.getString("url")
            val values = track.getJSONArray("headers")
            val headers = buildMap {
                repeat(values.length()) {
                    val pair = values.getJSONArray(it)
                    put(pair.getString(0), pair.getString(1))
                }
            }
            val factory = if (headers.isEmpty()) plain else {
                val host = url.toHttpUrl()
                val origin = "${host.scheme}://${host.host}:${host.port}"
                factories.getOrPut(origin to headers) { authenticated(url, headers) }
            }
            val uri = if (url.startsWith("/")) Uri.fromFile(File(url)) else Uri.parse(url)
            val cover = if (track.isNull("art")) null else File(artDir, track.getString("art"))
            val metadata = MediaMetadata.Builder()
                .setTitle(track.getString("title"))
                .setArtist(track.getString("artist"))
                .setAlbumTitle(track.getString("album"))
                .setExtras(Bundle().apply {
                    putFloat("gain", track.optDouble("volume", 1.0).toFloat().coerceIn(0f, 1f))
                    putLong("duration", track.optLong("duration") * 1000)
                    putBoolean("transcode", track.optBoolean("transcode"))
                    putBoolean("podcast", track.optBoolean("podcast"))
                    putLong("offset", track.optLong("offset") * 1000)
                })
                .setArtworkUri(cover?.takeIf { it.isFile }?.let { Uri.fromFile(it) })
                .build()
            factory.createMediaSource(
                MediaItem.Builder().setMediaId(track.getString("id"))
                    .setUri(uri).setTag(cover).setMediaMetadata(metadata).build()
            )
        }
    }
}

@UnstableApi
class PlaybackService : MediaSessionService(), Player.Listener {
    inner class LocalBinder : Binder() {
        val service get() = this@PlaybackService
    }

    @Volatile var audioSession = 0
        private set
    val actions = ConcurrentLinkedQueue<String>()
    private var selected = listOf("seekBackward", "seekForward")
    private val controls = mapOf(
        "seekBackward" to (CommandButton.ICON_SKIP_BACK_10 to "−10 s"),
        "seekForward" to (CommandButton.ICON_SKIP_FORWARD_10 to "+10 s"),
        "favorite" to (CommandButton.ICON_HEART_UNFILLED to "Favorite"),
        "shuffle" to (CommandButton.ICON_SHUFFLE_OFF to "Shuffle"),
        "repeat" to (CommandButton.ICON_REPEAT_OFF to "Repeat")
    )

    private lateinit var player: ExoPlayer
    private lateinit var clock: StreamClock
    private lateinit var session: MediaSession
    private val main = Handler(Looper.getMainLooper())
    private val sleep = Runnable { player.pause() }
    private var generation = 0L
    private var failure: LongArray? = null
    @Volatile var snapshot = LongArray(7)
        private set

    override fun onCreate() {
        super.onCreate()
        player = ExoPlayer.Builder(this, AlacRenderersFactory(this))
            .setAudioAttributes(AudioAttributes.DEFAULT, true)
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(C.WAKE_MODE_LOCAL)
            .build()
        player.addListener(this)
        val activity = PendingIntent.getActivity(
            this, 0, Intent(this, RustioActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        audioSession = player.audioSessionId
        clock = StreamClock(player) { emit("seek:$it") }
        session = MediaSession.Builder(this, clock)
            .setSessionActivity(activity)
            .setCallback(object : MediaSession.Callback {
                override fun onConnect(
                    session: MediaSession,
                    controller: MediaSession.ControllerInfo
                ): MediaSession.ConnectionResult {
                    val commands = MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS.buildUpon()
                    controls.keys.forEach { commands.add(SessionCommand(it, Bundle.EMPTY)) }
                    return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                        .setAvailableSessionCommands(commands.build()).build()
                }

                override fun onCustomCommand(
                    session: MediaSession,
                    controller: MediaSession.ControllerInfo,
                    customCommand: SessionCommand,
                    args: Bundle
                ): com.google.common.util.concurrent.ListenableFuture<SessionResult> {
                    val name = customCommand.customAction
                    if (name !in visibleButtons()) {
                        return super.onCustomCommand(session, controller, customCommand, args)
                    }
                    when (name) {
                        "seekBackward" -> clock.seekTo((clock.currentPosition - 10000).coerceAtLeast(0))
                        "seekForward" -> clock.seekTo(clock.currentPosition + 10000)
                        else -> emit(name)
                    }
                    return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
                }
            }).build()
        addSession(session)
        updateButtons()
    }

    override fun onBind(intent: Intent?): IBinder? {
        val remote = super.onBind(intent)
        return if (intent?.action == LOCAL_BIND) LocalBinder() else remote
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo) = session

    override fun onAudioSessionIdChanged(audioSessionId: Int) {
        audioSession = audioSessionId
    }

    private fun emit(action: String) {
        val id = player.currentMediaItem?.mediaId ?: return
        actions.add("$action\n$id")
    }

    fun buttons(left: String, right: String) {
        selected = listOf(left, right).distinct()
        updateButtons()
    }

    private fun visibleButtons(): List<String> {
        val item = player.currentMediaItem
        val music = item?.mediaMetadata?.extras?.getBoolean("podcast") != true &&
            item?.mediaId?.startsWith("radio:") != true
        return selected.filter { it in controls && (music || it.startsWith("seek")) }
    }

    private fun updateButtons() {
        val buttons = visibleButtons().mapIndexed { index, name ->
            val (icon, label) = controls.getValue(name)
            val slot = if (index == 0) CommandButton.SLOT_BACK_SECONDARY
                else CommandButton.SLOT_FORWARD_SECONDARY
            CommandButton.Builder(icon)
                .setDisplayName(label)
                .setSessionCommand(SessionCommand(name, Bundle.EMPTY))
                .setSlots(slot, CommandButton.SLOT_OVERFLOW)
                .build()
        }
        session.setCustomLayout(buttons)
        session.setMediaButtonPreferences(buttons)
    }

    fun replace(
        sources: List<MediaSource>, version: Long, index: Int, repeat: Int, preserve: Boolean
    ) {
        failure = null
        val old = player.currentMediaItemIndex
        val reuse = preserve && player.currentMediaItem?.mediaId == sources[index].mediaItem.mediaId
        if (reuse) {
            // Leave the active source attached when toggling shuffle or editing the queue.
            player.removeMediaItems(old + 1, player.mediaItemCount)
            player.removeMediaItems(0, old)
            if (index > 0) player.addMediaSources(0, sources.subList(0, index))
            if (index + 1 < sources.size) player.addMediaSources(sources.subList(index + 1, sources.size))
        } else {
            player.setMediaSources(sources, index, 0L)
            player.prepare()
            player.play()
        }
        player.repeatMode = repeat
        generation = version
        publish()
    }

    fun failed(version: Long, index: Int) {
        control("stop", 0)
        failure = longArrayOf(version, index.toLong(), 0, 0, 0, 0, -1)
        publish()
    }

    private fun refreshArtwork() {
        val item = player.currentMediaItem ?: return
        val file = item.localConfiguration?.tag as? File ?: return
        if (item.mediaMetadata.artworkUri != null || !file.isFile) return
        val metadata = item.mediaMetadata.buildUpon().setArtworkUri(Uri.fromFile(file)).build()
        player.replaceMediaItem(player.currentMediaItemIndex, item.buildUpon().setMediaMetadata(metadata).build())
    }

    override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
        if (mediaItem != null) {
            player.volume = mediaItem.mediaMetadata.extras?.getFloat("gain", 1f) ?: 1f
            main.post { refreshArtwork() }
        }
        updateButtons()
    }

    fun control(action: String, millis: Long) {
        when (action) {
            "pause" -> player.pause()
            "play" -> {
                if (player.playbackState == Player.STATE_ENDED) player.seekTo(0)
                if (player.playbackState == Player.STATE_IDLE) player.prepare()
                player.play()
            }
            "seek" -> player.seekTo(millis)
            "volume" -> player.volume = (millis / 1000f).coerceIn(0f, 1f)
            "speed" -> player.setPlaybackSpeed(millis.toFloat() / 1000f)
            "artwork" -> if (millis == generation) refreshArtwork()
            "sleep" -> {
                main.removeCallbacks(sleep)
                if (millis >= 0) main.postDelayed(sleep, millis)
            }
            "stop" -> {
                main.removeCallbacks(sleep)
                failure = null
                actions.clear()
                generation = 0
                player.stop()
                player.clearMediaItems()
                stopSelf()
            }
        }
        publish()
    }

    override fun onEvents(player: Player, events: Player.Events) = publish()

    private val tick = Runnable { publish() }

    private fun publish() {
        main.removeCallbacks(tick)
        snapshot = failure ?: longArrayOf(
            generation,
            player.currentMediaItemIndex.toLong(),
            if (player.isPlaying) 1L else 0L,
            player.currentPosition,
            player.duration.coerceAtLeast(0L),
            if (player.playbackState == Player.STATE_ENDED) 1L else 0L,
            player.playerError?.errorCode?.toLong() ?: 0L
        )
        if (player.isPlaying) main.postDelayed(tick, 200)
    }

    override fun onDestroy() {
        main.removeCallbacksAndMessages(null)
        player.removeListener(this)
        session.release()
        player.release()
        super.onDestroy()
    }

    companion object {
        const val LOCAL_BIND = "io.github.killbane1232.rustio.BIND"
    }
}

// Expose track time to controllers even when a transcoder returns a new
// zero-based stream. The raw ExoPlayer snapshot remains relative for Rust.
@UnstableApi
private class StreamClock(player: Player, private val reload: (Long) -> Unit) :
    ForwardingPlayer(player) {
    private val source get() = currentMediaItem?.mediaMetadata?.extras
    private val remote get() = source?.getBoolean("transcode") == true
    private val offset get() = source?.getLong("offset") ?: 0L
    private fun absolute(value: Long) = if (remote && value >= 0) value + offset else value
    private fun length(value: Long) = if (remote)
        source?.getLong("duration")?.takeIf { it > 0 } ?: absolute(value) else value

    override fun getCurrentPosition() = absolute(super.getCurrentPosition())
    override fun getContentPosition() = absolute(super.getContentPosition())
    override fun getBufferedPosition() = absolute(super.getBufferedPosition())
    override fun getContentBufferedPosition() = absolute(super.getContentBufferedPosition())
    override fun getDuration() = length(super.getDuration())
    override fun getContentDuration() = length(super.getContentDuration())
    override fun isCurrentMediaItemLive() = !remote && super.isCurrentMediaItemLive()
    override fun isCurrentMediaItemDynamic() = !remote && super.isCurrentMediaItemDynamic()
    override fun isCurrentMediaItemSeekable() = remote || super.isCurrentMediaItemSeekable()
    override fun getCurrentLiveOffset() = if (remote) C.TIME_UNSET else super.getCurrentLiveOffset()

    override fun getAvailableCommands(): Player.Commands {
        val commands = super.getAvailableCommands()
        if (!remote) return commands
        return commands.buildUpon().addAll(
            Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
            Player.COMMAND_SEEK_BACK,
            Player.COMMAND_SEEK_FORWARD
        ).build()
    }
    override fun isCommandAvailable(command: Int) = availableCommands.contains(command)
    override fun seekTo(positionMs: Long) {
        if (remote) reload(positionMs.coerceAtLeast(0)) else super.seekTo(positionMs)
    }
    override fun seekTo(mediaItemIndex: Int, positionMs: Long) {
        if (remote && mediaItemIndex == currentMediaItemIndex) seekTo(positionMs)
        else super.seekTo(mediaItemIndex, positionMs)
    }
    override fun seekBack() {
        if (remote) seekTo(currentPosition - 10000) else super.seekBack()
    }
    override fun seekForward() {
        if (remote) seekTo(currentPosition + 10000) else super.seekForward()
    }
}
