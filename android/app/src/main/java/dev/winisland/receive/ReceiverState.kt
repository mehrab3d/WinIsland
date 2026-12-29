package dev.winisland.receive

internal enum class Phase(val title: String) {
    OFF("Paused"),
    FAILED("Could not start"),
    STARTING("Starting"),
    WAITING("Waiting for Wi-Fi"),
    RECONNECTING("Reconnecting"),
    BLOCKED("Network restricted"),
    READY("Ready"),
    RECEIVING("Receiving")
}

internal data class ReceiverState(val phase: Phase, val percent: Int? = null) {
    val active get() = phase != Phase.OFF && phase != Phase.FAILED
    val ready get() = phase == Phase.READY || phase == Phase.RECEIVING
    val title get() = if (percent == null) phase.title else "Receiving · $percent%"
    val tileText get() = when (phase) {
        Phase.OFF -> "Off · Paused"
        Phase.FAILED -> "Off · Tap to retry"
        Phase.WAITING -> "On · No Wi-Fi"
        Phase.BLOCKED -> "On · Restricted"
        Phase.RECEIVING -> title
        else -> "On · $title"
    }
}

// The activity, tile and service share one process and observe this on the main thread.
// Only the user's preference survives process death. A new process always starts off.
internal class ReceiverRuntime {
    private val listeners = mutableSetOf<() -> Unit>()
    var state = ReceiverState(Phase.OFF)
        private set

    fun observe(listener: () -> Unit) { listeners.add(listener) }
    fun remove(listener: () -> Unit) { listeners.remove(listener) }

    fun update(next: ReceiverState) {
        if (next == state) return
        state = next
        listeners.toList().forEach { it() }
    }
}

internal val receiver = ReceiverRuntime()
