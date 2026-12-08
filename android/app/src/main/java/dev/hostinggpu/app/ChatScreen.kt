package dev.hostinggpu.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.IOException
import java.io.InterruptedIOException
import java.text.DateFormat
import java.util.Calendar
import kotlinx.coroutines.launch

/** Tagging the bot with this sends a chat message to T3 Code. Mirrors `HANDLE` in crates/coordinator/src/chat.rs. */
const val BOT_HANDLE = "@t3"
private const val BOT_NAME = "T3 Code"
private const val WORD = """[\p{L}\p{N}_]"""

/** The handle in any case, not inside a word or an email address, as the coordinator matches it. */
private val MENTION = Regex("""(?<!$WORD)$BOT_HANDLE(?!$WORD)""", RegexOption.IGNORE_CASE)

fun mentionRanges(text: CharSequence): List<IntRange> = MENTION.findAll(text).map { it.range }.toList()

/** Where the `@` word that ends at [caret] starts, if it could still become the bot's handle. */
fun mentionStart(text: CharSequence, caret: Int): Int? {
    val word = Regex("""(?:^|\s)(@$WORD*)$""").find(text.subSequence(0, caret))?.groupValues?.get(1) ?: return null
    return if (BOT_HANDLE.startsWith(word.lowercase())) caret - word.length else null
}

/** A message sent from this phone that the coordinator has not confirmed yet. */
data class Pending(val id: Long, val text: String)

/**
 * The chat as this phone knows it: messages oldest first, plus its own sends in flight. Only polls move [cursor],
 * since a message this phone sent can be newer than others it has not fetched yet.
 */
data class ChatLog(
    val messages: List<ChatMessage> = emptyList(),
    val cursor: Long? = null,
    val pending: List<Pending> = emptyList(),
    private val nextId: Long = 0,
) {
    fun received(page: List<ChatMessage>): ChatLog {
        val last = page.lastOrNull() ?: return this
        return copy(messages = merge(page), cursor = maxOf(cursor ?: 0, last.id))
    }

    fun add(text: String): Pair<ChatLog, Pending> {
        val sent = Pending(nextId, text)
        return copy(pending = pending + sent, nextId = nextId + 1) to sent
    }

    fun sent(entry: Pending, message: ChatMessage) = copy(messages = merge(listOf(message)), pending = pending - entry)

    fun failed(entry: Pending) = copy(pending = pending - entry)

    private fun merge(incoming: List<ChatMessage>) = (messages + incoming).associateBy { it.id }.values.sortedBy { it.id }
}

/** Whether [message] starts a new run, rather than continuing the previous sender's recent one. */
fun startsGroup(message: ChatMessage, previous: ChatMessage?): Boolean =
    previous == null || previous.author != message.author || message.createdAtMs - previous.createdAtMs > 5 * 60_000

private fun formatChatTime(ms: Long, now: Long): String {
    val time = DateFormat.getTimeInstance(DateFormat.SHORT).format(ms)
    val day = { at: Long -> Calendar.getInstance().apply { timeInMillis = at }.let { it.get(Calendar.YEAR) * 400 + it.get(Calendar.DAY_OF_YEAR) } }
    return if (day(ms) == day(now)) time else "${DateFormat.getDateInstance(DateFormat.MEDIUM).format(ms)}, $time"
}

private fun withMentions(text: String, chip: SpanStyle): AnnotatedString = buildAnnotatedString {
    append(text)
    mentionRanges(text).forEach { addStyle(chip, it.first, it.last + 1) }
}

@Composable
private fun mentionChip(onPrimary: Boolean = false): SpanStyle =
    if (onPrimary) {
        SpanStyle(background = MaterialTheme.colorScheme.onPrimary.copy(alpha = 0.2f), fontWeight = FontWeight.Medium)
    } else {
        SpanStyle(color = farmColors.busyFg, background = farmColors.busy.copy(alpha = 0.16f), fontWeight = FontWeight.Medium)
    }

