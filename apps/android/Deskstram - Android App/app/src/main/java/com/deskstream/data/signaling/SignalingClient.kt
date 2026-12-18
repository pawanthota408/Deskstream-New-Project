package com.deskstream.data.signaling

import com.google.gson.Gson
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.TimeUnit
import kotlin.math.min
import kotlin.random.Random

enum class SignalingConnectionState {
    OFFLINE,
    CONNECTING,
    ONLINE,
    RECONNECTING,
}

sealed interface SignalingEvent {
    data class Registered(val deviceId: String) : SignalingEvent
    data class PresenceStatus(val targetId: String, val online: Boolean) : SignalingEvent
    data class SessionPending(val sessionId: String, val targetId: String) : SignalingEvent
    data class SessionIncoming(val sessionId: String, val callerId: String) : SignalingEvent
    data class SessionAccepted(val sessionId: String) : SignalingEvent
    data class SessionRejected(val sessionId: String) : SignalingEvent
    data class SessionEnded(val sessionId: String) : SignalingEvent
    data class SdpOffer(val sessionId: String, val sdp: String) : SignalingEvent
    data class SdpAnswer(val sessionId: String, val sdp: String) : SignalingEvent
    data class IceCandidate(val sessionId: String, val candidate: JsonObject?) : SignalingEvent
    data class Error(val code: String, val message: String) : SignalingEvent
}

class SignalingClient(
    private val endpointUrl: String,
    private val identity: AndroidDeviceIdentity,
) {
    private val gson = Gson()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val client = OkHttpClient.Builder()
        .pingInterval(25, TimeUnit.SECONDS)
        .connectTimeout(10, TimeUnit.SECONDS)
        .build()

    private val _state = MutableStateFlow(SignalingConnectionState.OFFLINE)
    val state: StateFlow<SignalingConnectionState> = _state.asStateFlow()

    private val _events = MutableSharedFlow<SignalingEvent>(extraBufferCapacity = 64)
    val events: SharedFlow<SignalingEvent> = _events.asSharedFlow()

    private var webSocket: WebSocket? = null
    private var reconnectJob: Job? = null
    private var reconnectAttempt = 0
    private var manuallyClosed = false

    fun connect() {
        if (_state.value == SignalingConnectionState.CONNECTING ||
            _state.value == SignalingConnectionState.ONLINE
        ) {
            return
        }
        manuallyClosed = false
        reconnectJob?.cancel()
        openSocket()
    }

    private fun openSocket() {
        _state.value = if (reconnectAttempt == 0) {
            SignalingConnectionState.CONNECTING
        } else {
            SignalingConnectionState.RECONNECTING
        }
        val request = Request.Builder().url(endpointUrl).build()
        webSocket = client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                reconnectAttempt = 0
                val reg = JsonObject().apply {
                    addProperty("type", "register")
                    addProperty("deviceId", identity.deviceId)
                    addProperty("authToken", identity.authToken)
                }
                webSocket.send(gson.toJson(reg))
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                handleMessage(text)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                _state.value = SignalingConnectionState.OFFLINE
                if (!manuallyClosed) scheduleReconnect()
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                _state.value = SignalingConnectionState.OFFLINE
                if (!manuallyClosed) scheduleReconnect()
            }
        })
    }

    private fun scheduleReconnect() {
        reconnectJob?.cancel()
        reconnectJob = scope.launch {
            reconnectAttempt += 1
            val baseMs = min(30_000L, 1000L * (1L shl min(reconnectAttempt, 5)))
            val jitterMs = Random.nextLong(0, 500)
            delay(baseMs + jitterMs)
            if (!manuallyClosed) openSocket()
        }
    }

    private fun handleMessage(text: String) {
        val obj = runCatching { JsonParser.parseString(text).asJsonObject }.getOrNull() ?: return
        val type = obj.get("type")?.asString ?: return
        when (type) {
            "registered" -> {
                _state.value = SignalingConnectionState.ONLINE
                _events.tryEmit(SignalingEvent.Registered(obj.get("deviceId")?.asString ?: identity.deviceId))
            }
            "presence.status" -> {
                _events.tryEmit(
                    SignalingEvent.PresenceStatus(
                        targetId = obj.get("targetId")?.asString ?: "",
                        online = obj.get("online")?.asBoolean ?: false,
                    ),
                )
            }
            "session.pending" -> {
                _events.tryEmit(
                    SignalingEvent.SessionPending(
                        sessionId = obj.get("sessionId")?.asString ?: "",
                        targetId = obj.get("targetId")?.asString ?: "",
                    ),
                )
            }
            "session.incoming" -> {
                _events.tryEmit(
                    SignalingEvent.SessionIncoming(
                        sessionId = obj.get("sessionId")?.asString ?: "",
                        callerId = obj.get("callerId")?.asString ?: "",
                    ),
                )
            }
            "session.accepted" -> {
                _events.tryEmit(SignalingEvent.SessionAccepted(obj.get("sessionId")?.asString ?: ""))
            }
            "session.rejected" -> {
                _events.tryEmit(SignalingEvent.SessionRejected(obj.get("sessionId")?.asString ?: ""))
            }
            "session.ended" -> {
                _events.tryEmit(SignalingEvent.SessionEnded(obj.get("sessionId")?.asString ?: ""))
            }
            "signal.offer" -> {
                _events.tryEmit(
                    SignalingEvent.SdpOffer(
                        sessionId = obj.get("sessionId")?.asString ?: "",
                        sdp = obj.get("sdp")?.asString ?: "",
                    ),
                )
            }
            "signal.answer" -> {
                _events.tryEmit(
                    SignalingEvent.SdpAnswer(
                        sessionId = obj.get("sessionId")?.asString ?: "",
                        sdp = obj.get("sdp")?.asString ?: "",
                    ),
                )
            }
            "signal.ice" -> {
                val cand = obj.get("candidate")?.takeIf { it.isJsonObject }?.asJsonObject
                _events.tryEmit(
                    SignalingEvent.IceCandidate(
                        sessionId = obj.get("sessionId")?.asString ?: "",
                        candidate = cand,
                    ),
                )
            }
            "error" -> {
                _events.tryEmit(
                    SignalingEvent.Error(
                        code = obj.get("code")?.asString ?: "ERROR",
                        message = obj.get("message")?.asString ?: "Signaling error",
                    ),
                )
            }
        }
    }

    fun send(payload: JsonObject): Boolean = webSocket?.send(gson.toJson(payload)) ?: false

    fun lookupPresence(targetId: String): Boolean = send(
        JsonObject().apply {
            addProperty("type", "presence.lookup")
            addProperty("targetId", targetId)
        },
    )

    fun requestSession(targetId: String): Boolean = send(
        JsonObject().apply {
            addProperty("type", "session.request")
            addProperty("targetId", targetId)
        },
    )

    fun respondSession(sessionId: String, accept: Boolean): Boolean = send(
        JsonObject().apply {
            addProperty("type", if (accept) "session.accept" else "session.reject")
            addProperty("sessionId", sessionId)
        },
    )

    fun endSession(sessionId: String): Boolean = send(
        JsonObject().apply {
            addProperty("type", "session.end")
            addProperty("sessionId", sessionId)
        },
    )

    fun disconnect() {
        manuallyClosed = true
        reconnectJob?.cancel()
        webSocket?.close(1000, "Client closed")
        webSocket = null
        _state.value = SignalingConnectionState.OFFLINE
    }
}
