package dev.hostinggpu.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import java.io.InterruptedIOException
import kotlinx.coroutines.launch

/** A message sent from this phone, tagged `[from <login>] ` as the coordinator stores it, that the thread lacks. */
data class Pending(val id: Long, val text: String, val occurrence: Int)

/**
 * Messages sent from this phone, each shown until the thread holds [Pending.occurrence] copies of its text, as on
 * the web. The occurrences count against [history]. The coordinator returns only the last 100 messages, so [sync]
 * stops counting copies that scrolled out of that window.
 */
data class Outbox(
    val threadId: String? = null,
    val history: List<ImproveMessage> = emptyList(),
    val pending: List<Pending> = emptyList(),
    private val nextId: Long = 0,
) {
    fun add(text: String): Pair<Outbox, Pending> {
        val sent = Pending(nextId, text, history.copiesOf(text) + pending.count { it.text == text } + 1)
        return copy(pending = pending + sent, nextId = nextId + 1) to sent
    }

    fun remove(sent: Pending) = copy(pending = pending.filterNot { it.id == sent.id })

    fun sync(state: ImproveState): Outbox {
        val thread = state.thread
        val next = thread?.messages.orEmpty()
        if (threadId != null && thread?.threadId != threadId) {
            return Outbox(thread?.threadId, next, emptyList(), nextId)
        }
        val gone = history.take(scrolledOut(history, next))
        val kept = pending
            .map { it.copy(occurrence = it.occurrence - gone.copiesOf(it.text)) }
            .filter { next.copiesOf(it.text) < it.occurrence }
        return copy(threadId = thread?.threadId, history = next, pending = kept)
    }
}

private fun List<ImproveMessage>.copiesOf(text: String) = count { it.role == ImproveRole.User && it.text == text }

/** User messages never change, but T3 may still be writing the last reply, so replies match by role alone. */
private fun ImproveMessage.shape(): Any = if (role == ImproveRole.User) text else role

/** How many of [old]'s first messages left the window: the fewest whose removal leaves a prefix of [new]. */
private fun scrolledOut(old: List<ImproveMessage>, new: List<ImproveMessage>): Int {
    val before = old.map { it.shape() }
    val after = new.map { it.shape() }
    return before.indices.firstOrNull { dropped ->
        val rest = before.size - dropped
        rest <= after.size && before.subList(dropped, before.size) == after.subList(0, rest)
    } ?: before.size
}

@Composable
fun ImproveScreen(
    api: Api,
    contentPadding: PaddingValues,
    onConnectors: () -> Unit = {},
    onSettings: () -> Unit = {},
) {
    // T3 may still report idle right after a send, so poll fast for a while, as the web does.
    var fastUntil by remember { mutableLongStateOf(0L) }
    var login by remember(api) { mutableStateOf<String?>(null) }
    var outbox by remember(api) { mutableStateOf(Outbox()) }
    val state = rememberPolled(api, intervalMs = { state: ImproveState? ->
        if (improveStatus(state?.thread?.status) == "Working" || System.currentTimeMillis() < fastUntil) 3_000 else 15_000
    }) {
        // The composer shows only once the thread loads, so the login is known by the time anyone can send.
        login = login ?: api.me().login
        api.improve().also { outbox = outbox.sync(it) }
    }
    val draft = rememberTextFieldState()
    var sending by remember { mutableStateOf(false) }
    var sendError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    ImproveContent(
        state = state.data,
        error = state.error,
        me = login,
        pending = outbox.pending,
        draft = draft,
        sending = sending,
        sendError = sendError,
        contentPadding = contentPadding,
        onConnectors = onConnectors,
        onSettings = onSettings,
        onSend = send@{
            val text = draft.text.trim().toString()
            val me = login
            if (text.isEmpty() || sending || me == null) return@send
            val (next, sent) = outbox.add("[from $me] $text")
            outbox = next
            draft.clearText()
            sending = true
            sendError = null
            scope.launch {
                try {
                    api.sendImprove(text)
                    fastUntil = System.currentTimeMillis() + 30_000
                } catch (timeout: InterruptedIOException) {
                    // The coordinator keeps going after the request drops, so the message stays pending.
                    fastUntil = System.currentTimeMillis() + 30_000
                    sendError = "T3 is taking a while to answer. Your message may still arrive, so wait before sending it again."
                } catch (failure: IOException) {
                    outbox = outbox.remove(sent)
                    draft.setTextAndPlaceCursorAtEnd(text)
                    sendError = failure.message ?: failure.toString()
                } finally {
                    sending = false
                    state.refresh()
                }
            }
        },
    )
}

