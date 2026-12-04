package dev.hostinggpu.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject

/** Coordinator responses captured by android/scripts/capture-fixtures.ts, with the web's results in expected.json. */
object Fixtures {
    fun text(name: String): String =
        checkNotNull(Fixtures::class.java.classLoader!!.getResource("fixtures/$name")) { name }.readText()

    val hosts: List<HostWithRecent> = CoordinatorJson.decodeFromString(text("hosts.json"))
    val jobs: List<Job> = CoordinatorJson.decodeFromString(text("jobs.json"))
    val details: Map<String, JobDetail> = CoordinatorJson.decodeFromString(text("job-details.json"))
    val improve: ImproveState = CoordinatorJson.decodeFromString(text("improve.json"))
    val expected: JsonObject = Json.parseToJsonElement(text("expected.json")).jsonObject

    /** A clock a few minutes after the newest job, so ages render the same on every run. */
    val now: Long = jobs.maxOf { it.createdAt } + 4 * 60_000
}