@Composable
fun ChatScreen(
    api: Api,
    contentPadding: PaddingValues,
    topBar: TopBarState,
) {
    var login by remember(api) { mutableStateOf<String?>(null) }
    var log by remember(api) { mutableStateOf(ChatLog()) }
    var reactions by remember(api) { mutableStateOf<Map<Long, List<ChatReaction>>>(emptyMap()) }
    val state = rememberPolled(api, intervalMs = { 2_000 }) {
        // The composer shows only once the chat loads, so the login is known by the time anyone can send.
        login = login ?: api.me().login
        api.chat(log.cursor).also {
            log = log.received(it.messages)
            reactions = it.reactions.groupBy { reaction -> reaction.messageId }
        }
    }
    val members = rememberPolled(api, intervalMs = { 30_000 }) { api.members().associateBy { it.login } }
    val draft = rememberTextFieldState()
    var sendError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    ChatContent(
        messages = log.messages,
        bot = state.data?.bot,
        error = state.error,
        me = login,
        members = members.data.orEmpty(),
        pending = log.pending,
        draft = draft,
        sendError = sendError,
        contentPadding = contentPadding,
        topBar = topBar,
        reactions = reactions,
        onReact = { id, emoji ->
            sendError = null
            scope.launch {
                try {
                    reactions = reactions + (id to api.reactChat(id, emoji))
                } catch (failure: IOException) {
                    sendError = "Couldn't react with $emoji. ${failure.message ?: failure}"
                }
            }
        },
        onSend = send@{
            val text = draft.text.trim().toString()
            if (text.isEmpty() || login == null) return@send
            val (next, entry) = log.add(text)
            log = next
            draft.clearText()
            sendError = null
            scope.launch {
                try {
                    log = log.sent(entry, api.sendChat(text))
                } catch (timeout: InterruptedIOException) {
                    log = log.failed(entry)
                    sendError = "The coordinator is slow to answer. Your message may still arrive, so wait before sending it again."
                } catch (failure: IOException) {
                    log = log.failed(entry)
                    sendError = "Couldn't send “$text”. ${failure.message ?: failure}"
                }
                state.refresh()
            }
        },
    )
}

