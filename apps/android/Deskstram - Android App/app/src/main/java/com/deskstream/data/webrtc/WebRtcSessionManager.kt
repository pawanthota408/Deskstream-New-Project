package com.deskstream.data.webrtc

import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjection
import com.deskstream.data.signaling.SignalingClient
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.webrtc.AudioSource
import org.webrtc.AudioTrack
import org.webrtc.DataChannel
import org.webrtc.DefaultVideoDecoderFactory
import org.webrtc.DefaultVideoEncoderFactory
import org.webrtc.EglBase
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory
import org.webrtc.RtpReceiver
import org.webrtc.ScreenCapturerAndroid
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.SurfaceTextureHelper
import org.webrtc.VideoSource
import org.webrtc.VideoTrack
import java.nio.ByteBuffer

data class AndroidChatMessage(
    val id: String,
    val sender: String,
    val text: String,
    val outgoing: Boolean,
)

data class AndroidFileOffer(
    val id: String,
    val name: String,
    val size: Long,
)

class WebRtcSessionManager(
    private val context: Context,
    private val signalingClient: SignalingClient,
) {
    val eglBase: EglBase = EglBase.create()

    private val _connectionState = MutableStateFlow(PeerConnection.PeerConnectionState.NEW)
    val connectionState: StateFlow<PeerConnection.PeerConnectionState> = _connectionState.asStateFlow()

    private val _remoteVideoTrack = MutableStateFlow<VideoTrack?>(null)
    val remoteVideoTrack: StateFlow<VideoTrack?> = _remoteVideoTrack.asStateFlow()

    private val _chatMessages = MutableStateFlow<List<AndroidChatMessage>>(emptyList())
    val chatMessages: StateFlow<List<AndroidChatMessage>> = _chatMessages.asStateFlow()

    private val _pendingFileOffer = MutableStateFlow<AndroidFileOffer?>(null)
    val pendingFileOffer: StateFlow<AndroidFileOffer?> = _pendingFileOffer.asStateFlow()

    private val _reverseShareRequest = MutableStateFlow(false)
    val reverseShareRequest: StateFlow<Boolean> = _reverseShareRequest.asStateFlow()

    private val _micMuted = MutableStateFlow(true)
    val micMuted: StateFlow<Boolean> = _micMuted.asStateFlow()

    private var factory: PeerConnectionFactory? = null
    private var peerConnection: PeerConnection? = null
    private var dataChannel: DataChannel? = null
    private var chatChannel: DataChannel? = null
    private var fileChannel: DataChannel? = null
    private var localAudioSource: AudioSource? = null
    private var localAudioTrack: AudioTrack? = null
    private var msgSeq: Long = 0L
    private var screenCapturer: ScreenCapturerAndroid? = null
    private var surfaceTextureHelper: SurfaceTextureHelper? = null
    private var localVideoSource: VideoSource? = null
    private var localVideoTrack: VideoTrack? = null
    private var activeSessionId: String? = null
    private var remoteDescSet = false
    private val pendingIce = mutableListOf<IceCandidate>()

    fun initializeFactory() {
        if (factory != null) return
        PeerConnectionFactory.initialize(
            PeerConnectionFactory.InitializationOptions.builder(context.applicationContext)
                .createInitializationOptions(),
        )
        factory = PeerConnectionFactory.builder()
            .setVideoDecoderFactory(DefaultVideoDecoderFactory(eglBase.eglBaseContext))
            .setVideoEncoderFactory(DefaultVideoEncoderFactory(eglBase.eglBaseContext, true, true))
            .createPeerConnectionFactory()
    }

    fun startSession(sessionId: String, isOfferer: Boolean) {
        initializeFactory()
        activeSessionId = sessionId
        remoteDescSet = false
        pendingIce.clear()

        val iceServers = listOf(
            PeerConnection.IceServer.builder("stun:stun.l.google.com:19302").createIceServer(),
        )
        val rtcConfig = PeerConnection.RTCConfiguration(iceServers).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
        }

        peerConnection = factory?.createPeerConnection(rtcConfig, object : PeerConnection.Observer {
            override fun onSignalingChange(state: PeerConnection.SignalingState?) {}
            override fun onIceConnectionChange(state: PeerConnection.IceConnectionState?) {}
            override fun onIceConnectionReceivingChange(receiving: Boolean) {}
            override fun onIceGatheringChange(state: PeerConnection.IceGatheringState?) {}
            override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>?) {}
            override fun onAddStream(stream: MediaStream?) {}
            override fun onRemoveStream(stream: MediaStream?) {}
            override fun onRenegotiationNeeded() {}

            override fun onIceCandidate(candidate: IceCandidate?) {
                val sid = activeSessionId ?: return
                val payload = JsonObject().apply {
                    addProperty("type", "signal.ice")
                    addProperty("sessionId", sid)
                    if (candidate != null) {
                        add(
                            "candidate",
                            JsonObject().apply {
                                addProperty("candidate", candidate.sdp)
                                addProperty("sdpMid", candidate.sdpMid)
                                addProperty("sdpMLineIndex", candidate.sdpMLineIndex)
                            },
                        )
                    } else {
                        add("candidate", null)
                    }
                }
                signalingClient.send(payload)
            }

            override fun onConnectionChange(newState: PeerConnection.PeerConnectionState?) {
                if (newState != null) _connectionState.value = newState
            }

            override fun onDataChannel(dc: DataChannel?) {
                dc ?: return
                when (dc.label()) {
                    "chat" -> {
                        chatChannel = dc
                        attachChatObserver(dc)
                    }
                    "file" -> {
                        fileChannel = dc
                        attachFileObserver(dc)
                    }
                    else -> dataChannel = dc
                }
            }

            override fun onAddTrack(receiver: RtpReceiver?, mediaStreams: Array<out MediaStream>?) {
                val track = receiver?.track() as? VideoTrack ?: return
                _remoteVideoTrack.value = track
            }
        })

        if (isOfferer) {
            chatChannel = peerConnection?.createDataChannel("chat", DataChannel.Init())?.also {
                attachChatObserver(it)
            }
            fileChannel = peerConnection?.createDataChannel("file", DataChannel.Init())?.also {
                attachFileObserver(it)
            }
            val constraints = MediaConstraints().apply {
                mandatory.add(MediaConstraints.KeyValuePair("OfferToReceiveVideo", "true"))
                mandatory.add(MediaConstraints.KeyValuePair("OfferToReceiveAudio", "true"))
            }
            peerConnection?.createOffer(
                object : SimpleSdpObserver() {
                    override fun onCreateSuccess(sdp: SessionDescription?) {
                        sdp ?: return
                        peerConnection?.setLocalDescription(SimpleSdpObserver(), sdp)
                        signalingClient.send(
                            JsonObject().apply {
                                addProperty("type", "signal.offer")
                                addProperty("sessionId", sessionId)
                                addProperty("sdp", sdp.description)
                            },
                        )
                    }
                },
                constraints,
            )
        }
    }

    fun onRemoteOffer(sessionId: String, sdp: String) {
        if (peerConnection == null) startSession(sessionId, isOfferer = false)
        val desc = SessionDescription(SessionDescription.Type.OFFER, sdp)
        peerConnection?.setRemoteDescription(
            object : SimpleSdpObserver() {
                override fun onSetSuccess() {
                    remoteDescSet = true
                    flushPendingIce()
                    peerConnection?.createAnswer(
                        object : SimpleSdpObserver() {
                            override fun onCreateSuccess(answer: SessionDescription?) {
                                answer ?: return
                                peerConnection?.setLocalDescription(SimpleSdpObserver(), answer)
                                signalingClient.send(
                                    JsonObject().apply {
                                        addProperty("type", "signal.answer")
                                        addProperty("sessionId", sessionId)
                                        addProperty("sdp", answer.description)
                                    },
                                )
                            }
                        },
                        MediaConstraints(),
                    )
                }
            },
            desc,
        )
    }

    fun onRemoteAnswer(sdp: String) {
        val desc = SessionDescription(SessionDescription.Type.ANSWER, sdp)
        peerConnection?.setRemoteDescription(
            object : SimpleSdpObserver() {
                override fun onSetSuccess() {
                    remoteDescSet = true
                    flushPendingIce()
                }
            },
            desc,
        )
    }

    fun onRemoteIce(candidateObj: JsonObject?) {
        candidateObj ?: return
        val sdp = candidateObj.get("candidate")?.asString ?: return
        val sdpMid = candidateObj.get("sdpMid")?.asString ?: ""
        val sdpMLineIndex = candidateObj.get("sdpMLineIndex")?.asInt ?: 0
        val ice = IceCandidate(sdpMid, sdpMLineIndex, sdp)
        if (remoteDescSet) {
            peerConnection?.addIceCandidate(ice)
        } else {
            pendingIce.add(ice)
        }
    }

    private fun flushPendingIce() {
        pendingIce.forEach { peerConnection?.addIceCandidate(it) }
        pendingIce.clear()
    }

    fun startScreenCapture(permissionData: Intent, width: Int = 1280, height: Int = 720, fps: Int = 15) {
        initializeFactory()
        val f = factory ?: return
        stopScreenCapture()
        val capturer = ScreenCapturerAndroid(
            permissionData,
            object : MediaProjection.Callback() {
                override fun onStop() {
                    stopScreenCapture()
                }
            },
        )
        val helper = SurfaceTextureHelper.create("DeskstreamCaptureThread", eglBase.eglBaseContext)
        val source = f.createVideoSource(capturer.isScreencast)
        capturer.initialize(helper, context.applicationContext, source.capturerObserver)
        capturer.startCapture(width, height, fps)
        val track = f.createVideoTrack("deskstream-android-screen", source)
        peerConnection?.addTrack(track, listOf("deskstream-stream"))
        screenCapturer = capturer
        surfaceTextureHelper = helper
        localVideoSource = source
        localVideoTrack = track
    }

    fun stopScreenCapture() {
        runCatching { screenCapturer?.stopCapture() }
        runCatching { screenCapturer?.dispose() }
        screenCapturer = null
        runCatching { localVideoTrack?.dispose() }
        localVideoTrack = null
        runCatching { localVideoSource?.dispose() }
        localVideoSource = null
        runCatching { surfaceTextureHelper?.dispose() }
        surfaceTextureHelper = null
    }

    private fun attachChatObserver(dc: DataChannel) {
        dc.registerObserver(object : DataChannel.Observer {
            override fun onBufferedAmountChange(previousAmount: Long) {}
            override fun onStateChange() {}
            override fun onMessage(buffer: DataChannel.Buffer?) {
                buffer ?: return
                val bytes = ByteArray(buffer.data.remaining())
                buffer.data.get(bytes)
                val raw = String(bytes, Charsets.UTF_8)
                runCatching {
                    val obj = JsonParser.parseString(raw).asJsonObject
                    when (obj.get("type")?.asString) {
                        "chat.msg" -> {
                            val id = obj.get("id")?.asString ?: return
                            val sender = obj.get("sender")?.asString ?: "Remote"
                            val text = obj.get("text")?.asString ?: return
                            if (_chatMessages.value.none { it.id == id }) {
                                _chatMessages.value = _chatMessages.value + AndroidChatMessage(
                                    id = id,
                                    sender = sender,
                                    text = text,
                                    outgoing = false,
                                )
                            }
                            val ack = JsonObject().apply {
                                addProperty("type", "chat.ack")
                                addProperty("id", id)
                            }
                            dc.send(DataChannel.Buffer(ByteBuffer.wrap(ack.toString().toByteArray(Charsets.UTF_8)), false))
                        }
                        "reverse.request" -> {
                            _reverseShareRequest.value = true
                        }
                    }
                }
            }
        })
    }

    private fun attachFileObserver(dc: DataChannel) {
        dc.registerObserver(object : DataChannel.Observer {
            override fun onBufferedAmountChange(previousAmount: Long) {}
            override fun onStateChange() {}
            override fun onMessage(buffer: DataChannel.Buffer?) {
                buffer ?: return
                val bytes = ByteArray(buffer.data.remaining())
                buffer.data.get(bytes)
                val raw = String(bytes, Charsets.UTF_8)
                runCatching {
                    val obj = JsonParser.parseString(raw).asJsonObject
                    if (obj.has("Offer") || obj.get("type")?.asString == "file.offer") {
                        val offer = if (obj.has("Offer")) obj.getAsJsonObject("Offer") else obj
                        val id = offer.get("transfer_id")?.asString ?: offer.get("id")?.asString ?: return
                        val name = offer.get("file_name")?.asString ?: offer.get("name")?.asString ?: "file"
                        val size = offer.get("total_bytes")?.asLong ?: offer.get("size")?.asLong ?: 0L
                        _pendingFileOffer.value = AndroidFileOffer(id = id, name = name, size = size)
                    }
                }
            }
        })
    }

    fun setMicMuted(muted: Boolean) {
        _micMuted.value = muted
        if (localAudioTrack == null && !muted) {
            val source = factory?.createAudioSource(MediaConstraints())
            val track = source?.let { factory?.createAudioTrack("deskstream-audio", it) }
            localAudioSource = source
            localAudioTrack = track
            if (track != null) {
                peerConnection?.addTrack(track, listOf("deskstream-stream"))
            }
        }
        localAudioTrack?.setEnabled(!muted)
    }

    fun sendReverseShareRequest(): Boolean {
        val dc = chatChannel ?: return false
        if (dc.state() != DataChannel.State.OPEN) return false
        val json = JsonObject().apply { addProperty("type", "reverse.request") }.toString()
        return dc.send(DataChannel.Buffer(ByteBuffer.wrap(json.toByteArray(Charsets.UTF_8)), false))
    }

    fun respondReverseShare(accept: Boolean): Boolean {
        _reverseShareRequest.value = false
        val dc = chatChannel ?: return false
        if (dc.state() != DataChannel.State.OPEN) return false
        val json = JsonObject().apply {
            addProperty("type", "reverse.respond")
            addProperty("accept", accept)
        }.toString()
        return dc.send(DataChannel.Buffer(ByteBuffer.wrap(json.toString().toByteArray(Charsets.UTF_8)), false))
    }

    fun respondFileOffer(transferId: String, accept: Boolean): Boolean {
        _pendingFileOffer.value = null
        val dc = fileChannel ?: return false
        if (dc.state() != DataChannel.State.OPEN) return false
        val packet = if (accept) {
            JsonObject().apply {
                add("Accept", JsonObject().apply { addProperty("transfer_id", transferId) })
            }
        } else {
            JsonObject().apply {
                add("Reject", JsonObject().apply { addProperty("transfer_id", transferId) })
            }
        }
        return dc.send(DataChannel.Buffer(ByteBuffer.wrap(packet.toString().toByteArray(Charsets.UTF_8)), false))
    }

    fun sendChatMessage(text: String, senderId: String = "Android"): Boolean {
        val dc = chatChannel ?: dataChannel ?: return false
        if (dc.state() != DataChannel.State.OPEN) return false
        msgSeq += 1
        val id = "msg-${System.currentTimeMillis()}-$msgSeq"
        val payload = JsonObject().apply {
            addProperty("type", "chat.msg")
            addProperty("id", id)
            addProperty("sender", senderId)
            addProperty("text", text)
        }
        val bytes = payload.toString().toByteArray(Charsets.UTF_8)
        val ok = dc.send(DataChannel.Buffer(ByteBuffer.wrap(bytes), false))
        if (ok) {
            _chatMessages.value = _chatMessages.value + AndroidChatMessage(
                id = id,
                sender = senderId,
                text = text,
                outgoing = true,
            )
        }
        return ok
    }

    fun close() {
        stopScreenCapture()
        _remoteVideoTrack.value = null
        _chatMessages.value = emptyList()
        _pendingFileOffer.value = null
        _reverseShareRequest.value = false
        localAudioTrack?.dispose()
        localAudioTrack = null
        localAudioSource?.dispose()
        localAudioSource = null
        fileChannel?.dispose()
        fileChannel = null
        chatChannel?.dispose()
        chatChannel = null
        dataChannel?.dispose()
        dataChannel = null
        peerConnection?.close()
        peerConnection?.dispose()
        peerConnection = null
        activeSessionId = null
        remoteDescSet = false
        pendingIce.clear()
        _connectionState.value = PeerConnection.PeerConnectionState.CLOSED
    }

    fun release() {
        close()
        factory?.dispose()
        factory = null
        eglBase.release()
    }
}

private open class SimpleSdpObserver : SdpObserver {
    override fun onCreateSuccess(p0: SessionDescription?) {}
    override fun onSetSuccess() {}
    override fun onCreateFailure(p0: String?) {}
    override fun onSetFailure(p0: String?) {}
}
