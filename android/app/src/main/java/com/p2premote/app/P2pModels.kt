package com.p2premote.app

import org.json.JSONArray
import org.json.JSONObject

data class P2pDevice(
    val id: String,
    val name: String,
    val os: String,
    val peerAddr: String,
    val ipv6Preferred: Boolean = true,
    val online: Boolean = false
)

data class PortMapping(
    val proto: String,
    val listenPort: Int,
    val targetAddr: String,
    val label: String = ""
) {
    fun toForwardSpec(): String = "${proto.lowercase()}:$listenPort=$targetAddr"
}

data class P2pConfig(
    val pskB64: String,
    val peerAddr: String = "",
    val role: String = "initiator",
    val signalingUrl: String = "",
    val deviceId: String = "android-client",
    val peerDeviceId: String = "",
    val masterToken: String = "",
    val forwards: List<String> = emptyList(),
    val udpFecK: Int = 0,
    val allowRelay: Boolean = false,
    val enableTun: Boolean = false,
    val tunMtu: Int = 1360,
    val tunCidr: String = "10.88.0.2/24",
    val handshakeTimeoutMs: Long = 10_000L
) {
    fun toJson(): String {
        val obj = JSONObject()
        obj.put("psk_b64", pskB64)
        if (peerAddr.isNotBlank()) obj.put("peer_addr", peerAddr)
        obj.put("role", role)
        if (signalingUrl.isNotBlank()) obj.put("signaling_url", signalingUrl)
        if (deviceId.isNotBlank()) obj.put("device_id", deviceId)
        if (peerDeviceId.isNotBlank()) obj.put("peer_device_id", peerDeviceId)
        if (masterToken.isNotBlank()) obj.put("master_token", masterToken)
        val fwdArray = JSONArray()
        forwards.forEach { fwdArray.put(it) }
        obj.put("forwards", fwdArray)
        obj.put("udp_fec_k", udpFecK)
        obj.put("allow_relay", allowRelay)
        obj.put("enable_tun", enableTun)
        obj.put("tun_mtu", tunMtu)
        obj.put("tun_cidr", tunCidr)
        obj.put("handshake_timeout_ms", handshakeTimeoutMs)
        return obj.toString()
    }
}

data class LinkStats(
    val established: Boolean = false,
    val rttMs: Double? = null,
    val currentRtoMs: Double? = null,
    val txBytes: Long = 0L,
    val rxBytes: Long = 0L,
    val retransmits: Long = 0L,
    val udpFecSent: Long = 0L,
    val udpFecRecovered: Long = 0L
)

data class P2pStatus(
    val version: String = "",
    val state: String = "disconnected",
    val role: String = "initiator",
    val peerAddr: String? = null,
    val localAddr: String? = null,
    val hasPsk: Boolean = false,
    val hasMasterToken: Boolean = false,
    val allowRelay: Boolean = false,
    val enableTun: Boolean = false,
    val tunAttached: Boolean = false,
    val tunMtu: Int? = null,
    val rpcConnected: Boolean = false,
    val forwardsCount: Int = 0,
    val udpFecK: Int = 0,
    val stats: LinkStats? = null,
    val lastError: String? = null
)

data class FileEntry(
    val name: String,
    val path: String,
    val isDir: Boolean,
    val size: Long,
    val modifiedUnix: Long,
    val readonly: Boolean
)

data class TransferResult(
    val ok: Boolean,
    val localPath: String,
    val remotePath: String,
    val sha256: String,
    val errorCode: Int = 0
)

data class PowerResult(
    val accepted: Boolean,
    val dryRun: Boolean,
    val executedCommand: String,
    val message: String
)

