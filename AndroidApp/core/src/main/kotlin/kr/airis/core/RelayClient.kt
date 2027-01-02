package kr.airis.core

import java.io.IOException
import java.net.Proxy
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.putJsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

class ApiException(val status: Int, message: String) : IOException(message)

sealed interface StreamItem {
    data object Open : StreamItem
    data class Event(val event: ServerEvent) : StreamItem
}

class ServerConfig(val baseUrl: String)

private val sharedHttp = OkHttpClient.Builder()
    // Requests must not follow a redirect or pass through an HTTP proxy.
    .followRedirects(false)
    .followSslRedirects(false)
    .proxy(Proxy.NO_PROXY)
    .connectTimeout(10, TimeUnit.SECONDS)
    .readTimeout(30, TimeUnit.SECONDS)
    .build()

/** Side questions run up to five minutes on the server, so the read timeout covers that. */
private val sideHttp: OkHttpClient = sharedHttp.newBuilder().readTimeout(6, TimeUnit.MINUTES).build()

class RelayClient(private val config: ServerConfig) {
    private val jsonType = "application/json".toMediaType()

    private fun request(path: String) = Request.Builder()
        .url(config.baseUrl + path)

    private fun error(response: Response): ApiException {
        val message = if (response.code == 401) "The server refused the request. Check the server address." else runCatching {
            json.parseToJsonElement(response.peekBody(64 * 1024).string())
                .jsonObject["message"]?.jsonPrimitive?.contentOrNull
        }.getOrNull() ?: "Server error (${response.code})"
        return ApiException(response.code, message)
    }

    private suspend fun call(request: Request, http: OkHttpClient = sharedHttp): String = suspendCancellableCoroutine { cont ->
        val call = http.newCall(request)
        cont.invokeOnCancellation { call.cancel() }
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) = cont.resumeWithException(e)

