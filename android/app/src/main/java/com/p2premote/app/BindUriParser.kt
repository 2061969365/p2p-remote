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
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            if (eq <= 0) continue
            val key = urlDecode(pair.substring(0, eq))?.lowercase() ?: return null
            val value = urlDecode(pair.substring(eq + 1)) ?: return null
            when (key) {
                "controller", "controller_url" -> controller = value
                "token" -> token = value
            }
        }

        return validatePayload(controller, token)
    }

    fun parseJson(raw: String): BindPayload? {
        val obj = runCatching { JSONObject(raw.trim()) }.getOrNull() ?: return null
        val controller = if (obj.isNull("controller_url")) null else obj.optString("controller_url", "")
        val token = if (obj.isNull("token")) null else obj.optString("token", "")
        return validatePayload(controller, token)
    }

    private fun validatePayload(controllerRaw: String?, tokenRaw: String?): BindPayload? {
        val controller = controllerRaw?.trim()?.trimEnd('/') ?: return null
        val token = tokenRaw?.trim() ?: return null
        if (controller.isEmpty() || token.isEmpty()) return null
        if (controller.any { it.isWhitespace() } || token.any { it.isWhitespace() }) return null

        val lower = controller.lowercase()
        val afterScheme = when {
            lower.startsWith("https://") -> controller.substring(8)
            lower.startsWith("http://") -> controller.substring(7)
            else -> return null
        }

        val authority = afterScheme.substringBefore('/').substringBefore('?').substringBefore('#')
        if (authority.isBlank()) return null

        return BindPayload(controllerUrl = controller, token = token)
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
