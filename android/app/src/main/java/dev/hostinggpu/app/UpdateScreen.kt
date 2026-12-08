package dev.hostinggpu.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings as AndroidSettings
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import java.io.File
import java.io.IOException
import kotlinx.coroutines.launch

/** How often a running app asks the coordinator for a newer build. It also asks each time it comes back to the front. */
private const val UPDATE_CHECK_MS = 5 * 60_000L

/**
 * Whether the app at [installed] must update to [build]. Local builds are version 0 and never do,
 * nor does anyone when the coordinator does not know its APK's version.
 */
fun needsUpdate(installed: Int, build: AndroidBuild?): Boolean {
    val latest = build?.versionCode ?: return false
    return installed > 0 && latest > installed
}

/** Shows [content], or a screen that blocks the app until it installs the coordinator's newer build. */
@Composable
fun UpdateGate(api: Api?, content: @Composable () -> Unit) {
    val build = rememberPolled(api, intervalMs = { UPDATE_CHECK_MS }) { api?.androidBuild() }
    val latest = build.data
    if (api != null && needsUpdate(BuildConfig.VERSION_CODE, latest)) {
        UpdateScreen(api, latest?.versionCode ?: 0)
    } else {
        content()
    }
}

private sealed interface UpdateStep {
    data object Ready : UpdateStep
    data class Downloading(val fraction: Float?) : UpdateStep
    /** Android needs this app allowed to install apps first. */
    data object NeedsPermission : UpdateStep
    data class Failed(val message: String) : UpdateStep
}

@Composable
fun UpdateScreen(api: Api, latest: Long) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var step by remember { mutableStateOf<UpdateStep>(UpdateStep.Ready) }

    fun update() {
        if (!context.packageManager.canRequestPackageInstalls()) {
            step = UpdateStep.NeedsPermission
            context.startActivity(
                Intent(AndroidSettings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}")),
            )
            return
        }
        step = UpdateStep.Downloading(null)
        scope.launch {
            try {
                val apk = File(context.cacheDir, "updates").apply { mkdirs() }.resolve("hosting-gpu.apk")
                api.downloadApk(apk) { step = UpdateStep.Downloading(it) }
                install(context, apk)
                step = UpdateStep.Ready
            } catch (failure: IOException) {
                step = UpdateStep.Failed("Couldn't download the update. ${failure.message ?: failure}")
            }
        }
    }

    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).windowInsetsPadding(WindowInsets.systemBars),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Box(
                Modifier.size(64.dp).clip(CircleShape).background(farmColors.busy.copy(alpha = 0.15f)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(painterResource(R.drawable.ic_download), null, Modifier.size(28.dp), tint = farmColors.busyFg)
            }
            Text("Update required", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold)
            Text(
                "A newer version (0.1.$latest) is on the coordinator. Install it to keep using the app. " +
                    "You're on 0.1.${BuildConfig.VERSION_CODE}.",
                color = farmColors.mutedForeground,
                textAlign = TextAlign.Center,
                style = MaterialTheme.typography.bodyMedium,
            )
            when (val current = step) {
                is UpdateStep.Downloading -> {
                    if (current.fraction == null) {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    } else {
                        LinearProgressIndicator({ current.fraction }, Modifier.fillMaxWidth())
                    }
                    Muted("Downloading…")
                }
                else -> {
                    if (current is UpdateStep.NeedsPermission) {
                        Muted("Allow installs from this app, then come back and tap Update.", maxLines = 3, textAlign = TextAlign.Center)
                    }
                    if (current is UpdateStep.Failed) ErrorNote(current.message)
                    Button(
                        onClick = ::update,
                        modifier = Modifier.fillMaxWidth().height(48.dp),
                        shape = RoundedCornerShape(14.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = MaterialTheme.colorScheme.primary,
                            contentColor = MaterialTheme.colorScheme.onPrimary,
                        ),
                    ) {
                        Text(if (current is UpdateStep.Failed) "Try again" else "Update", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
    }
}

/** Hands the downloaded APK to Android's package installer, which asks the person to confirm. */
private fun install(context: Context, apk: File) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", apk)
    context.startActivity(
        Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
    )
}
