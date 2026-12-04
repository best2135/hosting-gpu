package dev.hostinggpu.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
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
fun ImproveScreen(api: Api, contentPadding: PaddingValues) {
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
    var draft by rememberSaveable { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var sendError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    ImproveContent(
        state.data,
        state.error,
        outbox.pending,
        draft,
        { draft = it },
        sending,
        sendError,
        contentPadding,
        onSend = send@{
            val text = draft.trim()
            val me = login
            if (text.isEmpty() || sending || me == null) return@send
            val (next, sent) = outbox.add("[from $me] $text")
            outbox = next
            draft = ""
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
                    draft = text
                    sendError = failure.message ?: failure.toString()
                } finally {
                    sending = false
                    state.refresh()
                }
            }
        },
    )
}

@Composable
fun ImproveContent(
    state: ImproveState?,
    error: String?,
    pending: List<Pending>,
    draft: String,
    onDraft: (String) -> Unit,
    sending: Boolean,
    sendError: String?,
    contentPadding: PaddingValues,
    onSend: () -> Unit,
) {
    val thread = state?.thread
    val messages = thread?.messages.orEmpty()
    val status = if (sending) "Working" else improveStatus(thread?.status)
    val list = rememberLazyListState()
    val count = messages.size + pending.size
    LaunchedEffect(count) { if (count > 0) list.animateScrollToItem(count) }

    Column(Modifier.fillMaxSize().padding(contentPadding).imePadding()) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Improve", style = MaterialTheme.typography.headlineSmall)
                Muted(thread?.title ?: "Shared T3 Code thread for hosting-gpu")
            }
            if (state?.available == true) {
                val busy = status == "Working"
                Pill(status, if (busy) farmColors.busy else farmColors.mutedForeground,
                    if (busy) farmColors.busyFg else farmColors.mutedForeground)
            }
        }
        HorizontalDivider(color = farmColors.border)
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth(),
            list,
            PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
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
            items(messages) { message -> MessageRow(message, pending = false) }
            items(pending, key = { it.id }) { sent -> MessageRow(ImproveMessage(ImproveRole.User, sent.text), pending = true) }
        }
        if (state?.available == true) {
            HorizontalDivider(color = farmColors.border)
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        draft,
                        onDraft,
                        Modifier.weight(1f),
                        enabled = !sending,
                        placeholder = { Text("Suggest a fix or improvement…") },
                        maxLines = 5,
                        shape = RoundedCornerShape(12.dp),
                    )
                    FilledIconButton(onSend, Modifier.size(52.dp), enabled = !sending && draft.isNotBlank()) {
                        Icon(painterResource(R.drawable.ic_arrow_up), "Send")
                    }
                }
                sendError?.let { Text(it, color = farmColors.failed, style = MaterialTheme.typography.bodySmall) }
            }
        }
    }
}

@Composable
private fun MessageRow(message: ImproveMessage, pending: Boolean) {
    val (sender, text) = improveSender(message)
    val user = message.role == ImproveRole.User
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(
            Modifier
                .size(32.dp)
                .clip(RoundedCornerShape(8.dp))
                .background(if (user) farmColors.muted else MaterialTheme.colorScheme.primary.copy(alpha = 0.12f)),
            contentAlignment = Alignment.Center,
        ) {
            if (user) {
                Text(sender.take(1).uppercase(), fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            } else {
                Icon(painterResource(R.drawable.ic_bot), null, Modifier.size(16.dp))
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(sender, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                if (pending) Muted("Pending")
            }
            val bubble = if (user) {
                Modifier.clip(RoundedCornerShape(10.dp)).background(farmColors.muted).padding(horizontal = 12.dp, vertical = 6.dp)
            } else {
                Modifier
            }
            Text(text, bubble, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
