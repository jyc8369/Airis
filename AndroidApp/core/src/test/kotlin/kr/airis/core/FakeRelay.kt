package kr.airis.core

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** A small in-process stand-in for the relay, following Relay/API.md. */
class FakeRelay(private val pingUnitMs: Long = 1000) : AutoCloseable {
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
    private val pool = Executors.newCachedThreadPool { Thread(it).apply { isDaemon = true } }
    val url get() = "http://127.0.0.1:${server.address.port}"

    val requests = CopyOnWriteArrayList<String>()
    val bodies = CopyOnWriteArrayList<String>()
    val pings = CopyOnWriteArrayList<Int>()
    private val streams = CopyOnWriteArrayList<LinkedBlockingQueue<String>>()

    @Volatile var list = "[]"
    /** The API version GET /v1/health reports; null omits the field, like an old server. */
    @Volatile var api: String? = API_VERSION
    /** Answers every request with 401, like a server that refuses the client. */
    @Volatile var refuse = false
    /** Null answers 404, like a server without the route. */
    @Volatile var models: String? = null
    val snapshots = java.util.concurrent.ConcurrentHashMap<Long, String>()
    /**
     * A conversation snapshot whose info carries [agents] (the server's JSON array), for opening a chat
     * whose sub-agent list is known. [parts] are added to the conversation object, e.g. `,"model":"opus"`.
     */
    fun snapshotWithAgents(id: Long, agents: String, parts: String = "") {
        val info = """{"id":$id,"title":"작업","engine":"claude","state":"idle","updated":1,"agents":$agents$parts}"""
        snapshots[id] = """{"info":$info,"entries":[],"partial":"","status":null,"cursor":1}"""
    }

    /** The GET /v1/updates body; null answers 404, like a server without the route. */
    @Volatile var updates: String? = null
    /** Files served at GET /v1/updates/{platform}; a missing one answers 404. */
    val updateFiles = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()

    /** The /v1/usage body; null answers 404, like a server without the route. */
    @Volatile var usage: String? = SAMPLE_USAGE
    @Volatile var sendStatus = 200
    /** The fcm flag GET /v1/push reports; false like a server without a Firebase key. */
    @Volatile var pushFcm = true
    /** Answer of POST and DELETE /v1/push/devices. */
    @Volatile var pushStatus = 200
    val pushDevices = CopyOnWriteArrayList<String>()
    /** Answer of POST /compact; 409 for a busy conversation, 400 for engines without it. */
    @Volatile var compactStatus = 200
    /** Bytes uploaded to POST /v1/attachments, by the id that was answered. */
    val uploads = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()
    val uploadNames = CopyOnWriteArrayList<String>()
    private var uploadCount = 0
    @Volatile var historyFailures = 0
    /** Runs while a history request is in flight, before its response is written. */
    @Volatile var onHistory: () -> Unit = {}

    init {
        server.executor = pool
        server.createContext("/") { x -> runCatching { serve(x) }; x.close() }
        server.start()
    }

