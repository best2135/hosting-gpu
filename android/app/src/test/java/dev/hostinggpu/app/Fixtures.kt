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
    val chat: ChatState = CoordinatorJson.decodeFromString(text("chat.json"))
    val expected: JsonObject = Json.parseToJsonElement(text("expected.json")).jsonObject

    /** A clock a few minutes after the newest job, so ages render the same on every run. */
    val now: Long = jobs.maxOf { it.createdAt } + 4 * 60_000

    /** [FakePhotos] draws a portrait for each of these URLs. */
    fun photo(name: String) = "https://photos.test/$name.png"

    val me = Me("dhruv@github", "Dhruv K", photo("dhruv"))

    /** Maya has no Tailscale photo, so she shows her initials. */
    val members = listOf(
        Member("dhruv@github", "Dhruv Kathiravan", photo("dhruv"), now - 3_600_000L * 24 * 30, now - 10_000L),
        Member("maya@github", "Maya Chen", null, now - 3_600_000L * 24 * 20, now - 900_000L),
        Member("alex@github", "Alex Rivera", photo("alex"), now - 3_600_000L * 24 * 10, now - 7_200_000L),
    )
}
