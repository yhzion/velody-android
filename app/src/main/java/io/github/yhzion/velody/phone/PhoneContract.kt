package io.github.yhzion.velody.phone

import android.content.ComponentName

internal enum class Operation { OPEN, READ, SCROLL, INPUT, SELECT }
internal enum class Result { APPLIED, REFUSED, CANCELLED, UNKNOWN, NEEDS_USER }
internal data class Box(val left: Int, val top: Int, val right: Int, val bottom: Int)
internal data class Node(
    val id: String,
    val label: String,
    val bounds: Box,
    val operation: Operation,
    val selected: Boolean = false,
    val value: String = "",
)
internal data class Screen(val app: String, val window: Int, val nodes: List<Node>)
internal data class Step(
    val operation: Operation,
    val target: String = "",
    val value: String = "",
    val expected: String = "",
)

/** Authority is local. Neither an accessibility label nor a server message creates a grant. */
internal interface TrustedTarget {
    val app: String
    val component: ComponentName
    fun safeWindow(window: Int): Boolean
    fun role(id: String): Operation?
    fun expectedLabel(id: String): String?
}

internal interface PhonePort {
    fun observe(): Screen?
    fun perform(before: Screen, target: Node, step: Step, allowed: () -> Boolean): Boolean
    fun open(allowed: () -> Boolean): Boolean
}
