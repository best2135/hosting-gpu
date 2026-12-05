package dev.hostinggpu.app

import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ServicesTest {
    @Test
    fun decodesTheCoordinatorsService() {
        val service = CoordinatorJson.decodeFromString<Service>(
            """
            {"id":"s1","name":"Jinx","owner":"dhruv@github","host":"h1",
             "spec":{"image":"node:22","command":["node","bot.js"],"env":[{"key":"A","value":"1"}],"inputs":[],"use_gpu":false,"persist_data":true},
             "running":true,"revision":2,"created_at":1,"updated_at":2,"state":"host_paused","restart_count":3,"exit_code":null,"started_at":null,"error":null}
            """,
        )
        assertEquals(ServiceState.HostPaused, service.state)
        assertTrue(service.spec.persistData)
        assertEquals(listOf(EnvVar("A", "1")), service.spec.env)
    }

    @Test
    fun anUnknownStateStillDecodes() {
        val service = CoordinatorJson.decodeFromString<Service>(
            """{"id":"s1","name":"x","owner":"o","host":"h","spec":{"image":"i"},"state":"hibernating"}""",
        )
        assertEquals(ServiceState.Unknown, service.state)
    }

    @Test
    fun encodesARequestInTheCoordinatorsShape() {
        val json = CoordinatorJson.encodeToString(
            CreateService.serializer(),
            CreateService("Jinx", "h1", ServiceSpec("node:22", useGpu = true)),
        )
        assertTrue(json, "\"use_gpu\":true" in json && "\"persist_data\":false" in json && "\"host\":\"h1\"" in json)
    }

    @Test
    fun parsesEnvLines() {
        assertEquals(
            listOf(EnvVar("TOKEN", "a=b"), EnvVar("EMPTY", "")),
            parseEnvLines("TOKEN=a=b\n\n# comment\n EMPTY=\n").getOrThrow(),
        )
        assertEquals("Environment line 2 needs the form KEY=value.", parseEnvLines("A=1\nnope").exceptionOrNull()?.message)
    }

    @Test
    fun splitsDockerTimestamps() {
        assertEquals("14:19:49" to "boot #3", splitLogTime("2026-12-05T14:19:49.514908192Z boot #3", ZoneOffset.UTC))
        assertEquals(null to "plain", splitLogTime("plain", ZoneOffset.UTC))
    }

    @Test
    fun uptimeRoundsDown() {
        assertEquals("Up 9m", formatUptime(0, 9 * 60_000L + 59_000L))
        assertEquals("Up 2d", formatUptime(0, 2 * 86_400_000L + 5))
    }
}