object P2pPresets {
    fun sunshineMoonlight(): List<PortMapping> = listOf(
        PortMapping("tcp", 47984, "127.0.0.1:47984", "Sunshine HTTPS"),
        PortMapping("tcp", 47989, "127.0.0.1:47989", "Sunshine HTTP"),
        PortMapping("tcp", 47990, "127.0.0.1:47990", "Sunshine Web UI"),
        PortMapping("tcp", 48010, "127.0.0.1:48010", "Sunshine RTSP"),
        PortMapping("udp", 47998, "127.0.0.1:47998", "Video Stream"),
        PortMapping("udp", 47999, "127.0.0.1:47999", "Control"),
        PortMapping("udp", 48000, "127.0.0.1:48000", "Audio Stream"),
        PortMapping("udp", 48002, "127.0.0.1:48002", "Mic"),
        PortMapping("udp", 48010, "127.0.0.1:48010", "Video/Audio Alt")
    )

    fun rdpPreset(): List<PortMapping> = listOf(
        PortMapping("tcp", 3389, "127.0.0.1:3389", "Windows RDP")
    )

    fun sshPreset(): List<PortMapping> = listOf(
        PortMapping("tcp", 22, "127.0.0.1:22", "SSH")
    )
}

object P2pJsonParser {
    fun parseStatus(json: String): P2pStatus {
        val obj = JSONObject(json)
        val statsObj = obj.optJSONObject("tunnel_stats")
        val stats = statsObj?.let {
            LinkStats(
                established = it.optBoolean("established", false),
                rttMs = if (it.isNull("rtt_ms")) null else it.optDouble("rtt_ms"),
                currentRtoMs = if (it.isNull("current_rto_ms")) null else it.optDouble("current_rto_ms"),
                txBytes = it.optLong("tx_bytes", 0L),
                rxBytes = it.optLong("rx_bytes", 0L),
                retransmits = it.optLong("retransmits", 0L),
                udpFecSent = it.optLong("udp_fec_sent", 0L),
                udpFecRecovered = it.optLong("udp_fec_recovered", 0L)
            )
        }
        return P2pStatus(
            version = obj.optString("version", ""),
            state = obj.optString("state", "unknown"),
            role = obj.optString("role", "initiator"),
            peerAddr = if (obj.isNull("peer_addr")) null else obj.optString("peer_addr"),
            localAddr = if (obj.isNull("local_addr")) null else obj.optString("local_addr"),
            hasPsk = obj.optBoolean("has_psk", false),
            hasMasterToken = obj.optBoolean("has_master_token", false),
            allowRelay = obj.optBoolean("allow_relay", false),
            enableTun = obj.optBoolean("enable_tun", false),
            tunAttached = obj.optBoolean("tun_attached", false),
            tunMtu = if (obj.isNull("tun_mtu")) null else obj.optInt("tun_mtu"),
            rpcConnected = obj.optBoolean("rpc_connected", false),
            forwardsCount = obj.optInt("forwards_count", 0),
            udpFecK = obj.optInt("udp_fec_k", 0),
            stats = stats,
            lastError = if (obj.isNull("last_error")) null else obj.optString("last_error")
        )
    }

    fun parseFileList(json: String): List<FileEntry> {
        val arr = JSONArray(json)
        val result = ArrayList<FileEntry>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            result.add(
                FileEntry(
                    name = obj.optString("name", ""),
                    path = obj.optString("path", ""),
                    isDir = obj.optBoolean("is_dir", false),
                    size = obj.optLong("size", 0L),
                    modifiedUnix = obj.optLong("modified_unix", 0L),
                    readonly = obj.optBoolean("readonly", false)
                )
            )
        }
        return result
    }

    fun parseTransfer(json: String): TransferResult {
        val obj = JSONObject(json)
        return TransferResult(
            ok = obj.optBoolean("ok", false),
            localPath = obj.optString("local_path", ""),
            remotePath = obj.optString("remote_path", ""),
            sha256 = obj.optString("sha256", ""),
            errorCode = obj.optInt("error_code", 0)
        )
    }

    fun parsePowerResult(json: String): PowerResult {
        val obj = JSONObject(json)
        return PowerResult(
            accepted = obj.optBoolean("accepted", false),
            dryRun = obj.optBoolean("dry_run", false),
            executedCommand = obj.optString("executed_command", ""),
            message = obj.optString("message", "")
        )
    }
}
