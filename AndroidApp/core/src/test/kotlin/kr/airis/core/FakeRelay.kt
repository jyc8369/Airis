package kr.airis.core

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** A small in-process stand-in for the relay, following Relay/API.md. */
class FakeRelay(private val token: String = "test-token", private val pingUnitMs: Long = 1000) : AutoCloseable {
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
    private val pool = Executors.newCachedThreadPool { Thread(it).apply { isDaemon = true } }
    val url get() = "http://127.0.0.1:${server.address.port}"

    val requests = CopyOnWriteArrayList<String>()
    val bodies = CopyOnWriteArrayList<String>()
    val pings = CopyOnWriteArrayList<Int>()
    private val streams = CopyOnWriteArrayList<LinkedBlockingQueue<String>>()

    @Volatile var list = "[]"
    /** Null answers 404, like a server without the route. */
    @Volatile var models: String? = null
    val snapshots = java.util.concurrent.ConcurrentHashMap<Long, String>()
    @Volatile var sendStatus = 200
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
        if (x.requestHeaders.getFirst("Authorization") != "Bearer $token" && path != "/v1/health") {
            return reply(x, 401, """{"error":"unauthorized","message":"x"}""")
        }
        val body = x.requestBody.readBytes().decodeToString()
        if (body.isNotEmpty()) bodies += body
        val id = Regex("/v1/conversations/(\\d+)").find(path)?.groupValues?.get(1)?.toLong()
        when {
            path == "/v1/events" -> events(x)
            path == "/v1/models" -> reply(x, if (models == null) 404 else 200, models ?: "{}")
            path == "/v1/conversations" && x.requestMethod == "GET" -> reply(x, 200, list)
            path == "/v1/conversations" -> reply(x, 200, """{"id":9,"title":"","engine":"grok","state":"idle","updated":9}""")
            path.endsWith("/messages") ->
                if (sendStatus == 200) reply(x, 200, """{"ok":true}""")
                else reply(x, sendStatus, """{"error":"full","message":"밀린 말이 너무 많습니다."}""")
            path.endsWith("/interrupt") -> reply(x, 200, """{"ok":true}""")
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

    private companion object { const val CLOSE = "\u0000close" }
}