    private fun serve(x: HttpExchange) {
        val path = x.requestURI.path
        requests += "${x.requestMethod} ${x.requestURI}"
        if (refuse) {
            return reply(x, 401, """{"error":"unauthorized","message":"x"}""")
        }
        val body = x.requestBody.readBytes().decodeToString()
        if (body.isNotEmpty()) bodies += body
        val id = Regex("/v1/conversations/(\\d+)").find(path)?.groupValues?.get(1)?.toLong()
        when {
            path == "/v1/health" -> reply(x, 200, healthBody())
            path == "/v1/events" -> events(x)
            path == "/v1/push" -> reply(x, 200, """{"fcm":$pushFcm,"apns":false}""")
            path == "/v1/push/devices" && x.requestMethod != "GET" -> {
                if (pushStatus == 200) pushDevices += "${x.requestMethod} $body"
                reply(x, pushStatus, if (pushStatus == 200) "{}" else """{"error":"push","message":"푸시 설정이 없습니다."}""")
            }
            path == "/v1/updates" -> reply(x, if (updates == null) 404 else 200, updates ?: "{}")
            path.startsWith("/v1/updates/") -> {
                val file = updateFiles[path.removePrefix("/v1/updates/")]
                if (file == null) reply(x, 404, "{}") else {
                    x.responseHeaders.add("Content-Type", "application/octet-stream")
                    x.sendResponseHeaders(200, file.size.toLong())
                    x.responseBody.write(file)
                }
            }
            path == "/v1/usage" -> reply(x, if (usage == null) 404 else 200, usage ?: "{}")
            path == "/v1/models" -> reply(x, if (models == null) 404 else 200, models ?: "{}")
            path == "/v1/conversations" && x.requestMethod == "GET" -> reply(x, 200, list)
            path == "/v1/conversations" -> reply(x, 200, """{"id":9,"title":"","engine":"grok","state":"idle","updated":9}""")
            path.endsWith("/messages") ->
                if (sendStatus == 200) reply(x, 200, """{"ok":true}""")
                else reply(x, sendStatus, """{"error":"full","message":"밀린 말이 너무 많습니다."}""")
            path.endsWith("/interrupt") -> reply(x, 200, """{"ok":true}""")
            path == "/v1/attachments" && x.requestMethod == "POST" -> {
                val name = java.net.URLDecoder.decode(x.requestURI.rawQuery.orEmpty().removePrefix("name="), "UTF-8")
                val id = "%032x".format(++uploadCount)
                uploads[id] = body.toByteArray()
                uploadNames += name
                reply(x, 200, """{"id":"$id","name":"${name.replace("\"", "")}","size":${body.toByteArray().size}}""")
            }
            path.startsWith("/v1/attachments/") -> {
                val file = uploads[path.removePrefix("/v1/attachments/")]
                if (file == null) reply(x, 404, """{"error":"not_found","message":"파일을 찾을 수 없습니다."}""")
                else { x.responseHeaders.add("Content-Type", "application/octet-stream"); x.sendResponseHeaders(200, file.size.toLong()); x.responseBody.write(file) }
            }
            path.endsWith("/compact") ->
                if (compactStatus == 200) reply(x, 200, """{"ok":true}""")
                else reply(x, compactStatus, """{"error":"busy","message":"작업 중에는 압축할 수 없습니다."}""")
            x.requestMethod == "PATCH" && id != null -> {
                val title = Regex("\"title\":\"([^\"]*)\"").find(body)?.groupValues?.get(1) ?: ""
                val archived = body.contains("\"archived\":true")
                reply(x, 200, """{"id":$id,"title":"$title","engine":"claude","state":"idle","updated":5,"archived":$archived}""")
            }
            path.endsWith("/engine") -> reply(x, 409, """{"error":"busy","message":"작업 중입니다. 멈춘 뒤에 바꾸세요."}""")
            x.requestMethod == "DELETE" -> reply(x, 200, """{"ok":true}""")
            id != null -> {
                val snapshot = snapshots[id]
                onHistory()
                if (historyFailures > 0) { historyFailures--; reply(x, 500, """{"error":"storage","message":"저장하지 못했습니다."}""") }
                else if (snapshot == null) reply(x, 404, """{"error":"not_found","message":"대화를 찾을 수 없습니다."}""")
                else reply(x, 200, snapshot)
            }
            else -> reply(x, 404, "{}")
        }
    }

    private fun healthBody() = api?.let { """{"ok":true,"version":"0.1.0","api":"$it"}""" } ?: """{"ok":true,"version":"0.1.0"}"""

    private fun reply(x: HttpExchange, status: Int, body: String) {
        val bytes = body.toByteArray()
        x.responseHeaders.add("Content-Type", "application/json")
        x.sendResponseHeaders(status, bytes.size.toLong())
        x.responseBody.write(bytes)
    }

    private fun events(x: HttpExchange) {
        val ping = Regex("ping=(\\d+)").find(x.requestURI.query.orEmpty())?.groupValues?.get(1)?.toInt() ?: 60
        val clamped = ping.coerceIn(20, 600)
        pings += clamped
        val queue = LinkedBlockingQueue<String>()
        streams += queue
        try {
            x.responseHeaders.add("Content-Type", "text/event-stream")
            x.sendResponseHeaders(200, 0)
            val out = x.responseBody
            out.write(": ping\n\n".toByteArray()); out.flush()
            while (true) {
                val next = queue.poll(clamped * pingUnitMs, TimeUnit.MILLISECONDS)
                if (next == CLOSE) return
                out.write((if (next == null) ": ping\n\n" else "data: $next\n\n").toByteArray())
                out.flush()
            }
        } finally {
            streams -= queue
        }
    }

    val connected get() = streams.size
    fun emit(json: String) = streams.forEach { it.put(json) }
    fun drop() = streams.forEach { it.put(CLOSE) }

    override fun close() {
        drop()
        server.stop(0)
        pool.shutdownNow()
    }

    private companion object {
        const val CLOSE = "\u0000close"
        val SAMPLE_USAGE = """{"time":1,"providers":[
            {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":1,
             "limits":[{"name":"5시간","used_percent":94.0,"resets_at":null},{"name":"주간","used_percent":23.0,"resets_at":null}]},
            {"engine":"codex","ok":false,"error":"로그인이 필요합니다.","plan":null,"fetched":1,"limits":[]},
            {"engine":"grok","ok":true,"error":null,"plan":"Premium","fetched":1,"limits":[{"name":"주간","used_percent":61.3,"resets_at":null}]}
        ]}"""
    }
}
