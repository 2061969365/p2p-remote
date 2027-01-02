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
    val fallbackControllerUrls: List<String> = emptyList(),
    val deviceId: String = "android-client",
    val peerDeviceId: String = "",
    val masterToken: String = "",
    val forwards: List<String> = emptyList(),
    val udpFecK: Int = 0,
    val allowRelay: Boolean = false,
    val enableTun: Boolean = false,
    val tunMtu: Int = 1280,
    val tunCidr: String = "10.88.0.2/24",
    val handshakeTimeoutMs: Long = 10_000L,
    val disableIpv6: Boolean = false,
    val fsEnabled: Boolean = true,
    val fsAllowedRoots: List<String> = emptyList()
) {
    fun toJson(): String {
        val obj = JSONObject()
        obj.put("psk_b64", pskB64)
        if (peerAddr.isNotBlank()) obj.put("peer_addr", peerAddr)
        obj.put("role", role)
        if (signalingUrl.isNotBlank()) obj.put("signaling_url", signalingUrl)
        val fallbackArray = JSONArray()
        fallbackControllerUrls
            .map { it.trim().trimEnd('/') }
            .filter { it.isNotEmpty() }
            .distinct()
            .forEach { fallbackArray.put(it) }
        obj.put("fallback_controller_urls", fallbackArray)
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
        obj.put("disable_ipv6", disableIpv6)
        obj.put("fs_enabled", fsEnabled)
        val rootsArray = JSONArray()
        fsAllowedRoots.forEach { rootsArray.put(it) }
        obj.put("fs_allowed_roots", rootsArray)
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

private val PUNCHING_LINK_STATES = setOf(
    "discovering",
    "probing",
    "punching",
    "punching_lan",
    "punching_ipv6",
    "punching_ipv4",
    "handshaking"
)

data class StatusLink(
    val peerDeviceId: String,
    val state: String,
    val pathKind: String = "direct_ipv4",
    val rttMs: Double? = null,
    val peerAddr: String? = null,
    val localAddr: String? = null,
    val phaseDetail: String = "",
    val attemptCount: Int = 0
) {
    val isConnected: Boolean
        get() = state.equals("connected", ignoreCase = true)

    val isPunching: Boolean
        get() = state.lowercase() in PUNCHING_LINK_STATES
}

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
    val tunActive: Boolean = false,
    val tunIp: String? = null,
    val tunError: String? = null,
    val tunMtu: Int? = null,
    val rpcConnected: Boolean = false,
    val controllerConnected: Boolean = false,
    val connectedPeers: List<String> = emptyList(),
    val links: List<StatusLink> = emptyList(),
    val forwardsCount: Int = 0,
    val udpFecK: Int = 0,
    val stats: LinkStats? = null,
    val lastError: String? = null,
    val localApiUrl: String? = null
) {
    fun isPeerConnected(deviceId: String): Boolean {
        if (deviceId.isBlank()) return false
        return links.any { it.peerDeviceId == deviceId && it.isConnected }
    }
}

data class ShortcutEntry(
    val label: String,
    val path: String,
    val kind: String
)

data class ShortcutsResult(
    val roots: List<String>,
    val shortcuts: List<ShortcutEntry>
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
    val errorCode: Int = 0,
    val error: String? = null
)

data class PowerResult(
    val accepted: Boolean,
    val dryRun: Boolean,
    val executedCommand: String,
    val message: String,
    val errorCode: Int = 0,
    val error: String? = null
)

data class BindPayload(
    val controllerUrl: String,
    val token: String,
    val fallbackControllerUrl: String? = null
)

data class DeviceCapabilities(
    val fileManager: Boolean = false,
    val powerControl: Boolean = false,
    val tunSupported: Boolean = false
)

data class DeviceItem(
    val deviceId: String,
    val name: String,
    val os: String,
    val arch: String = "",
    val version: String = "",
    val online: Boolean = false,
    val natType: String = "",
    val portStep: Int = 0,
    val ipv4Candidates: List<String> = emptyList(),
    val ipv6Candidates: List<String> = emptyList(),
    val virtualIp: String? = null,
    val lastSeenUnix: Long = 0L,
    val capabilities: DeviceCapabilities = DeviceCapabilities()
) {
    val bestIpv6: String?
        get() = ipv6Candidates.firstOrNull { it.isNotBlank() }

    val bestIpv4: String?
        get() = ipv4Candidates.firstOrNull { it.isNotBlank() }

    val preferredPeerAddr: String?
        get() = bestIpv6 ?: bestIpv4

    val isWindows: Boolean
        get() = os.equals("windows", ignoreCase = true)

    val isLinux: Boolean
        get() = os.equals("linux", ignoreCase = true)
}

data class LinkItem(
    val fromDeviceId: String,
    val toDeviceId: String,
    val state: String,
    val pathKind: String,
    val peerEndpoint: String,
    val rttMs: Double,
    val lossPct: Double,
    val txBytes: Long,
    val rxBytes: Long,
    val retransmits: Long,
    val udpFecSent: Long,
    val udpFecRecovered: Long,
    val updatedAtUnix: Long,
    val phaseDetail: String = "",
    val attemptCount: Int = 0
) {
    val isIpv6: Boolean
        get() = pathKind.equals("direct_ipv6", ignoreCase = true)

    val isConnected: Boolean
        get() = state.equals("connected", ignoreCase = true)

    val isPunching: Boolean
        get() = state.lowercase() in PUNCHING_LINK_STATES
}

data class MemberConfigItem(
    val deviceId: String,
    val name: String,
    val virtualIp: String? = null,
    val sharedRoutes: List<String> = emptyList(),
    val roleHint: String? = null
) {
    fun toJsonObject(): JSONObject {
        val obj = JSONObject()
        obj.put("device_id", deviceId)
        obj.put("name", name)
        if (virtualIp != null) obj.put("virtual_ip", virtualIp) else obj.put("virtual_ip", JSONObject.NULL)
        val routes = JSONArray()
        sharedRoutes.forEach { routes.put(it) }
        obj.put("shared_routes", routes)
        if (roleHint != null) obj.put("role_hint", roleHint) else obj.put("role_hint", JSONObject.NULL)
        return obj
    }
}

data class PortMappingRule(
    val id: String,
    val name: String,
    val preset: String? = null,
    val sourceDeviceId: String,
    val targetDeviceId: String,
    val proto: String,
    val listenAddr: String,
    val targetAddr: String,
    val enabled: Boolean = true
) {
    fun toJsonObject(): JSONObject {
        val obj = JSONObject()
        obj.put("id", id)
        obj.put("name", name)
        if (preset != null) obj.put("preset", preset) else obj.put("preset", JSONObject.NULL)
        obj.put("source_device_id", sourceDeviceId)
        obj.put("target_device_id", targetDeviceId)
        obj.put("proto", proto.lowercase())
        obj.put("listen_addr", listenAddr)
        obj.put("target_addr", targetAddr)
        obj.put("enabled", enabled)
        return obj
    }
}

data class NetworkConfig(
    val mode: String = "port_forward",
    val virtualCidr: String = "10.3.2.0/24",
    val transportPref: String = "ipv6_first",
    val udpFecK: Int = 4,
    val denseLargeStepWindow: Int = 256,
    val allowRelay: Boolean = false,
    val allowFileProxy: Boolean = false,
    val members: List<MemberConfigItem> = emptyList(),
    val portMappings: List<PortMappingRule> = emptyList(),
    val updatedAtUnix: Long = 0L
) {
    fun toJson(): String {
        val obj = JSONObject()
        obj.put("mode", mode)
        obj.put("virtual_cidr", virtualCidr)
        obj.put("transport_pref", transportPref)
        obj.put("udp_fec_k", udpFecK)
        obj.put("dense_large_step_window", denseLargeStepWindow)
        obj.put("allow_relay", allowRelay)
        obj.put("allow_file_proxy", allowFileProxy)
        val memberArr = JSONArray()
        members.forEach { memberArr.put(it.toJsonObject()) }
        obj.put("members", memberArr)
        val mappingArr = JSONArray()
        portMappings.forEach { mappingArr.put(it.toJsonObject()) }
        obj.put("port_mappings", mappingArr)
        obj.put("updated_at_unix", updatedAtUnix)
        return obj.toString()
    }
}

data class NetworkJson(
    val rawJson: String,
    val config: NetworkConfig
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
            tunActive = obj.optBoolean("tun_active", false),
            tunIp = if (obj.isNull("tun_ip")) null else obj.optString("tun_ip").takeIf { it.isNotBlank() },
            tunError = if (obj.isNull("tun_error")) null else obj.optString("tun_error").takeIf { it.isNotBlank() },
            tunMtu = if (obj.isNull("tun_mtu")) null else obj.optInt("tun_mtu"),
            rpcConnected = obj.optBoolean("rpc_connected", false),
            controllerConnected = obj.optBoolean("controller_connected", false),
            connectedPeers = parseStringArray(obj.optJSONArray("connected_peers")),
            links = parseStatusLinks(obj.optJSONArray("links")),
            forwardsCount = obj.optInt("forwards_count", 0),
            udpFecK = obj.optInt("udp_fec_k", 0),
            stats = stats,
            lastError = if (obj.isNull("last_error")) null else obj.optString("last_error"),
            localApiUrl = if (obj.isNull("local_api_url")) null else obj.optString("local_api_url").takeIf { it.isNotBlank() }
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
            errorCode = obj.optInt("error_code", 0),
            error = if (obj.isNull("error")) null else obj.optString("error").ifBlank { null }
        )
    }

    fun parsePowerResult(json: String): PowerResult {
        val obj = JSONObject(json)
        return PowerResult(
            accepted = obj.optBoolean("accepted", false),
            dryRun = obj.optBoolean("dry_run", false),
            executedCommand = obj.optString("executed_command", ""),
            message = obj.optString("message", ""),
            errorCode = obj.optInt("error_code", 0),
            error = if (obj.isNull("error")) null else obj.optString("error").ifBlank { null }
        )
    }

    fun parseDevices(json: String): List<DeviceItem> {
        val arr = JSONArray(json)
        val result = ArrayList<DeviceItem>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            val capsObj = obj.optJSONObject("capabilities")
            val caps = DeviceCapabilities(
                fileManager = capsObj?.optBoolean("file_manager", false) ?: false,
                powerControl = capsObj?.optBoolean("power_control", false) ?: false,
                tunSupported = capsObj?.optBoolean("tun_supported", false) ?: false
            )
            result.add(
                DeviceItem(
                    deviceId = obj.optString("device_id", ""),
                    name = obj.optString("name", ""),
                    os = obj.optString("os", ""),
                    arch = obj.optString("arch", ""),
                    version = obj.optString("version", ""),
                    online = obj.optBoolean("online", false),
                    natType = obj.optString("nat_type", ""),
                    portStep = obj.optInt("port_step", 0),
                    ipv4Candidates = parseStringArray(obj.optJSONArray("ipv4_candidates")),
                    ipv6Candidates = parseStringArray(obj.optJSONArray("ipv6_candidates")),
                    virtualIp = if (obj.isNull("virtual_ip")) null else obj.optString("virtual_ip").ifBlank { null },
                    lastSeenUnix = obj.optLong("last_seen_unix", 0L),
                    capabilities = caps
                )
            )
        }
        return result
    }

    fun parseLinks(json: String): List<LinkItem> {
        val arr = JSONArray(json)
        val result = ArrayList<LinkItem>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            result.add(
                LinkItem(
                    fromDeviceId = obj.optString("from_device_id", ""),
                    toDeviceId = obj.optString("to_device_id", ""),
                    state = obj.optString("state", "unknown"),
                    pathKind = obj.optString("path_kind", "direct_ipv4"),
                    peerEndpoint = obj.optString("peer_endpoint", ""),
                    rttMs = obj.optDouble("rtt_ms", 0.0).let { if (it.isFinite()) it else 0.0 },
                    lossPct = obj.optDouble("loss_pct", 0.0).let { if (it.isFinite()) it else 0.0 },
                    txBytes = obj.optLong("tx_bytes", 0L),
                    rxBytes = obj.optLong("rx_bytes", 0L),
                    retransmits = obj.optLong("retransmits", 0L),
                    udpFecSent = obj.optLong("udp_fec_sent", 0L),
                    udpFecRecovered = obj.optLong("udp_fec_recovered", 0L),
                    updatedAtUnix = obj.optLong("updated_at_unix", 0L),
                    phaseDetail = obj.optString("phase_detail", ""),
                    attemptCount = obj.optInt("attempt_count", 0)
                )
            )
        }
        return result
    }

    fun parseNetwork(json: String): NetworkConfig {
        val obj = JSONObject(json)
        val membersArr = obj.optJSONArray("members")
        val members = ArrayList<MemberConfigItem>()
        if (membersArr != null) {
            for (i in 0 until membersArr.length()) {
                val m = membersArr.getJSONObject(i)
                members.add(
                    MemberConfigItem(
                        deviceId = m.optString("device_id", ""),
                        name = m.optString("name", ""),
                        virtualIp = if (m.isNull("virtual_ip")) null else m.optString("virtual_ip").ifBlank { null },
                        sharedRoutes = parseStringArray(m.optJSONArray("shared_routes")),
                        roleHint = if (m.isNull("role_hint")) null else m.optString("role_hint").ifBlank { null }
                    )
                )
            }
        }
        val mappingsArr = obj.optJSONArray("port_mappings")
        val mappings = ArrayList<PortMappingRule>()
        if (mappingsArr != null) {
            for (i in 0 until mappingsArr.length()) {
                val r = mappingsArr.getJSONObject(i)
                mappings.add(
                    PortMappingRule(
                        id = r.optString("id", ""),
                        name = r.optString("name", ""),
                        preset = if (r.isNull("preset")) null else r.optString("preset").ifBlank { null },
                        sourceDeviceId = r.optString("source_device_id", ""),
                        targetDeviceId = r.optString("target_device_id", ""),
                        proto = r.optString("proto", "tcp"),
                        listenAddr = r.optString("listen_addr", ""),
                        targetAddr = r.optString("target_addr", ""),
                        enabled = r.optBoolean("enabled", true)
                    )
                )
            }
        }
        return NetworkConfig(
            mode = obj.optString("mode", "port_forward"),
            virtualCidr = obj.optString("virtual_cidr", "10.3.2.0/24"),
            transportPref = obj.optString("transport_pref", "ipv6_first"),
            udpFecK = obj.optInt("udp_fec_k", 4),
            denseLargeStepWindow = obj.optInt("dense_large_step_window", 256),
            allowRelay = obj.optBoolean("allow_relay", false),
            allowFileProxy = obj.optBoolean("allow_file_proxy", false),
            members = members,
            portMappings = mappings,
            updatedAtUnix = obj.optLong("updated_at_unix", 0L)
        )
    }

    private fun parseStatusLinks(arr: JSONArray?): List<StatusLink> {
        if (arr == null) return emptyList()
        val list = ArrayList<StatusLink>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            list.add(
                StatusLink(
                    peerDeviceId = obj.optString("peer_device_id", ""),
                    state = obj.optString("state", "unknown"),
                    pathKind = obj.optString("path_kind", "direct_ipv4"),
                    rttMs = if (obj.isNull("rtt_ms")) null else obj.optDouble("rtt_ms").takeIf { it.isFinite() },
                    peerAddr = if (obj.isNull("peer_addr")) null else obj.optString("peer_addr").ifBlank { null },
                    localAddr = if (obj.isNull("local_addr")) null else obj.optString("local_addr").ifBlank { null },
                    phaseDetail = obj.optString("phase_detail", ""),
                    attemptCount = obj.optInt("attempt_count", 0)
                )
            )
        }
        return list
    }

    private fun parseStringArray(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        val list = ArrayList<String>(arr.length())
        for (i in 0 until arr.length()) {
            val s = arr.optString(i, "")
            if (s.isNotEmpty()) list.add(s)
        }
        return list
    }
}
