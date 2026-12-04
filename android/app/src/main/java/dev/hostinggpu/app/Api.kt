package dev.hostinggpu.app

import android.content.Context
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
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

/** The coordinator answers a first Improve post only once `t3 thread start` returns, after up to 300 s. */
private val improveHttp = http.newBuilder()
    .readTimeout(330, TimeUnit.SECONDS)
    .build()

private val JSON = "application/json".toMediaType()

@Serializable
private data class ImprovePrompt(val message: String)

/** Calls the coordinator's `/api` routes, the same ones web/src/lib/api.ts uses. */
class Api(baseUrl: String) {
    private val api = baseUrl.trimEnd('/').toHttpUrl().newBuilder().addPathSegment("api").build()

    private suspend fun call(path: List<String>, body: RequestBody? = null, client: OkHttpClient = http): String {
        val url = api.newBuilder().apply { path.forEach(::addPathSegment) }.build()
        val request = Request.Builder().url(url).apply { if (body != null) post(body) }.build()
        return client.newCall(request).await()
    }

    private suspend inline fun <reified T> get(vararg path: String): T {
        val text = call(path.toList())
        return withContext(Dispatchers.Default) { CoordinatorJson.decodeFromString(text) }
    }

    suspend fun hosts(): List<HostWithRecent> = get("hosts")

    suspend fun jobs(): List<Job> = get("jobs")

    suspend fun job(id: String): JobDetail = get("jobs", id)

    suspend fun improve(): ImproveState = get("improve")

    suspend fun me(): Me = get("me")

    /** A job that has already ended (409) needs no cancel, so that is not an error. */
    suspend fun cancelJob(id: String) {
        try {
            call(listOf("jobs", id, "cancel"), ByteArray(0).toRequestBody())
        } catch (error: ApiError) {
            if (error.status == 409) return
            throw CANCEL_ERRORS[error.status]?.let { ApiError(error.status, it) } ?: error
        }
    }

    /** Throws [java.io.InterruptedIOException] on a timeout, after which the coordinator may still deliver it. */
    suspend fun sendImprove(message: String) {
        val body = CoordinatorJson.encodeToString(ImprovePrompt.serializer(), ImprovePrompt(message))
        call(listOf("improve"), body.toRequestBody(JSON), improveHttp)
    }
}

private val CANCEL_ERRORS = mapOf(
    403 to "Only the job's submitter can cancel it.",
    404 to "This job no longer exists.",
)

/** Runs the call on OkHttp's threads and cancels it, body read included, when the coroutine is cancelled. */
private suspend fun Call.await(): String = suspendCancellableCoroutine { continuation ->
    continuation.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) = continuation.resumeWithException(e)

        override fun onResponse(call: Call, response: Response) {
            val text = try {
                response.use { it.body.string() }
            } catch (e: IOException) {
                return continuation.resumeWithException(e)
            }
            if (response.isSuccessful) {
                continuation.resume(text)
            } else {
                continuation.resumeWithException(
                    ApiError(response.code, text.trim().ifEmpty { "${response.code} ${response.message}" }),
                )
            }
        }
    })
}

private val Context.settings by preferencesDataStore("settings")
private val COORDINATOR_URL = stringPreferencesKey("coordinator_url")

/** `url` is null until the user saves one. */
data class SavedUrl(val url: String?)

class Settings(private val context: Context) {
    val coordinatorUrl: Flow<SavedUrl> = context.settings.data.map { SavedUrl(it[COORDINATOR_URL]) }

    suspend fun setCoordinatorUrl(url: String) {
        context.settings.edit { it[COORDINATOR_URL] = url }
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
