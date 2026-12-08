package dev.hostinggpu.app

import android.content.Context
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.network.okhttp.OkHttpNetworkFetcherFactory
import coil3.request.crossfade
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response

/** The coordinator's reply to a failed request: its status code and plain-text reason. */
class ApiError(val status: Int, message: String) : IOException(message)

private val http = OkHttpClient.Builder()
    .connectTimeout(5, TimeUnit.SECONDS)
    .readTimeout(30, TimeUnit.SECONDS)
    .build()

/** The APK is big and the tailnet can be slow, so only a stalled read fails. */
private val downloads = http.newBuilder().readTimeout(60, TimeUnit.SECONDS).build()

/** Loads Tailscale profile photos through the app's OkHttp client. */
fun photoLoader(context: PlatformContext): ImageLoader = ImageLoader.Builder(context)
    .components { add(OkHttpNetworkFetcherFactory(callFactory = { http })) }
    .crossfade(true)
    .build()

private val uploadHttp = http.newBuilder()
    .writeTimeout(120, TimeUnit.SECONDS)
    .readTimeout(120, TimeUnit.SECONDS)
    .build()

private val JSON = "application/json".toMediaType()
private val OCTET = "application/octet-stream".toMediaType()

@Serializable
private data class NewChatMessage(val text: String)

@Serializable
private data class NewChatReaction(val emoji: String)

@Serializable
private data class PauseRequest(val paused: Boolean)

@Serializable
private data class AddEngineRequest(val engine: String, val path: String, val version: String? = null)

/** Calls the coordinator's `/api` routes, the same ones web/src/lib/api.ts uses. */
class Api(rawBaseUrl: String) {
    val baseUrl: String = rawBaseUrl.trimEnd('/')
    private val root = baseUrl.toHttpUrl()
    private val api = root.newBuilder().addPathSegment("api").build()

    private suspend fun call(
        path: List<String>,
        method: String = "GET",
        body: RequestBody? = null,
        query: Map<String, String> = emptyMap(),
        client: OkHttpClient = http,
    ): String {
        val url = api.newBuilder().apply {
            path.forEach(::addPathSegment)
            query.forEach { (k, v) -> addQueryParameter(k, v) }
        }.build()
        val request = Request.Builder().url(url).method(method, body).build()
        val text = client.newCall(request).awaitString()
        // An older coordinator answers routes it doesn't know with the web app's index.html.
        if (text.startsWith("<!doctype html", ignoreCase = true)) {
            throw ApiError(404, "The coordinator doesn't have this yet. Ask its owner to update and restart it.")
        }
        return text
    }

