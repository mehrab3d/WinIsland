package dev.winisland.receive

import org.junit.Assert.*
import org.junit.Test

class ReceiverStateTest {
    @Test fun freshProcessCannotReportTheLastProcessesReadyState() {
        val previous = ReceiverRuntime()
        previous.update(ReceiverState(Phase.READY))
        assertTrue(previous.state.ready)
        val fresh = ReceiverRuntime()
        assertFalse(fresh.state.active)
        assertEquals("Off · Paused", fresh.state.tileText)
    }

    @Test fun tileDistinguishesPausedFromWaitingAndTransferring() {
        for (phase in Phase.entries) {
            val state = ReceiverState(phase)
            assertEquals(phase !in listOf(Phase.OFF, Phase.FAILED), state.active)
            assertEquals(phase in listOf(Phase.READY, Phase.RECEIVING), state.ready)
        }
        assertEquals("On · No Wi-Fi", ReceiverState(Phase.WAITING).tileText)
        assertEquals("Receiving · 37%", ReceiverState(Phase.RECEIVING,37).tileText)
    }

    @Test fun openPanelTracksChangesOnceAndStopsWhenClosed() {
        val runtime = ReceiverRuntime()
        val seen = mutableListOf<Phase>()
        val listen: () -> Unit = { seen.add(runtime.state.phase) }
        runtime.observe(listen)
        runtime.observe(listen)
        for (phase in listOf(Phase.STARTING, Phase.WAITING, Phase.READY, Phase.READY, Phase.OFF))
            runtime.update(ReceiverState(phase))
        runtime.remove(listen)
        runtime.update(ReceiverState(Phase.STARTING))
        assertEquals(listOf(Phase.STARTING, Phase.WAITING, Phase.READY, Phase.OFF), seen)
    }
}
