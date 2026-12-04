package dev.hostinggpu.app

import android.content.Context
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody

/** The coordinator's reply to a failed request: its status code and plain-text reason. */
class ApiError(val status: Int, message: String) : IOException(message)

private val http = OkHttpClient.Builder()
    .connectTimeout(5, TimeUnit.SECONDS)
    .readTimeout(30, TimeUnit.SECONDS)
    .build()

private val JSON = "application/json".toMediaType()

@Serializable
private data class ImprovePrompt(val message: String)

/** Calls the coordinator's `/api` routes, the same ones web/src/lib/api.ts uses. */
class Api(baseUrl: String) {
    private val api = baseUrl.trimEnd('/').toHttpUrl().newBuilder().addPathSegment("api").build()

    private suspend fun call(path: List<String>, body: RequestBody? = null): String = withContext(Dispatchers.IO) {
        val url = api.newBuilder().apply { path.forEach(::addPathSegment) }.build()
        val request = Request.Builder().url(url).apply { if (body != null) post(body) }.build()
        http.newCall(request).execute().use { response ->
            val text = response.body.string()
            if (!response.isSuccessful) {
                throw ApiError(response.code, text.trim().ifEmpty { "${response.code} ${response.message}" })
            }
            text
        }
    }

    private suspend inline fun <reified T> get(vararg path: String): T =
        CoordinatorJson.decodeFromString(call(path.toList()))

    suspend fun hosts(): List<HostWithRecent> = get("hosts")

    suspend fun jobs(): List<Job> = get("jobs")

    suspend fun job(id: String): JobDetail = get("jobs", id)

    suspend fun improve(): ImproveState = get("improve")

    suspend fun cancelJob(id: String) {
        try {
            call(listOf("jobs", id, "cancel"), ByteArray(0).toRequestBody())
        } catch (error: ApiError) {
            throw CANCEL_ERRORS[error.status]?.let { ApiError(error.status, it) } ?: error
        }
    }

    suspend fun sendImprove(message: String) {
        val body = CoordinatorJson.encodeToString(ImprovePrompt.serializer(), ImprovePrompt(message))
        call(listOf("improve"), body.toRequestBody(JSON))
    }
}

private val CANCEL_ERRORS = mapOf(
    403 to "Only the job's submitter can cancel it.",
    404 to "This job no longer exists.",
    409 to "This job has already ended.",
)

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

/** Returns the URL to store, or null when it is not an http(s) URL. */
fun normalizeCoordinatorUrl(input: String): String? {
    val trimmed = input.trim().trimEnd('/')
    val withScheme = if ("://" in trimmed) trimmed else "http://$trimmed"
    return runCatching { withScheme.toHttpUrl() }.getOrNull()?.let { withScheme }
}