/** [me] is this phone's login, which marks the messages it sent. A null [bot] means the chat has not loaded. */
@Composable
fun ChatContent(
    messages: List<ChatMessage>,
    bot: ChatBot?,
    error: String?,
    me: String?,
    members: Map<String, Member>,
    pending: List<Pending>,
    draft: TextFieldState,
    sendError: String?,
    contentPadding: PaddingValues,
    topBar: TopBarState,
    now: Long = System.currentTimeMillis(),
    reactions: Map<Long, List<ChatReaction>> = emptyMap(),
    onReact: (Long, String) -> Unit = { _, _ -> },
    onSend: () -> Unit,
) {
    val nameOf = { login: String ->
        if (login == me) {
            "You"
        } else {
            members[login]?.displayName?.ifBlank { null } ?: messages.firstOrNull { it.author == login }?.displayName ?: login
        }
    }
    val list = rememberLazyListState()
    val count = messages.size + pending.size
    LaunchedEffect(count, bot) { if (count > 0) list.animateScrollToItem(count) }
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
            Box(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp, bottom = 4.dp)) {
                TopBar(topBar) {
                    // The status sits beside the title, and drops under it when both don't fit between the corners.
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                        itemVerticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Chat", style = MaterialTheme.typography.headlineSmall, maxLines = 1)
                        if (bot != null) BotStatus(bot)
                    }
                }
            }
            LazyColumn(
                Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    // Older messages fade out at the header's edge instead of being cut off under it.
                    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
                    .drawWithContent {
                        drawContent()
                        val fade = 16.dp.toPx() / size.height
                        drawRect(Brush.verticalGradient(0f to Color.Transparent, fade to Color.Black), blendMode = BlendMode.DstIn)
                    },
                list,
                PaddingValues(
                    start = 16.dp,
                    end = 16.dp,
                    top = 16.dp,
                    bottom = composerBottom + with(density) { composerHeight.toDp() } + 12.dp,
                ),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (error != null) item { ErrorNote("Couldn't load the chat. $error") }
                if (bot == null && error == null) item { Muted("Loading chat…") }
                if (bot != null && count == 0) {
                    item {
                        Muted(
                            "Chat with everyone on the tailnet. Tag $BOT_HANDLE when you want $BOT_NAME to fix a bug or " +
                                "build something; it opens pull requests the project owner merges.",
                            maxLines = 6,
                        )
                    }
                }
                itemsIndexed(messages, key = { _, message -> message.id }) { index, message ->
                    val header = startsGroup(message, messages.getOrNull(index - 1))
                    val reacting = Reacting(reactions[message.id].orEmpty(), me, nameOf) { onReact(message.id, it) }
                    if (message.author != null && message.author == me) {
                        OwnBubble(message.text, if (header) formatChatTime(message.createdAtMs, now) else null, reacting = reacting)
                    } else {
                        OtherBubble(message, message.author?.let(members::get), header, now, reacting)
                    }
                }
                items(pending, key = { "pending-${it.id}" }) { OwnBubble(it.text, "Sending…", pending = true) }
                if (bot == ChatBot.Working) item { WorkingRow() }
            }
        }
        if (bot != null) {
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
                if (bot != ChatBot.Unavailable) MentionSuggestion(draft)
                Composer(draft, enabled = me != null, onSend)
                Text(
                    withMentions(
                        if (bot == ChatBot.Unavailable) {
                            "The bot isn't set up on this coordinator, so $BOT_HANDLE only reaches people."
                        } else {
                            "Tag $BOT_HANDLE to ask the bot to build something."
                        },
                        mentionChip(),
                    ),
                    Modifier.padding(horizontal = 8.dp),
                    color = farmColors.mutedForeground,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }
}

@Composable
private fun BotStatus(bot: ChatBot) {
    val working = bot == ChatBot.Working
    val label = when (bot) {
        ChatBot.Unavailable -> "Bot not set up"
        ChatBot.Working -> "$BOT_NAME is working"
        ChatBot.Idle -> "$BOT_NAME is idle"
    }
    Pill(
        Tone(
            label,
            if (working) farmColors.busy else farmColors.mutedForeground,
            if (working) farmColors.busyFg else farmColors.mutedForeground,
        ),
    )
}

/** Offers the bot's handle while the `@` word at the caret could still become it. */
@Composable
private fun MentionSuggestion(draft: TextFieldState) {
    val caret = draft.selection.end
    val start = if (draft.selection.collapsed) mentionStart(draft.text, caret) else null
    if (start == null) return
    val shape = RoundedCornerShape(16.dp)
    Row(
        Modifier
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, farmColors.border, shape)
            .clickable {
                draft.edit {
                    replace(start, caret, "$BOT_HANDLE ")
                    selection = TextRange(start + BOT_HANDLE.length + 1)
                }
            }
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        BotAvatar(24.dp)
        Column {
            Text(withMentions(BOT_HANDLE, mentionChip()), style = MaterialTheme.typography.bodyMedium)
            Muted("Ask the bot to work on something")
        }
    }
}

@Composable
private fun Composer(draft: TextFieldState, enabled: Boolean, onSend: () -> Unit) {
    val shape = RoundedCornerShape(26.dp)
    val label = "Message everyone"
    val chip = mentionChip()
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .shadow(6.dp, shape, ambientColor = Color(0x1F000000), spotColor = Color(0x1F000000))
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(1.dp, farmColors.border, shape)
            .padding(start = 18.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        val text = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface)
        BasicTextField(
            draft,
            Modifier.weight(1f).padding(vertical = 8.dp).semantics { contentDescription = label },
            enabled = enabled,
            textStyle = text,
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = 5),
            outputTransformation = OutputTransformation {
                mentionRanges(asCharSequence()).forEach { addStyle(chip, it.first, it.last + 1) }
            },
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
            enabled = enabled && draft.text.isNotBlank(),
            shape = CircleShape,
            colors = IconButtonDefaults.filledIconButtonColors(
                disabledContainerColor = farmColors.selected,
                disabledContentColor = farmColors.mutedForeground,
            ),
        ) {
            Icon(painterResource(R.drawable.ic_arrow_up), "Send", Modifier.size(18.dp))
        }
    }
}