    private suspend inline fun <reified T> get(vararg path: String, query: Map<String, String> = emptyMap()): T {
        val text = call(path.toList(), query = query)
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    fun resolve(relativeOrFull: String): String =
        if (relativeOrFull.startsWith("http://") || relativeOrFull.startsWith("https://")) {
            relativeOrFull
        } else {
            "$baseUrl/${relativeOrFull.trimStart('/')}"
        }

    suspend fun hosts(): List<HostWithRecent> = get("hosts")

    suspend fun hostHistory(id: String, minutes: Int): List<TelemetryRollup> =
        get("hosts", id, "history", query = mapOf("minutes" to minutes.toString()))

    suspend fun setHostPaused(id: String, paused: Boolean) {
        val body = CoordinatorJson.encodeToString(PauseRequest.serializer(), PauseRequest(paused))
        try {
            call(listOf("hosts", id, "pause"), method = "POST", body = body.toRequestBody(JSON))
        } catch (error: ApiError) {
            throw PAUSE_ERRORS[error.status]?.let { ApiError(error.status, it) } ?: error
        }
    }

    suspend fun addEngine(id: String, engine: String, path: String, version: String? = null): EngineInstall {
        val body = CoordinatorJson.encodeToString(AddEngineRequest.serializer(), AddEngineRequest(engine, path, version))
        val text = call(listOf("hosts", id, "engines"), method = "POST", body = body.toRequestBody(JSON))
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    suspend fun removeEngine(id: String, path: String) {
        call(listOf("hosts", id, "engines"), method = "DELETE", query = mapOf("path" to path))
    }

    suspend fun jobs(): List<Job> = get("jobs")

    suspend fun job(id: String): JobDetail = get("jobs", id)

    suspend fun taskLog(id: String): String = call(listOf("tasks", id, "log"))

    suspend fun createJob(jsonPayload: String): Job {
        val text = call(listOf("jobs"), method = "POST", body = jsonPayload.toRequestBody(JSON))
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    suspend fun missingBlobs(hashes: List<String>): List<String> {
        if (hashes.isEmpty()) return emptyList()
        val body = CoordinatorJson.encodeToString(BlobList.serializer(), BlobList(hashes))
        val text = call(listOf("blobs", "missing"), method = "POST", body = body.toRequestBody(JSON))
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString<BlobList>(text).hashes }
    }

    suspend fun uploadBlob(hash: String, bytes: ByteArray) {
        call(listOf("blobs", hash), method = "PUT", body = bytes.toRequestBody(OCTET), client = uploadHttp)
    }

    suspend fun blobBytes(hash: String, name: String? = null): ByteArray {
        val url = api.newBuilder()
            .addPathSegment("blobs")
            .addPathSegment(hash)
            .apply {
                if (name != null) addQueryParameter("name", name)
                addQueryParameter("inline", "1")
            }
            .build()
        val request = Request.Builder().url(url).get().build()
        return http.newCall(request).awaitBytes()
    }

    /** The latest chat messages, or only those after [after]. */
    suspend fun chat(after: Long?): ChatState = get("chat", query = after?.let { mapOf("after" to it.toString()) } ?: emptyMap())

    suspend fun me(): Me = get("me")

    suspend fun members(): List<Member> = get("members")

    suspend fun coordinatorInfo(): CoordinatorInfo = get("coordinator")

    suspend fun agentBuilds(): List<AgentBuild> = get("agent", "builds")

    suspend fun cliBuilds(): List<AgentBuild> = get("cli", "builds")

    suspend fun androidBuild(): AndroidBuild? {
        val text = call(listOf("android", "build")).trim()
        if (text.isEmpty() || text == "null") return null
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString<AndroidBuild>(text) }
    }

    /** Saves the coordinator's APK to [dest], reporting the fraction done when the size is known. */
    suspend fun downloadApk(dest: java.io.File, onProgress: (Float?) -> Unit) = withContext(Dispatchers.IO) {
        val call = downloads.newCall(Request.Builder().url(resolve("download/android/hosting-gpu.apk")).build())
        val job = coroutineContext[kotlinx.coroutines.Job]
        val handle = job?.invokeOnCompletion { if (it != null) call.cancel() }
        try {
            call.execute().use { response ->
                if (!response.isSuccessful) throw ApiError(response.code, "The coordinator has no app to download.")
                val body = response.body
                val total = body.contentLength().takeIf { it > 0 }
                val partial = java.io.File(dest.path + ".part")
                partial.outputStream().use { out ->
                    body.byteStream().use { input ->
                        val buffer = ByteArray(64 * 1024)
                        var done = 0L
                        while (true) {
                            val read = input.read(buffer)
                            if (read < 0) break
                            out.write(buffer, 0, read)
                            done += read
                            onProgress(total?.let { done.toFloat() / it })
                        }
                    }
                }
                if (!partial.renameTo(dest)) throw IOException("Couldn't save the update.")
            }
        } finally {
            handle?.dispose()
        }
    }

    suspend fun services(): List<Service> = get("services")

    suspend fun service(id: String): Service = get("services", id)

    /** Creates a service, or redeploys [id] with the new settings. */
    suspend fun saveService(id: String?, request: CreateService): Service {
        val body = CoordinatorJson.encodeToString(CreateService.serializer(), request).toRequestBody(JSON)
        val text = if (id == null) {
            call(listOf("services"), method = "POST", body = body)
        } else {
            call(listOf("services", id), method = "PUT", body = body)
        }
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    /** [action] is `start`, `stop` or `restart`. */
    suspend fun serviceAction(id: String, action: String): Service {
        val text = call(listOf("services", id, action), method = "POST", body = ByteArray(0).toRequestBody())
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    suspend fun deleteService(id: String) {
        call(listOf("services", id), method = "DELETE")
    }

    /** The container's newest output, read from its host, with Docker's timestamp on each line. */
    suspend fun serviceLogs(id: String, tail: Int = 300): String =
        call(listOf("services", id, "logs"), query = mapOf("tail" to tail.toString()))

    /** A job that has already ended (409) needs no cancel, so that is not an error. */
    suspend fun cancelJob(id: String) {
        try {
            call(listOf("jobs", id, "cancel"), method = "POST", body = ByteArray(0).toRequestBody())
        } catch (error: ApiError) {
            if (error.status == 409) return
            throw CANCEL_ERRORS[error.status]?.let { ApiError(error.status, it) } ?: error
        }
    }

    /** Throws [java.io.InterruptedIOException] on a timeout, after which the coordinator may still have stored it. */
    suspend fun sendChat(text: String): ChatMessage {
        val body = CoordinatorJson.encodeToString(NewChatMessage.serializer(), NewChatMessage(text))
        val reply = call(listOf("chat"), method = "POST", body = body.toRequestBody(JSON))
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(reply) }
    }

    /** Adds this person's [emoji] to message [id], or takes it back. Returns the message's reactions. */
    suspend fun reactChat(id: Long, emoji: String): List<ChatReaction> {
        val body = CoordinatorJson.encodeToString(NewChatReaction.serializer(), NewChatReaction(emoji))
        val reply = call(listOf("chat", id.toString(), "reactions"), method = "POST", body = body.toRequestBody(JSON))
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(reply) }
    }
}

private val CANCEL_ERRORS = mapOf(
    403 to "Only the job's submitter can cancel it.",
    404 to "This job no longer exists.",
)

private val PAUSE_ERRORS = mapOf(
    403 to "Only the host's owner can pause it.",
    404 to "This host no longer exists.",
    409 to "This host is offline.",
    503 to "The host's agent isn't responding. Try again in a few seconds.",
)

private suspend fun Call.awaitString(): String = awaitBytes().toString(Charsets.UTF_8)

/** Runs the call on OkHttp's threads and cancels it, body read included, when the coroutine is cancelled. */
private suspend fun Call.awaitBytes(): ByteArray = suspendCancellableCoroutine { continuation ->
    continuation.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) = continuation.resumeWithException(e)