/** [me] is this phone's login, which marks the messages it sent. */
@Composable
fun ImproveContent(
    state: ImproveState?,
    error: String?,
    me: String?,
    pending: List<Pending>,
    draft: TextFieldState,
    sending: Boolean,
    sendError: String?,
    contentPadding: PaddingValues,
    onConnectors: () -> Unit = {},
    onSettings: () -> Unit = {},
    onSend: () -> Unit,
) {
    val thread = state?.thread
    val messages = thread?.messages.orEmpty()
    val status = if (sending) "Working" else improveStatus(thread?.status)
    val working = state?.available == true && status == "Working"
    val list = rememberLazyListState()
    val count = messages.size + pending.size
    LaunchedEffect(count) { if (count > 0) list.animateScrollToItem(count) }
    // The composer floats above the nav, or above the keyboard while it is open.
    val composerBottom = maxOf(
        contentPadding.calculateBottomPadding() + 12.dp,
        WindowInsets.ime.asPaddingValues().calculateBottomPadding() + 8.dp,
    )
    var composerHeight by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    val background = MaterialTheme.colorScheme.background

    Box(Modifier.fillMaxSize().padding(top = contentPadding.calculateTopPadding())) {
        Column(Modifier.fillMaxSize()) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                if (state?.available == true) {
                    val busy = status == "Working"
                    Pill(
                        Tone(
                            status,
                            if (busy) farmColors.busy else farmColors.mutedForeground,
                            if (busy) farmColors.busyFg else farmColors.mutedForeground,
                        ),
                    )
                } else {
                    Box(Modifier.size(1.dp))
                }
                TopGlassActions(onConnectors = onConnectors, onSettings = onSettings)
            }
            LazyColumn(
                Modifier.weight(1f).fillMaxWidth(),
                list,
                PaddingValues(
                    start = 16.dp,
                    end = 16.dp,
                    top = 16.dp,
                    bottom = composerBottom + with(density) { composerHeight.toDp() } + 12.dp,
                ),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (error != null) item { ErrorNote("Couldn't load the thread. $error") }
                when {
                    state == null -> if (error == null) item { Muted("Loading conversation…") }
                    !state.available -> item { Muted("Improve isn't set up on this coordinator.", maxLines = 3) }
                    count == 0 -> item {
                        Muted(
                            "Ask T3 Code to fix a bug or improve the dashboard. Everyone on the tailnet can follow " +
                                "the conversation. Changes land through pull requests the project owner merges.",
                            maxLines = 6,
                        )
                    }
                }
                items(messages) { message -> MessageRow(message, me, pending = false) }
                items(pending, key = { it.id }) { sent -> MessageRow(ImproveMessage(ImproveRole.User, sent.text), me, pending = true) }
                if (working) item { WorkingRow() }
            }
        }
        if (state?.available == true) {
            Column(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    // Messages fade out behind the composer instead of showing between it and the nav.
                    .background(Brush.verticalGradient(0f to background.copy(alpha = 0f), 0.25f to background))
                    .padding(top = 24.dp, bottom = composerBottom)
                    .onSizeChanged { composerHeight = it.height }
                    .padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                sendError?.let { ErrorNote(it) }
                Composer(draft, sending, onSend)
            }
        }
    }
}

