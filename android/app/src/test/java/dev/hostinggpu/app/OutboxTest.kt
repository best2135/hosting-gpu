package dev.hostinggpu.app

import org.junit.Assert.assertEquals
import org.junit.Test

class OutboxTest {
    // T3's `thread show` gives no message timestamps, so neither do these.
    private fun user(text: String) = ImproveMessage(ImproveRole.User, text)

    private fun reply(at: Int) = ImproveMessage(ImproveRole.Assistant, "Reply $at")

    private fun state(vararg messages: ImproveMessage, id: String = "thread-1") =
        ImproveState(ImproveThread(id, "https://t3/$id", "Improve hosting-gpu", "idle", messages.toList()), available = true)

    private fun Outbox.texts() = pending.map { it.text }

    private val mine = "[from alice@github] Show VRAM"

    @Test
    fun showsAMessageUntilTheThreadHasIt() {
        val (sent, _) = Outbox().sync(state(user("[from bob@github] Hi"))).add(mine)
        assertEquals(listOf(mine), sent.texts())
        assertEquals(listOf(mine), sent.sync(state(user("[from bob@github] Hi"))).texts())
        assertEquals(emptyList<String>(), sent.sync(state(user("[from bob@github] Hi"), user(mine))).texts())
    }

    @Test
    fun othersPostingMeanwhileDoNotClearIt() {
        val (sent, _) = Outbox().sync(state(user("[from bob@github] Hi"))).add(mine)
        val busy = state(user("[from bob@github] Hi"), user("[from bob@github] And the jobs page"), reply(2))
        assertEquals(listOf(mine), sent.sync(busy).texts())
    }

    @Test
    fun aRepeatedTextWaitsForItsOwnCopy() {
        val before = state(user(mine), reply(1))
        val (once, _) = Outbox().sync(before).add(mine)
        val (twice, _) = once.add(mine)
        assertEquals(listOf(2, 3), twice.pending.map { it.occurrence })
        val oneArrived = twice.sync(state(user(mine), reply(1), user(mine)))
        assertEquals(listOf(mine), oneArrived.texts())
        assertEquals(emptyList<String>(), oneArrived.sync(state(user(mine), reply(1), user(mine), user(mine))).texts())
    }

    @Test
    fun anEarlierCopyLeavingTheWindowDoesNotStrandIt() {
        // The coordinator keeps only the last 100 messages, so the old copy scrolls out as the new one arrives.
        val old = user(mine)
        val filler = (1..99).map { reply(it) }
        val (sent, _) = Outbox().sync(state(old, *filler.toTypedArray())).add(mine)
        val shifted = state(*filler.drop(1).toTypedArray(), user(mine))
        assertEquals(emptyList<String>(), sent.sync(shifted).texts())
    }

    @Test
    fun anEarlierCopyLeavingBeforeOursArrivesKeepsItPending() {
        val old = user(mine)
        val (sent, _) = Outbox().sync(state(old, user("[from bob@github] Hi"))).add(mine)
        val shifted = sent.sync(state(user("[from bob@github] Hi"), reply(2)))
        assertEquals(listOf(mine), shifted.texts())
        assertEquals(emptyList<String>(), shifted.sync(state(user("[from bob@github] Hi"), reply(2), user(mine))).texts())
    }

    @Test
    fun aReplyStillBeingWrittenDoesNotClearIt() {
        val (sent, _) = Outbox().sync(state(user(mine), ImproveMessage(ImproveRole.Assistant, "Work"))).add(mine)
        val writing = state(user(mine), ImproveMessage(ImproveRole.Assistant, "Working on it"))
        assertEquals(listOf(mine), sent.sync(writing).texts())
    }

    @Test
    fun aNewThreadDropsWhatWasPending() {
        val (sent, _) = Outbox().sync(state(user("[from bob@github] Hi"))).add(mine)
        assertEquals(emptyList<String>(), sent.sync(state(id = "thread-2")).texts())
    }

    @Test
    fun theFirstMessageStartsTheThread() {
        val empty = Outbox().sync(ImproveState(null, available = true))
        val (sent, _) = empty.add(mine)
        assertEquals(listOf(mine), sent.sync(ImproveState(null, available = true)).texts())
        assertEquals(emptyList<String>(), sent.sync(state(user(mine))).texts())
    }

    @Test
    fun aFailedSendRemovesOnlyItsOwnEntry() {
        val (once, first) = Outbox().sync(state()).add(mine)
        val (twice, _) = once.add(mine)
        assertEquals(listOf(1), twice.remove(first).pending.map { it.id.toInt() })
    }
}
