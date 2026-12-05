package dev.hostinggpu.app

import org.junit.Assert.assertEquals
import org.junit.Test

class ModelTest {
    @Test
    fun unknownStatusesDecodeAsUnknown() {
        val job = """{"id":"j","name":"n","submitter":"s","spec":{"engine":"blender"},"status":"paused",
            "tasks_total":1,"tasks_succeeded":0,"frames_total":0,"frames_done":0,"created_at":1}"""
        val jobs = CoordinatorJson.decodeFromString<List<Job>>("[$job]")
        assertEquals(JobStatus.Unknown, jobs.single().status)
        assertEquals(false, jobs.single().status.active)

        val host = """{"host":{"id":"h","owner":"o","spec":{"hostname":"x","gpus":[]},"status":"draining","last_seen":1},
            "recent":[]}"""
        assertEquals(HostStatus.Unknown, CoordinatorJson.decodeFromString<List<HostWithRecent>>("[$host]").single().host.status)

        val task = """{"id":"t","index":0,"payload":{"engine":"command"},"status":"preempted","attempt":1,"frames_done":0}"""
        val decoded = CoordinatorJson.decodeFromString<Task>(task)
        assertEquals(TaskStatus.Unknown, decoded.status)
        assertEquals("Unknown", taskProgressText(decoded))

        val reply = CoordinatorJson.decodeFromString<ChatMessage>(
            """{"id":3,"author":null,"display_name":"T3 Code","text":"Done.","created_at_ms":5,"to_bot":false}""",
        )
        assertEquals(null, reply.author)
        assertEquals(5L, reply.createdAtMs)
    }
}
