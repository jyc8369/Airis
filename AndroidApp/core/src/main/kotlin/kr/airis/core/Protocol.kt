package kr.airis.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

val json = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    coerceInputValues = true
}

/** Returns null for anything malformed or of an unknown type, so a newer server does not break us. */
fun parseEvent(data: String): ServerEvent? = runCatching {
    val o: JsonObject = json.parseToJsonElement(data).jsonObject
    val type = o["type"]?.jsonPrimitive?.contentOrNull ?: return null
    val n = o["n"]?.jsonPrimitive?.longOrNull ?: 0
    val id = o["id"]?.jsonPrimitive?.longOrNull ?: 0
    fun text() = o.getValue("text").jsonPrimitive.contentOrNull.orEmpty()
    val body = when (type) {
        "turn_started" -> ServerEvent.Body.TurnStarted
        "text" -> ServerEvent.Body.Text(text())
        "work" -> ServerEvent.Body.Work(o.getValue("index").jsonPrimitive.content.toInt(), json.decodeFromJsonElement(o.getValue("item")))
        "status" -> ServerEvent.Body.Status(text())
        "done" -> ServerEvent.Body.Finished(json.decodeFromJsonElement(o.getValue("done")))
        "changed" -> ServerEvent.Body.Changed(json.decodeFromJsonElement(o.getValue("info")))
        "message" -> ServerEvent.Body.Message(json.decodeFromJsonElement(o.getValue("entry")))
        "deleted" -> ServerEvent.Body.Deleted
        "reset" -> ServerEvent.Body.Reset
        else -> return null
    }
    ServerEvent(n, id, body)
}.getOrNull()

/** Conversations this app can read. One with an engine it does not know is skipped; the rest still load. */
fun parseConversationList(body: String): List<Conversation> =
    json.parseToJsonElement(body).jsonArray.mapNotNull { item ->
        runCatching { json.decodeFromJsonElement(Conversation.serializer(), item) }.getOrNull()
    }

/** Engines this app does not know are skipped. */
fun parseModels(body: String): ModelCatalog {
    val o = json.parseToJsonElement(body).jsonObject
    return Engine.entries.mapNotNull { engine ->
        o[engine.wire]?.let { engine to json.decodeFromJsonElement<List<ModelOption>>(it) }
    }.toMap()
}

/** Line based SSE decoder: feed lines, get the joined `data` payload at each blank line. */
class SseDecoder {
    private val data = StringBuilder()
    private var has = false

    fun feed(line: String): String? {
        if (line.isEmpty()) {
            if (!has) return null
            val out = data.toString()
            data.setLength(0)
            has = false
            return out
        }
        if (line.startsWith("data:")) {
            if (has) data.append('\n')
            data.append(line, if (line.startsWith("data: ")) 6 else 5, line.length)
            has = true
        }
        return null
    }
}
