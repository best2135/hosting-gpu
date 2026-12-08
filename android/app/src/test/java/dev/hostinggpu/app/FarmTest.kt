package dev.hostinggpu.app

import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FarmTest {
    private val expected = Fixtures.expected

    @Test
    fun decodesEveryEndpoint() {
        assertEquals(10, Fixtures.hosts.size)
        assertTrue(Fixtures.hosts.all { it.recent.isNotEmpty() })
        assertEquals(setOf(HostStatus.Idle, HostStatus.Busy, HostStatus.Paused, HostStatus.Offline),
            Fixtures.hosts.map { it.host.status }.toSet())
        assertEquals(9, Fixtures.jobs.size)
        assertEquals(Fixtures.jobs.map { it.id }.toSet(), Fixtures.details.keys)
        assertTrue(Fixtures.details.values.all { it.tasks.isNotEmpty() })
        assertEquals(ChatBot.Idle, Fixtures.chat.bot)
        assertTrue(Fixtures.chat.messages.any { it.author == null })
        assertTrue(Fixtures.chat.messages.any { it.toBot })
    }

    @Test
    fun fleetStatsMatchTheWeb() {
        val web = expected["fleet"]!!.jsonObject
        val stats = fleetStats(Fixtures.hosts, Fixtures.jobs)
        assertEquals(web["hostsTotal"]!!.jsonPrimitive.int, stats.hostsTotal)
        assertEquals(web["hostsOnline"]!!.jsonPrimitive.int, stats.hostsOnline)
        assertEquals(web["hostsBusy"]!!.jsonPrimitive.int, stats.hostsBusy)
        assertEquals(web["hostsPaused"]!!.jsonPrimitive.int, stats.hostsPaused)
        assertEquals(web["gpusOnline"]!!.jsonPrimitive.int, stats.gpusOnline)
        assertEquals(web["gpusInUse"]!!.jsonPrimitive.int, stats.gpusInUse)
        assertEquals(web["vramTotal"]!!.jsonPrimitive.long, stats.vramTotal)
        assertEquals(web["vramUsed"]!!.jsonPrimitive.long, stats.vramUsed)
        assertEquals(web["jobsRunning"]!!.jsonPrimitive.int, stats.jobsRunning)
        assertEquals(web["jobsQueued"]!!.jsonPrimitive.int, stats.jobsQueued)
    }

    @Test
    fun listProgressMatchesTheWeb() {
        val web = expected["jobs"]!!.jsonObject
        for (job in Fixtures.jobs) {
            val want = web[job.id]!!.jsonObject
            val got = jobProgress(job)
            assertEquals(job.name, want["pct"]!!.jsonPrimitive.int, got.pct)
            assertEquals(job.name, want["shortLabel"]!!.jsonPrimitive.content, got.shortLabel)
        }
    }

    @Test
    fun detailProgressMatchesTheWeb() {
        val web = expected["details"]!!.jsonObject
        for ((id, detail) in Fixtures.details) {
            val want = web[id]!!.jsonObject
            val got = jobProgress(detail.job, detail.tasks)
            assertEquals(detail.job.name, want["pct"]!!.jsonPrimitive.int, got.pct)
            assertEquals(detail.job.name, want["label"]!!.jsonPrimitive.content, got.label)
            val wantTasks = want["tasks"]!!.jsonArray.associate {
                val task = it.jsonObject
                task["id"]!!.jsonPrimitive.content to (task["pct"]!!.jsonPrimitive.int to task["text"]!!.jsonPrimitive.content)
            }
            for (task in detail.tasks) {
                assertEquals("${detail.job.name} task ${task.index}", wantTasks[task.id], taskProgressPct(task) to taskProgressText(task))
            }
        }
    }

    @Test
    fun coordinatorUrlNeedsHttp() {
        assertEquals("http://omarchy.tailb93eae.ts.net:7420", normalizeCoordinatorUrl(" omarchy.tailb93eae.ts.net:7420/ "))
        assertEquals("https://farm.example", normalizeCoordinatorUrl("https://farm.example"))
        assertEquals(null, normalizeCoordinatorUrl("ftp://farm.example"))
    }

    @Test
    fun formatsLikeTheWeb() {
        assertEquals("24.0 GiB", formatBytes(24L shl 30))
        assertEquals("230 GiB", formatBytes(246960619520, 0))
        assertEquals("512 B", formatBytes(512))
        assertEquals("17.9/24 GiB", formatUsage(19_220_000_000, 24L shl 30))
        assertEquals("512 MiB/8 GiB", formatUsage(512L shl 20, 8L shl 30))
        assertEquals("2× RTX 4090", gpuSummary(HostSpec("h", List(2) { GpuSpec("NVIDIA GeForce RTX 4090", 1) })))
    }

    @Test
    fun extractsPrLinksAndShareableUrls() {
        val text = "Opened https://github.com/best2135/hosting-gpu/pull/18 and https://github.com/best2135/hosting-gpu/pull/19."
        assertEquals(
            listOf(
                "18" to "https://github.com/best2135/hosting-gpu/pull/18",
                "19" to "https://github.com/best2135/hosting-gpu/pull/19",
            ),
            extractPrLinks(text),
        )
        assertEquals(
            "http://renderbox.tail.ts.net:7420",
            shareableCoordinatorUrl("http://100.65.213.80:7420", CoordinatorInfo("renderbox.tail.ts.net", "100.65.213.80")),
        )
        assertTrue(isImageArtifact("out/frame_00001.png"))
        assertTrue(!isImageArtifact("out/output.mp4"))
    }

    @Test
    fun engineJobsNeedAGpuExceptUnityWithoutGraphics() {
        val engines = listOf("blender", "unreal", "unity").map { EngineInstall(it, "1", "/$it") }
        val cpuOnly = Host("drewy", "me", HostSpec("drewy", gpus = emptyList(), engines = engines), HostStatus.Idle, 0)
        assertTrue(hostMatchesEngine(cpuOnly, "unity", noGraphics = true))
        assertFalse(hostMatchesEngine(cpuOnly, "unity", noGraphics = false))
        assertFalse(hostMatchesEngine(cpuOnly, "unreal", noGraphics = true))
        assertFalse(hostMatchesEngine(cpuOnly, "blender"))
        val withGpu = cpuOnly.copy(spec = cpuOnly.spec.copy(gpus = listOf(GpuSpec("GPU", 8L shl 30))))
        assertTrue(hostMatchesEngine(withGpu, "unity"))
    }

    @Test
    fun scriptsNeedAShell() {
        val raw = """{"docker":false,"docker_gpu":false,"ffmpeg":false,"shell":false}"""
        val noShell = CoordinatorJson.decodeFromString<HostCapabilities>(raw)
        assertFalse(noShell.shell)
        assertTrue(CoordinatorJson.decodeFromString<HostCapabilities>("{}").shell)
        val host = Host("drewy", "me", HostSpec("drewy", gpus = emptyList(), capabilities = noShell), HostStatus.Idle, 0)
        assertFalse(hostMatchesEngine(host, "command", useGpu = false))
        assertTrue(hostMatchesEngine(host.copy(spec = host.spec.copy(capabilities = HostCapabilities())), "command", useGpu = false))
    }

    @Test
    fun decodesFloatPowerLimitFromRustCoordinator() {
        val raw = """{"index":0,"name":"NVIDIA GeForce RTX 3080","vendor":"nvidia","vram_bytes":12884901888,"driver_version":"610.62","cuda_version":"13.3","power_limit_w":250.0}"""
        val gpu = CoordinatorJson.decodeFromString<GpuSpec>(raw)
        assertEquals(250.0, gpu.powerLimitW)
    }
}