@Composable
private fun Composer(draft: TextFieldState, sending: Boolean, onSend: () -> Unit) {
    val shape = RoundedCornerShape(24.dp)
    val label = "Suggest a fix or improvement"
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, MaterialTheme.colorScheme.outline, shape)
            .padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        val text = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface)
        BasicTextField(
            draft,
            Modifier.weight(1f).padding(vertical = 8.dp).semantics { contentDescription = label },
            enabled = !sending,
            textStyle = text,
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = 5),
            cursorBrush = SolidColor(MaterialTheme.colorScheme.onSurface),
            decorator = { field ->
                Box {
                    if (draft.text.isEmpty()) Text("$label…", style = text, color = farmColors.mutedForeground, maxLines = 1)
                    field()
                }
            },
        )
        FilledIconButton(
            onSend,
            Modifier.size(40.dp),
            enabled = !sending && draft.text.isNotBlank(),
            shape = CircleShape,
        ) {
            Icon(painterResource(R.drawable.ic_arrow_up), "Send", Modifier.size(18.dp))
        }
    }
}

@Composable
private fun WorkingRow() {
    Row(
        Modifier.padding(start = 32.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
            listOf(1f, 0.6f, 0.3f).forEach { StatusDot(farmColors.busy.copy(alpha = it), 5.dp) }
        }
        Muted("T3 Code is working…")
    }
}

@Composable
private fun MessageRow(message: ImproveMessage, me: String?, pending: Boolean) {
    val (sender, text) = improveSender(message)
    val user = message.role == ImproveRole.User
    val body = MaterialTheme.typography.bodyMedium
    if (user && (pending || sender == me)) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                text,
                Modifier
                    .fillMaxWidth(0.8f)
                    .wrapContentWidth(Alignment.End)
                    .clip(RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp))
                    .background(farmColors.selected)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                style = body,
            )
            Muted(if (pending) "You · Pending" else "You")
        }
        return
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(
            Modifier
                .size(24.dp)
                .clip(if (user) CircleShape else RoundedCornerShape(7.dp))
                .background(if (user) farmColors.selected else MaterialTheme.colorScheme.surfaceContainerHigh)
                .border(1.dp, if (user) Color.Transparent else farmColors.border, if (user) CircleShape else RoundedCornerShape(7.dp)),
            contentAlignment = Alignment.Center,
        ) {
            if (user) {
                Text(sender.take(1).uppercase(), fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            } else {
                Icon(painterResource(R.drawable.ic_bot), null, Modifier.size(14.dp), tint = farmColors.accent)
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(sender, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                message.createdAt?.let { ts ->
                    val short = ts.substringAfter('T', "").take(5)
                    if (short.isNotEmpty()) Muted(short)
                }
            }
            if (user) {
                Text(
                    text,
                    Modifier
                        .fillMaxWidth(0.92f)
                        .wrapContentWidth(Alignment.Start)
                        .clip(RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp))
                        .background(MaterialTheme.colorScheme.surfaceContainer)
                        .border(1.dp, farmColors.border, RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp))
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    style = body,
                )
            } else {
                Text(text, style = body.copy(lineHeight = 21.sp))
                val prLinks = extractPrLinks(text)
                if (prLinks.isNotEmpty()) {
                    val context = LocalContext.current
                    Row(
                        Modifier.padding(top = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        prLinks.forEach { (number, url) ->
                            Row(
                                Modifier
                                    .clip(RoundedCornerShape(9.dp))
                                    .background(farmColors.accent.copy(alpha = 0.14f))
                                    .border(1.dp, farmColors.accent.copy(alpha = 0.28f), RoundedCornerShape(9.dp))
                                    .clickable { openExternalUrl(context, url) }
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                Num("PR #$number", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = farmColors.accent)
                                Icon(painterResource(R.drawable.ic_external), null, Modifier.size(12.dp), tint = farmColors.accent)
                            }
                        }
                    }
                }
            }
        }
    }
}

private val PR_URL_REGEX = Regex("""https://github\.com/[^\s)]+/pull/(\d+)""")

/** Extracts unique `(number, url)` pairs from GitHub PR links in an assistant reply. */
fun extractPrLinks(text: String): List<Pair<String, String>> =
    PR_URL_REGEX.findAll(text)
        .map { it.groupValues[1] to it.value }
        .distinctBy { it.second }
        .toList()
