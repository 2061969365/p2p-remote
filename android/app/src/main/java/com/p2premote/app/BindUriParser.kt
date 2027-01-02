package com.p2premote.app

import org.json.JSONObject

/**
 * Pure-Kotlin parser for `p2p-remote://bind?...` URIs, JSON bind payloads,
 * and multi-host Sunshine/Moonlight target switching.
 *
 * Intentionally avoids `android.*` APIs so fast JVM unit tests run directly.
 */
object BindUriParser {

    const val SCHEME = "p2p-remote"
    const val HOST = "bind"

    /**
     * Parses either:
     * 1. `p2p-remote://bind?controller=<url>&token=<token>`
     * 2. `{ "controller_url": "<url>", "token": "<token>" }`
     *
     * Returns `null` if malformed, missing controller/token, or using a
     * non-`http://` / `https://` controller URL.
     */
    fun parse(raw: String): BindPayload? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null

        return if (trimmed.startsWith("{")) {
            parseJson(trimmed)
        } else {
            parseUri(trimmed)
        }
    }

    fun parseUri(raw: String): BindPayload? {
        val trimmed = raw.trim()
        val schemeSep = trimmed.indexOf("://")
        if (schemeSep <= 0) return null

        val scheme = trimmed.substring(0, schemeSep).lowercase()
        if (scheme != SCHEME) return null

        val afterScheme = trimmed.substring(schemeSep + 3)
        val qIdx = afterScheme.indexOf('?')
        if (qIdx < 0) return null

        val authorityAndPath = afterScheme.substring(0, qIdx).trimEnd('/').lowercase()
        if (authorityAndPath != HOST) return null

        val rawQuery = afterScheme.substring(qIdx + 1).substringBefore('#')
        if (rawQuery.isEmpty()) return null

        var controller: String? = null
        var token: String? = null
        var fallback: String? = null
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            if (eq <= 0) continue
            val key = urlDecode(pair.substring(0, eq))?.lowercase() ?: return null
            val value = urlDecode(pair.substring(eq + 1)) ?: return null
            when (key) {
                "controller", "controller_url" -> controller = value
                "token" -> token = value
                "fallback", "fallback_url", "fallback_controller_url" -> fallback = value
            }
        }

        return validatePayload(controller, token, fallback)
    }

    fun parseJson(raw: String): BindPayload? {
        val obj = runCatching { JSONObject(raw.trim()) }.getOrNull() ?: return null
        val controller = if (obj.isNull("controller_url")) null else obj.optString("controller_url", "")
        val token = if (obj.isNull("token")) null else obj.optString("token", "")
        val fallback = when {
            !obj.isNull("fallback_controller_url") -> obj.optString("fallback_controller_url", "")
            !obj.isNull("fallback_url") -> obj.optString("fallback_url", "")
            !obj.isNull("fallback") -> obj.optString("fallback", "")
            else -> null
        }
        return validatePayload(controller, token, fallback)
    }

    private fun normalizeHttpControllerUrl(raw: String?): String? {
        val url = raw?.trim()?.trimEnd('/') ?: return null
        if (url.isEmpty() || url.any { it.isWhitespace() }) return null
        val lower = url.lowercase()
        val afterScheme = when {
            lower.startsWith("https://") -> url.substring(8)
            lower.startsWith("http://") -> url.substring(7)
            else -> return null
        }
        val authority = afterScheme.substringBefore('/').substringBefore('?').substringBefore('#')
        if (authority.isBlank()) return null
        return url
    }

    private fun validatePayload(
        controllerRaw: String?,
        tokenRaw: String?,
        fallbackRaw: String? = null
    ): BindPayload? {
        val controller = normalizeHttpControllerUrl(controllerRaw) ?: return null
        val token = tokenRaw?.trim() ?: return null
        if (token.isEmpty() || token.any { it.isWhitespace() }) return null

        val fallback = normalizeHttpControllerUrl(fallbackRaw)
            ?.takeIf { !it.equals(controller, ignoreCase = true) }

        return BindPayload(
            controllerUrl = controller,
            token = token,
            fallbackControllerUrl = fallback
        )
    }

    /**
     * Exact 9 Sunshine/Moonlight streaming preset rules matching
     * `crates/p2p-proto/src/types.rs::sunshine_preset_rules` and `P2pPresets.sunshineMoonlight()`.
     */
    fun sunshinePresetRules(sourceDeviceId: String, targetHostId: String): List<PortMappingRule> {
        val specs = listOf(
            Triple("tcp", 47984, "Sunshine HTTPS"),
            Triple("tcp", 47989, "Sunshine HTTP"),
            Triple("tcp", 47990, "Sunshine Web UI"),
            Triple("tcp", 48010, "Sunshine RTSP"),
            Triple("udp", 47998, "Sunshine Video"),
            Triple("udp", 47999, "Sunshine Control"),
            Triple("udp", 48000, "Sunshine Audio"),
            Triple("udp", 48002, "Sunshine Mic"),
            Triple("udp", 48010, "Sunshine Video/Audio Alt")
        )
        return specs.map { (proto, port, label) ->
            val addr = "127.0.0.1:$port"
            PortMappingRule(
                id = "sunshine-$sourceDeviceId-$proto-$port",
                name = label,
                preset = "sunshine",
                sourceDeviceId = sourceDeviceId,
                targetDeviceId = targetHostId,
                proto = proto,
                listenAddr = addr,
                targetAddr = addr,
                enabled = true
            )
        }
    }

    /**
     * Switches the 9 Sunshine preset rules for [sourceDeviceId] to point at [targetHostId],
     * ensures both devices are registered in `members` so controller `reconcile_peers()`
     * initiates P2P punching immediately, preserves non-Sunshine rules (and other sources'
     * rules), and strictly enforces `allowRelay = false`.
     */
    fun switchSunshineTarget(
        config: NetworkConfig,
        sourceDeviceId: String,
        targetHostId: String
    ): NetworkConfig {
        val preserved = config.portMappings.filterNot { rule ->
            isSunshineRule(rule) && rule.sourceDeviceId == sourceDeviceId
        }
        val updatedSunshine = sunshinePresetRules(sourceDeviceId, targetHostId)
        val updatedMembers = config.members.toMutableList()
        if (sourceDeviceId.isNotBlank() && updatedMembers.none { it.deviceId == sourceDeviceId }) {
            updatedMembers.add(
                MemberConfigItem(
                    deviceId = sourceDeviceId,
                    name = sourceDeviceId,
                    roleHint = "client"
                )
            )
        }
        if (targetHostId.isNotBlank() && updatedMembers.none { it.deviceId == targetHostId }) {
            updatedMembers.add(
                MemberConfigItem(
                    deviceId = targetHostId,
                    name = targetHostId,
                    roleHint = "host"
                )
            )
        }
        return config.copy(
            allowRelay = false,
            members = updatedMembers,
            portMappings = preserved + updatedSunshine
        )
    }

    /**
     * Returns the current target host device ID for Sunshine streaming from [sourceDeviceId],
     * or `null` if no enabled Sunshine rule exists for [sourceDeviceId].
     */
    fun activeSunshineTarget(config: NetworkConfig, sourceDeviceId: String): String? {
        if (sourceDeviceId.isBlank()) return null
        return config.portMappings.firstOrNull { rule ->
            rule.enabled && isSunshineRule(rule) && rule.sourceDeviceId == sourceDeviceId && rule.targetDeviceId.isNotBlank()
        }?.targetDeviceId
    }

    /**
     * Picks the first unused usable IPv4 address in `config.virtualCidr` not already
     * assigned to any member in `config.members`. Returns `null` if the CIDR is invalid
     * or exhausted.
     */
    fun pickUnusedVirtualIp(config: NetworkConfig): String? {
        val parts = config.virtualCidr.trim().split('/')
        if (parts.size != 2) return null
        val octets = parts[0].split('.').mapNotNull { it.toIntOrNull() }
        if (octets.size != 4 || octets.any { it !in 0..255 }) return null
        val prefix = parts[1].toIntOrNull() ?: return null
        if (prefix !in 8..30) return null

        val ipInt = ((octets[0].toLong() and 0xFFL) shl 24) or
            ((octets[1].toLong() and 0xFFL) shl 16) or
            ((octets[2].toLong() and 0xFFL) shl 8) or
            (octets[3].toLong() and 0xFFL)
        val mask = (0xFFFFFFFFL shl (32 - prefix)) and 0xFFFFFFFFL
        val network = ipInt and mask
        val broadcast = network or (mask.inv() and 0xFFFFFFFFL)
        val used = config.members.mapNotNull { it.virtualIp?.trim()?.takeIf(String::isNotEmpty) }.toSet()

        // Start at network + 2 when possible to leave .1 available as conventional gateway/anchor.
        val preferredStart = if (network + 2L < broadcast) network + 2L else network + 1L
        var candidate = preferredStart
        while (candidate < broadcast) {
            val formatted = "${(candidate shr 24) and 0xFFL}.${(candidate shr 16) and 0xFFL}.${(candidate shr 8) and 0xFFL}.${candidate and 0xFFL}"
            if (formatted !in used) return formatted
            candidate++
        }
        // Fallback check network + 1 if it was skipped and happens to be free.
        if (preferredStart > network + 1L) {
            val first = network + 1L
            val formatted = "${(first shr 24) and 0xFFL}.${(first shr 16) and 0xFFL}.${(first shr 8) and 0xFFL}.${first and 0xFFL}"
            if (formatted !in used) return formatted
        }
        return null
    }

    /**
     * Ensures [deviceId] is present in `config.members` with an unused virtual IP from
     * `config.virtualCidr` so controller `reconcile_peers()` punches automatically.
     * Enforces `allowRelay = false`.
     */
    fun ensureMemberRegistered(
        config: NetworkConfig,
        deviceId: String,
        deviceName: String,
        roleHint: String = "client"
    ): NetworkConfig {
        val cleanId = deviceId.trim()
        if (cleanId.isEmpty()) return config.copy(allowRelay = false)
        if (config.members.any { it.deviceId == cleanId }) {
            return config.copy(allowRelay = false)
        }
        val assignedIp = pickUnusedVirtualIp(config)
        val updatedMembers = config.members + MemberConfigItem(
            deviceId = cleanId,
            name = deviceName.trim().ifBlank { cleanId },
            virtualIp = assignedIp,
            sharedRoutes = emptyList(),
            roleHint = roleHint
        )
        return config.copy(allowRelay = false, members = updatedMembers)
    }

    /**
     * Normalizes a port or `host:port` endpoint input string.
     * - Bare port (`"8080"`) -> `"127.0.0.1:8080"` (validating `1..65535`).
     * - `host:port` (`"127.0.0.1:8080"`, `"192.168.1.5:80"`, `"[::1]:8080"`) -> normalized `"host:port"`.
     * Returns `null` if invalid.
     */
    fun normalizePortEndpointInput(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.any { it.isWhitespace() }) return null

        if (trimmed.all { it.isDigit() }) {
            val port = trimmed.toIntOrNull() ?: return null
            if (port !in 1..65535) return null
            return "127.0.0.1:$port"
        }

        val lastColon = trimmed.lastIndexOf(':')
        if (lastColon <= 0 || lastColon == trimmed.lastIndex) return null
        val host = trimmed.substring(0, lastColon).trim()
        val portStr = trimmed.substring(lastColon + 1).trim()
        if (host.isEmpty() || portStr.isEmpty() || !portStr.all { it.isDigit() }) return null
        val port = portStr.toIntOrNull() ?: return null
        if (port !in 1..65535) return null

        if (host.startsWith("[")) {
            if (!host.endsWith("]") || host.length <= 2) return null
        } else if (host.contains(':')) {
            // Unbracketed IPv6 literal is ambiguous
            return null
        }

        return "$host:$port"
    }

    /**
     * Adds or updates a custom [PortMappingRule] in [config], checking for listen-address
     * conflicts among enabled rules for the same source device and protocol.
     * Strictly enforces `allowRelay = false`.
     */
    fun upsertCustomPortMapping(
        config: NetworkConfig,
        rule: PortMappingRule
    ): Result<NetworkConfig> {
        val cleanProto = rule.proto.trim().lowercase()
        if (cleanProto != "tcp" && cleanProto != "udp") {
            return Result.failure(IllegalArgumentException("协议仅支持 TCP 或 UDP"))
        }
        val normalizedListen = normalizePortEndpointInput(rule.listenAddr)
            ?: return Result.failure(IllegalArgumentException("本机监听端口/地址格式无效"))
        val normalizedTarget = normalizePortEndpointInput(rule.targetAddr)
            ?: return Result.failure(IllegalArgumentException("远端目标端口/地址格式无效"))

        val cleanRule = rule.copy(
            id = rule.id.trim().ifBlank { "custom-${cleanProto}-${normalizedListen.substringAfterLast(':')}-${System.currentTimeMillis()}" },
            name = rule.name.trim().ifBlank { "${cleanProto.uppercase()} ${normalizedListen.substringAfterLast(':')}" },
            proto = cleanProto,
            listenAddr = normalizedListen,
            targetAddr = normalizedTarget
        )

        if (cleanRule.enabled) {
            val conflict = config.portMappings.firstOrNull { existing ->
                existing.id != cleanRule.id &&
                    existing.enabled &&
                    existing.sourceDeviceId == cleanRule.sourceDeviceId &&
                    existing.proto.equals(cleanRule.proto, ignoreCase = true) &&
                    existing.listenAddr.equals(cleanRule.listenAddr, ignoreCase = true)
            }
            if (conflict != null) {
                return Result.failure(
                    IllegalArgumentException(
                        "监听冲突：${cleanRule.proto.uppercase()} ${cleanRule.listenAddr} 已被「${conflict.name}」占用"
                    )
                )
            }
        }

        val updatedRules = config.portMappings.toMutableList()
        val existingIdx = updatedRules.indexOfFirst { it.id == cleanRule.id }
        if (existingIdx >= 0) {
            updatedRules[existingIdx] = cleanRule
        } else {
            updatedRules.add(cleanRule)
        }

        val updatedMembers = config.members.toMutableList()
        if (cleanRule.sourceDeviceId.isNotBlank() && updatedMembers.none { it.deviceId == cleanRule.sourceDeviceId }) {
            updatedMembers.add(
                MemberConfigItem(
                    deviceId = cleanRule.sourceDeviceId,
                    name = cleanRule.sourceDeviceId,
                    roleHint = "client"
                )
            )
        }
        if (cleanRule.targetDeviceId.isNotBlank() && updatedMembers.none { it.deviceId == cleanRule.targetDeviceId }) {
            updatedMembers.add(
                MemberConfigItem(
                    deviceId = cleanRule.targetDeviceId,
                    name = cleanRule.targetDeviceId,
                    roleHint = "host"
                )
            )
        }

        return Result.success(
            config.copy(
                allowRelay = false,
                members = updatedMembers,
                portMappings = updatedRules
            )
        )
    }

    /**
     * Enables or disables a port mapping rule by [ruleId], validating listen conflicts when enabling.
     * Strictly enforces `allowRelay = false`.
     */
    fun togglePortMappingEnabled(
        config: NetworkConfig,
        ruleId: String,
        enabled: Boolean
    ): Result<NetworkConfig> {
        val target = config.portMappings.firstOrNull { it.id == ruleId }
            ?: return Result.failure(IllegalArgumentException("未找到该端口映射规则"))
        if (enabled) {
            val conflict = config.portMappings.firstOrNull { existing ->
                existing.id != ruleId &&
                    existing.enabled &&
                    existing.sourceDeviceId == target.sourceDeviceId &&
                    existing.proto.equals(target.proto, ignoreCase = true) &&
                    existing.listenAddr.equals(target.listenAddr, ignoreCase = true)
            }
            if (conflict != null) {
                return Result.failure(
                    IllegalArgumentException(
                        "无法启用：${target.proto.uppercase()} ${target.listenAddr} 与「${conflict.name}」冲突"
                    )
                )
            }
        }
        val updated = config.portMappings.map { if (it.id == ruleId) it.copy(enabled = enabled) else it }
        return Result.success(config.copy(allowRelay = false, portMappings = updated))
    }

    /**
     * Removes a port mapping rule by [ruleId]. Strictly enforces `allowRelay = false`.
     */
    fun deletePortMapping(config: NetworkConfig, ruleId: String): NetworkConfig {
        return config.copy(
            allowRelay = false,
            portMappings = config.portMappings.filterNot { it.id == ruleId }
        )
    }

    private fun isSunshineRule(rule: PortMappingRule): Boolean {
        return rule.preset.equals("sunshine", ignoreCase = true) ||
            rule.id.startsWith("sunshine-", ignoreCase = true)
    }

    private fun urlDecode(encoded: String): String? {
        val out = ArrayList<Byte>(encoded.length)
        var i = 0
        while (i < encoded.length) {
            val c = encoded[i]
            when {
                c == '+' -> {
                    out.add(' '.code.toByte())
                    i++
                }
                c == '%' -> {
                    if (i + 2 >= encoded.length) return null
                    val hi = encoded[i + 1].digitToIntOrNull(16) ?: return null
                    val lo = encoded[i + 2].digitToIntOrNull(16) ?: return null
                    out.add(((hi shl 4) or lo).toByte())
                    i += 3
                }
                c.code < 0x80 -> {
                    out.add(c.code.toByte())
                    i++
                }
                else -> {
                    for (b in c.toString().toByteArray(Charsets.UTF_8)) {
                        out.add(b)
                    }
                    i++
                }
            }
        }
        return out.toByteArray().toString(Charsets.UTF_8)
    }
}