@Composable
private fun WorkingRow() {
    Row(
        Modifier.padding(top = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        BotAvatar(28.dp)
        Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
            listOf(1f, 0.6f, 0.3f).forEach { StatusDot(farmColors.busy.copy(alpha = it), 5.dp) }
        }
        Muted("$BOT_NAME is working…")
    }
}

@Composable
private fun OwnBubble(text: String, header: String?, pending: Boolean = false, reacting: Reacting? = null) {
    Column(
        Modifier.fillMaxWidth().padding(top = if (header != null) 10.dp else 0.dp),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (header != null) Muted(header, Modifier.padding(end = 4.dp))
        Text(
            withMentions(text, mentionChip(onPrimary = true)),
            Modifier
                .fillMaxWidth(0.82f)
                .wrapContentWidth(Alignment.End)
                .clip(RoundedCornerShape(20.dp, 20.dp, 6.dp, 20.dp))
                .then(if (reacting != null) Modifier.reactable(text, reacting, own = true) else Modifier)
                .background(MaterialTheme.colorScheme.primary.copy(alpha = if (pending) 0.6f else 1f))
                .padding(horizontal = 14.dp, vertical = 10.dp),
            color = MaterialTheme.colorScheme.onPrimary,
            style = MaterialTheme.typography.bodyMedium,
        )
        if (reacting != null) ReactionChips(reacting, own = true)
    }
}

@Composable
private fun OtherBubble(message: ChatMessage, member: Member?, header: Boolean, now: Long, reacting: Reacting) {
    val bot = message.author == null
    val name = if (bot) BOT_NAME else member?.displayName?.ifBlank { null } ?: message.displayName
    val shape = RoundedCornerShape(if (header) 6.dp else 20.dp, 20.dp, 20.dp, 20.dp)
    Row(Modifier.padding(top = if (header) 10.dp else 0.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        when {
            !header -> Spacer(Modifier.width(28.dp))
            message.author == null -> BotAvatar(28.dp)
            else -> Avatar(message.author, name, member?.profilePicUrl, 28.dp)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (header) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        name,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Muted(formatChatTime(message.createdAtMs, now))
                }
            }
            Text(
                withMentions(message.text, mentionChip()),
                Modifier
                    .fillMaxWidth(0.92f)
                    .wrapContentWidth(Alignment.Start)
                    .clip(shape)
                    .reactable(message.text, reacting)
                    .background(if (bot) MaterialTheme.colorScheme.surface else MaterialTheme.colorScheme.surfaceContainerHigh)
                    .border(1.dp, farmColors.border, shape)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodyMedium,
            )
            ReactionChips(reacting)
            val prLinks = if (bot) extractPrLinks(message.text) else emptyList()
            if (prLinks.isNotEmpty()) {
                val context = LocalContext.current
                Row(Modifier.padding(top = 2.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    prLinks.forEach { (number, url) ->
                        SmallAction("PR #$number", { openExternalUrl(context, url) }, icon = R.drawable.ic_external, tint = farmColors.busyFg)
                    }
                }
            }
        }
    }
}

/** The emoji offered on a long press. Mirrors `QUICK_REACTIONS` in web/src/lib/chat.ts. */
val QUICK_REACTIONS = listOf("👍", "❤️", "😂", "😮", "😢", "🔥", "🎉", "👀")

/** What a message needs to show and change its reactions. [nameOf] turns a login into a name to show. */
class Reacting(
    val reactions: List<ChatReaction>,
    val me: String?,
    val nameOf: (String) -> String,
    val onReact: (String) -> Unit,
)

