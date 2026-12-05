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

    /** Jinx runs on juniper, a Docker host with no GPU runtime; whisper-api keeps crashing on atlas. */
    val services = listOf(
        Service(
            id = "7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0001",
            name = "Jinx",
            owner = "dhruv@github",
            host = hosts.first { it.host.spec.hostname == "juniper" }.host.id,
            spec = ServiceSpec(
                image = "node:22-alpine",
                command = listOf("node", "bot.js"),
                env = listOf(EnvVar("DISCORD_TOKEN", "…")),
                inputs = listOf(InputFile("bot.js", "ab".repeat(32), 2_048), InputFile("package.json", "cd".repeat(32), 512)),
                persistData = true,
            ),
            revision = 3,
            createdAt = now - 3 * 86_400_000L,
            updatedAt = now - 9 * 60_000L,
            state = ServiceState.Running,
            restartCount = 2,
            exitCode = 1,
            startedAt = now - 9 * 60_000L,
        ),
        Service(
            id = "7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0002",
            name = "whisper-api",
            owner = "maya@github",
            host = hosts.first { it.host.spec.hostname == "atlas" }.host.id,
            spec = ServiceSpec(image = "ghcr.io/example/whisper-api:1.4", useGpu = true),
            createdAt = now - 26 * 3_600_000L,
            updatedAt = now - 2 * 60_000L,
            state = ServiceState.Restarting,
            restartCount = 14,
            exitCode = 137,
            startedAt = now - 20_000L,
            error = "Back-off restarting: the container exited with 137",
        ),
        Service(
            id = "7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0003",
            name = "status-page",
            owner = "dhruv@github",
            host = hosts.first { it.host.spec.hostname == "sparrow" }.host.id,
            spec = ServiceSpec(image = "louislam/uptime-kuma:1"),
            createdAt = now - 6 * 86_400_000L,
            state = ServiceState.HostPaused,
        ),
    )

    /** Docker log lines, timestamps in UTC, as `GET /api/services/{id}/logs` returns them. */
    val serviceLogs = listOf(
        "2026-12-05T14:21:24.043000000Z [boot] Jinx starting on juniper",
        "2026-12-05T14:21:24.843000000Z Logged in to Discord as Jinx#0451",
        "2026-12-05T14:23:24.043000000Z Ready: serving 3 guilds",
        "2026-12-05T14:26:24.043000000Z warn: rate limited on /channels, retrying in 1.2s",
        "2026-12-05T14:28:24.043000000Z Command /roll from maya: 17",
        "2026-12-05T14:29:31.101000000Z Error: Unknown interaction (10062), the reply came too late",
        "2026-12-05T14:29:44.043000000Z Heartbeat ack 42ms",
    ).joinToString("\n", postfix = "\n")

    /** Maya has no Tailscale photo, so she shows her initials. */
    val members = listOf(
        Member("dhruv@github", "Dhruv Kathiravan", photo("dhruv"), now - 3_600_000L * 24 * 30, now - 10_000L),
        Member("maya@github", "Maya Chen", null, now - 3_600_000L * 24 * 20, now - 900_000L),
        Member("alex@github", "Alex Rivera", photo("alex"), now - 3_600_000L * 24 * 10, now - 7_200_000L),
    )
}