            override fun onResponse(call: Call, response: Response) {
                val result = runCatching {
                    response.use { if (it.isSuccessful) it.body.string() else throw error(it) }
                }
                result.fold(cont::resume, cont::resumeWithException)
            }
        })
    }

    private suspend fun callBytes(request: Request): ByteArray = suspendCancellableCoroutine { cont ->
        val call = sharedHttp.newCall(request)
        cont.invokeOnCancellation { call.cancel() }
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) = cont.resumeWithException(e)

            override fun onResponse(call: Call, response: Response) {
                val result = runCatching {
                    response.use { if (it.isSuccessful) it.body.bytes() else throw error(it) }
                }
                result.fold(cont::resume, cont::resumeWithException)
            }
        })
    }

    private fun body(o: JsonObject): RequestBody = o.toString().toRequestBody(jsonType)
    private val empty get() = ByteArray(0).toRequestBody(jsonType)

    private fun engineBody(engine: Engine, model: String?, effort: String?) = body(
        buildJsonObject {
            put("engine", engine.wire)
            if (!model.isNullOrBlank()) put("model", model.trim())
            if (!effort.isNullOrBlank()) put("effort", effort.trim())
        },
    )

    suspend fun delegateJobs(): List<DelegateJob> = parseDelegateJobs(call(request("/v1/agents").build()))

    suspend fun list(): List<Conversation> = parseConversationList(call(request("/v1/conversations").build()))

    /**
     * GET /v1/health. A server without the route (404) or a body that is not JSON is an old server
     * and reports no API version. Other failures are thrown as they are (network errors stay offline).
     */
    suspend fun health(): Health = try {
        val o = json.parseToJsonElement(call(request("/v1/health").build())).jsonObject
        Health(
            ok = o["ok"]?.jsonPrimitive?.booleanOrNull == true,
            version = o["version"]?.jsonPrimitive?.contentOrNull,
            api = o["api"]?.jsonPrimitive?.contentOrNull,
        )
    } catch (e: ApiException) {
        if (e.status == 404) Health(ok = false, version = null, api = null) else throw e
    } catch (_: IllegalArgumentException) {
        Health(ok = false, version = null, api = null)
    }

    /** Subscription usage. A 404 means an old server; the caller detects this. */
    suspend fun usage(refresh: Boolean): UsageResponse = json.decodeFromString(
        UsageResponse.serializer(),
        call(request(if (refresh) "/v1/usage?refresh=1" else "/v1/usage").build()),
    )

    /** Empty on a server that does not offer the list yet. */
    suspend fun models(): ModelCatalog = try {
        parseModels(call(request("/v1/models").build()))
    } catch (e: ApiException) {
        if (e.status == 404) emptyMap() else throw e
    }

    suspend fun history(id: Long): Snapshot = json.decodeFromString(
        Snapshot.serializer(),
        call(request("/v1/conversations/$id").build()),
    )

    suspend fun create(engine: Engine, model: String?, effort: String?): Conversation = json.decodeFromString(
        Conversation.serializer(),
        call(request("/v1/conversations").post(engineBody(engine, model, effort)).build()),
    )

    suspend fun send(id: Long, text: String, attachments: List<String> = emptyList(), queue: Boolean = false) {
        call(
            request("/v1/conversations/$id/messages").post(
                body(
                    buildJsonObject {
                        if (text.isNotEmpty()) put("text", text)
                        if (queue) put("queue", true)
                        if (attachments.isNotEmpty()) putJsonArray("attachments") { attachments.forEach { add(JsonPrimitive(it)) } }
                    },
                ),
            ).build(),
        )
    }

    suspend fun dashboards(): List<DashboardSummary> =
        json.decodeFromString(call(request("/v1/dashboards").build()))

    suspend fun dashboard(id: String): Dashboard =
        json.decodeFromString(call(request("/v1/dashboards/$id").build()))

    suspend fun workDetail(id: Long, item: String): WorkDetail =
        json.decodeFromString(call(request("/v1/conversations/$id/work/$item").build()))

    suspend fun queueAction(id: Long, qid: String, send: Boolean) {
        val builder = request("/v1/conversations/$id/queue/$qid" + if (send) "/send" else "")
        call(if (send) builder.post(body(buildJsonObject {})).build() else builder.delete().build())
    }

    /** PATCH: at least one of [title] (non-blank) and [archived]. The server answers the conversation as it is now. */
    suspend fun update(id: Long, title: String? = null, archived: Boolean? = null): Conversation = json.decodeFromString(
        Conversation.serializer(),
        call(
            request("/v1/conversations/$id").patch(
                body(
                    buildJsonObject {
                        if (title != null) put("title", title)
                        if (archived != null) put("archived", archived)
                    },
                ),
            ).build(),
        ),
    )

    /**
     * POST /v1/conversations/{id}/fork: the new conversation. Its title is [title] when given, else the
     * server's default. The server answers 400 `unsupported` when the engine cannot split here.
     */
    suspend fun fork(id: Long, title: String? = null): Conversation = json.decodeFromString(
        Conversation.serializer(),
        call(
            request("/v1/conversations/$id/fork").post(
                body(buildJsonObject { if (!title.isNullOrBlank()) put("title", title.trim()) }),
            ).build(),
        ),
    )

    /**
     * POST /v1/conversations/{id}/btw: one side question, answered without changing the conversation.
     * A side answer can take minutes, so it gets a longer read timeout than other requests.
     */
    suspend fun btw(id: Long, text: String, history: List<Exchange>): String {
        val reply = json.parseToJsonElement(
            call(
                request("/v1/conversations/$id/btw").post(
                    body(
                        buildJsonObject {
                            put("text", text)
                            putJsonArray("history") {
                                history.forEach { h ->
                                    add(buildJsonObject { put("question", h.question); put("answer", h.answer) })
                                }
                            }
                        },
                    ),
                ).build(),
                sideHttp,
            ),
        ).jsonObject
        return reply["answer"]?.jsonPrimitive?.contentOrNull ?: throw IllegalArgumentException("No answer in the reply.")
    }

    suspend fun compact(id: Long) {
        call(request("/v1/conversations/$id/compact").post(empty).build())
    }

    /** Uploads the raw bytes; the server answers the id to name in [send]. */
    suspend fun upload(name: String, bytes: ByteArray): UploadedAttachment = json.decodeFromString(
        UploadedAttachment.serializer(),
        call(
            request("/v1/attachments?name=${attachmentQueryName(name)}")
                .post(bytes.toRequestBody("application/octet-stream".toMediaType()))
                .build(),
        ),
    )

    /** The file as it was uploaded. */
    suspend fun attachment(id: String): ByteArray = callBytes(request("/v1/attachments/$id").build())

    suspend fun interrupt(id: Long) {
        call(request("/v1/conversations/$id/interrupt").post(empty).build())
    }

    suspend fun switchEngine(id: Long, engine: Engine, model: String?, effort: String?): Conversation =
        json.decodeFromString(
            Conversation.serializer(),
            call(request("/v1/conversations/$id/engine").post(engineBody(engine, model, effort)).build()),
        )

    suspend fun delete(id: Long) {
        call(request("/v1/conversations/$id").delete().build())
    }

    /** POST /v1/push/devices: the device token for push notifications. */
    suspend fun registerPush(token: String) {
        call(request("/v1/push/devices").post(pushBody(token)).build())
    }

    /** DELETE /v1/push/devices with the same body as the registration. */
    suspend fun unregisterPush(token: String) {
        call(request("/v1/push/devices").delete(pushBody(token)).build())
    }

    suspend fun pushCapabilities(): PushCapabilities = parsePushCapabilities(call(request("/v1/push").build()))

    private fun pushBody(token: String): RequestBody = pushDeviceBody(token).toRequestBody(jsonType)

    /**
     * The event stream. Completes or throws when the connection ends; the caller reconnects.
     * [ping] is the server's keep-alive interval in seconds: longer means fewer radio wake-ups.
     */
    fun events(ping: Int): Flow<StreamItem> = channelFlow {
        val seconds = ping.coerceIn(20, 600)
        val client = sharedHttp.newBuilder().readTimeout(seconds * 2 + 30L, TimeUnit.SECONDS).build()
        val call = client.newCall(request("/v1/events?ping=$seconds").header("Accept", "text/event-stream").build())
        launch(Dispatchers.IO) {
            try {
                call.execute().use { response ->
                    if (!response.isSuccessful) throw error(response)
                    send(StreamItem.Open)
                    val source = response.body.source()
                    val decoder = SseDecoder()
                    while (true) {
                        val line = source.readUtf8Line() ?: break
                        val data = decoder.feed(line) ?: continue
                        parseEvent(data)?.let { send(StreamItem.Event(it)) }
                    }
                }
                channel.close()
            } catch (e: IOException) {
                channel.close(e)
            }
        }
        awaitClose { call.cancel() }
    }.buffer(Channel.UNLIMITED)
}