/** Opens the reaction picker, with a copy action, on a long press. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Modifier.reactable(text: String, reacting: Reacting, own: Boolean = false): Modifier {
    var picking by remember { mutableStateOf(false) }
    val haptics = LocalHapticFeedback.current
    if (picking) {
        ReactionPicker(
            own = own,
            onDismiss = { picking = false },
            onPick = {
                picking = false
                reacting.onReact(it)
            },
            text = text,
        )
    }
    return combinedClickable(
        onClickLabel = null,
        onLongClickLabel = "React",
        onClick = {},
        onLongClick = {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            picking = true
        },
    )
}

@Composable
private fun ReactionPicker(own: Boolean, text: String, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    val clipboard = LocalClipboardManager.current
    val density = LocalDensity.current
    Popup(
        alignment = if (own) Alignment.TopEnd else Alignment.TopStart,
        offset = with(density) { IntOffset(0, -52.dp.roundToPx()) },
        onDismissRequest = onDismiss,
        properties = PopupProperties(focusable = true),
    ) {
        Row(
            Modifier
                .shadow(8.dp, CircleShape)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                .border(1.dp, farmColors.border, CircleShape)
                .padding(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            QUICK_REACTIONS.forEach { emoji ->
                Box(
                    Modifier
                        .size(40.dp)
                        .clip(CircleShape)
                        .clickable(onClickLabel = "React $emoji") { onPick(emoji) },
                    contentAlignment = Alignment.Center,
                ) { Text(emoji, fontSize = 22.sp) }
            }
            Box(
                Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .clickable(onClickLabel = "Copy text") {
                        clipboard.setText(AnnotatedString(text))
                        onDismiss()
                    },
                contentAlignment = Alignment.Center,
            ) { Text("⧉", fontSize = 18.sp, color = farmColors.mutedForeground) }
        }
    }
}

/** One chip per emoji with its count; tapping adds or takes back this person's own. */
@Composable
private fun ReactionChips(reacting: Reacting, own: Boolean = false) {
    if (reacting.reactions.isEmpty()) return
    FlowRow(
        Modifier.padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp, if (own) Alignment.End else Alignment.Start),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        reacting.reactions.forEach { reaction ->
            val mine = reacting.me != null && reacting.me in reaction.logins
            val names = reaction.logins.joinToString(", ", transform = reacting.nameOf)
            Row(
                Modifier
                    .clip(CircleShape)
                    .background(if (mine) MaterialTheme.colorScheme.primary.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surface)
                    .border(1.dp, if (mine) MaterialTheme.colorScheme.primary.copy(alpha = 0.5f) else farmColors.border, CircleShape)
                    .clickable { reacting.onReact(reaction.emoji) }
                    .semantics { contentDescription = "${reaction.emoji} ${reaction.logins.size}, from $names" }
                    .padding(horizontal = 8.dp, vertical = 3.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(reaction.emoji, fontSize = 14.sp)
                Text(
                    reaction.logins.size.toString(),
                    fontSize = 12.sp,
                    fontWeight = if (mine) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (mine) MaterialTheme.colorScheme.onSurface else farmColors.mutedForeground,
                )
            }
        }
    }
}

@Composable
private fun BotAvatar(size: androidx.compose.ui.unit.Dp) {
    Box(
        Modifier.size(size).clip(CircleShape).background(farmColors.busy.copy(alpha = 0.15f)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(R.drawable.ic_bot), null, Modifier.size(size / 2), tint = farmColors.busyFg)
    }
}

private val PR_URL_REGEX = Regex("""https://github\.com/[^\s)]+/pull/(\d+)""")

/** Extracts unique `(number, url)` pairs from GitHub PR links in a bot reply. */
fun extractPrLinks(text: String): List<Pair<String, String>> =
    PR_URL_REGEX.findAll(text)
        .map { it.groupValues[1] to it.value }
        .distinctBy { it.second }
        .toList()
