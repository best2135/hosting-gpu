package dev.hostinggpu.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatTest {
    private fun message(id: Long, author: String? = "bob@github", minutes: Long = 0) =
        ChatMessage(id, author, author ?: "T3 Code", "m$id", minutes * 60_000)

    @Test
    fun mentionsMatchTheHandleAsAWholeWord() {
        for (text in listOf("@t3 sort hosts", "hey @T3, sort hosts", "(@t3)", "ok @t3")) assertEquals(text, 1, mentionRanges(text).size)
        for (text in listOf("sort hosts", "mail me@t3.dev", "@t3x", "@t3_bot")) assertEquals(text, 0, mentionRanges(text).size)
        assertEquals(listOf(4..6), mentionRanges("hey @T3 now"))
    }

    @Test
    fun theHandleIsOfferedWhileAnAtWordCouldBecomeIt() {
        assertEquals(0, mentionStart("@", 1))
        assertEquals(4, mentionStart("hey @T", 6))
        assertEquals(null, mentionStart("hey @x", 6))
        assertEquals(null, mentionStart("me@t", 4))
        assertEquals(null, mentionStart("@t3 ", 4))
    }

    @Test
    fun aSentMessageShowsAsPendingUntilTheCoordinatorStoresIt() {
        val (sending, entry) = ChatLog().received(listOf(message(1))).add("hi")
        assertEquals(listOf("hi"), sending.pending.map { it.text })
        val sent = sending.sent(entry, message(3, "alice@github"))
        assertTrue(sent.pending.isEmpty())
        assertEquals(listOf(1L, 3L), sent.messages.map { it.id })
        assertEquals(0, sending.failed(entry).pending.size)
    }

    @Test
    fun onlyPollsMoveTheCursor() {
        val (sending, entry) = ChatLog().received(listOf(message(1))).add("hi")
        val sent = sending.sent(entry, message(3, "alice@github"))
        assertEquals(1L, sent.cursor)
        // Message 2 arrived before ours but after the last poll, so the next poll still asks for it.
        val polled = sent.received(listOf(message(2), message(3, "alice@github")))
        assertEquals(listOf(1L, 2L, 3L), polled.messages.map { it.id })
        assertEquals(3L, polled.cursor)
        assertEquals(polled, polled.received(emptyList()))
    }

    @Test
    fun groupsBreakOnANewSenderOrAFiveMinuteGap() {
        assertTrue(startsGroup(message(1), null))
        assertFalse(startsGroup(message(2, minutes = 4), message(1)))
        assertTrue(startsGroup(message(2, minutes = 6), message(1)))
        assertTrue(startsGroup(message(2, author = null), message(1)))
    }
}