        override fun onResponse(call: Call, response: Response) {
            val bytes = try {
                response.use { it.body.bytes() }
            } catch (e: IOException) {
                return continuation.resumeWithException(e)
            }
            if (response.isSuccessful) {
                continuation.resume(bytes)
            } else {
                val text = bytes.toString(Charsets.UTF_8).trim()
                continuation.resumeWithException(
                    ApiError(response.code, text.ifEmpty { "${response.code} ${response.message}" }),
                )
            }
        }
    })
}

private val Context.settings by preferencesDataStore("settings")
private val COORDINATOR_URL = stringPreferencesKey("coordinator_url")
private val THEME_MODE = stringPreferencesKey("theme_mode")

/** `url` is null until the user saves one. */
data class SavedUrl(val url: String?)

class Settings(private val context: Context) {
    val coordinatorUrl: Flow<SavedUrl> = context.settings.data.map { SavedUrl(it[COORDINATOR_URL]) }

    suspend fun setCoordinatorUrl(url: String) {
        context.settings.edit { it[COORDINATOR_URL] = url }
    }

    val themeMode: Flow<ThemeMode> = context.settings.data.map { prefs ->
        ThemeMode.entries.firstOrNull { it.name == prefs[THEME_MODE] } ?: ThemeMode.System
    }

    suspend fun setThemeMode(mode: ThemeMode) {
        context.settings.edit { it[THEME_MODE] = mode.name }
    }
}

/** Returns `scheme://host[:port]` to store, dropping any path pasted from the browser, or null when it is not an http(s) URL. */
fun normalizeCoordinatorUrl(input: String): String? {
    val trimmed = input.trim()
    val withScheme = if ("://" in trimmed) trimmed else "http://$trimmed"
    val url = runCatching { withScheme.toHttpUrl() }.getOrNull() ?: return null
    return url.newBuilder().username("").password("").encodedPath("/").query(null).fragment(null).build()
        .toString().trimEnd('/')
}
